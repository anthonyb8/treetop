//! What background agents report back. Claude Code keeps every background
//! session's progress under `<config>/jobs/<id>/`, the id being the short one
//! `claude --bg` prints, so treetop reads what is already written and needs
//! nothing from the agents:
//!
//! - `state.json`: its `state` (working, blocked, done, stopped or failed), a one-line
//!   `detail`, the question in `needs` while blocked, the answer in
//!   `output.result` once done, and where it works (`worktreePath`, else `cwd`).
//! - its `fan`: the background tasks it waits on, a shell's `label` being
//!   its command, which says whether it waits on CI or on Mergify, and a
//!   monitor's what it watches, in words.
//! - `timeline.jsonl`: one `{at, state, detail}` line per step.
//!
//! `treetop status` hands each job's latest word to the assistant too.
//!
//! These files are internal and undocumented, as the session files are, so
//! every field is read by name and anything unexpected leaves a job out
//! rather than failing.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::Value;

use crate::pool::Tree;

/// How long a finished or stopped job stays among what wants you. One still working
/// stays however old it is, and so does one waiting on you while its session
/// still runs.
const RECENT: Duration = Duration::from_secs(24 * 60 * 60);

/// Timeline steps kept per job, the newest.
const STEPS: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Waiting on you: a question, a decision, a permission.
    Blocked,
    Working,
    Done,
    /// Stopped by someone; `claude attach` opens it again.
    Stopped,
    /// Its process died, as one does when the computer restarts mid-turn;
    /// `claude attach` starts it again, with its conversation.
    Failed,
}

impl State {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "blocked" => Some(State::Blocked),
            "working" => Some(State::Working),
            "done" => Some(State::Done),
            "stopped" => Some(State::Stopped),
            "failed" => Some(State::Failed),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Blocked => "needs you",
            State::Working => "working",
            State::Done => "done",
            State::Stopped => "stopped",
            State::Failed => "failed",
        }
    }

    /// Whether the job has finished its turn, so its report is something to
    /// read rather than something still moving.
    pub fn is_settled(self) -> bool {
        matches!(self, State::Done | State::Stopped | State::Failed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Seconds since the epoch, None when the stamp cannot be read.
    pub at: Option<i64>,
    pub state: Option<State>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The job's id, which `claude attach` takes.
    pub job: String,
    pub name: String,
    pub state: State,
    /// What it has to say: the question while blocked, the answer once done,
    /// else what it is doing now.
    pub text: String,
    /// Where it works: the tree it took, else where it was started.
    pub dir: Option<PathBuf>,
    /// When it last wrote, which orders the reports.
    pub updated: SystemTime,
    /// Its latest steps, oldest first.
    pub steps: Vec<Step>,
    /// While working, what its background shell waits on, as `wait_of`
    /// names it.
    pub waits_on: Option<&'static str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    state: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    needs: Option<Value>,
    #[serde(default)]
    output: Option<Value>,
    #[serde(default)]
    worktree_path: Option<PathBuf>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    fan: Vec<RawTask>,
}

#[derive(Deserialize)]
struct RawTask {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    label: String,
}

/// What a background shell running `command` waits on: `Mergify` for its
/// queue or a merge, `CI` for checks or a workflow run, else `a command`.
pub fn wait_of(command: &str) -> &'static str {
    let command = command.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| command.contains(w));
    if has(&["mergify", "merge queue", "merge_queue", "mergequeue"]) {
        "Mergify"
    } else if has(&[
        "gh run watch",
        "gh run view",
        "gh pr checks",
        "statuscheckrollup",
        "/check-runs",
        "/actions/runs",
    ]) {
        "CI"
    } else if has(&["mergedat", "gh pr merge", "\"merged\""]) {
        "Mergify"
    } else {
        "a command"
    }
}

/// What a monitor waits on, from what its job last said, which follows the
/// PR from its checks to the queue, else from the monitor's own `label`.
fn watch_of(detail: Option<&str>, label: &str) -> &'static str {
    let said = |text: &str| {
        let text = text.to_lowercase();
        let mut words = text.split(|c: char| !c.is_alphanumeric());
        if text.contains("mergify") || text.contains("merge queue") {
            Some("Mergify")
        } else if words.any(|w| matches!(w, "ci" | "checks")) {
            Some("CI")
        } else {
            None
        }
    };
    detail
        .and_then(said)
        .or_else(|| said(label))
        .unwrap_or("a command")
}

#[derive(Deserialize)]
struct RawStep {
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    detail: Option<String>,
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The job as a report, from the text of its two files.
fn report(job: &str, state_json: &str, timeline: &str, updated: SystemTime) -> Option<Report> {
    let raw: Raw = serde_json::from_str(state_json).ok()?;
    // The merge, then CI, over any other command: a dev server left running
    // is not what it waits on.
    let waits_on = raw
        .fan
        .iter()
        .filter_map(|task| match task.kind.as_str() {
            "shell" => Some(wait_of(&task.label)),
            "monitor" => Some(watch_of(raw.detail.as_deref(), &task.label)),
            _ => None,
        })
        .min_by_key(|on| match *on {
            "Mergify" => 0,
            "CI" => 1,
            _ => 2,
        });
    // A job that ended its turn still watching its PR is not done: it wakes
    // when the watch fires.
    let state = match State::parse(&raw.state)? {
        State::Done if waits_on.is_some_and(|on| on != "a command") => State::Working,
        state => state,
    };
    let detail = non_empty(raw.detail.as_deref());
    let said = match state {
        State::Blocked => non_empty(raw.needs.as_ref().and_then(Value::as_str)),
        State::Done => non_empty(
            raw.output
                .as_ref()
                .and_then(|o| o.get("result"))
                .and_then(Value::as_str),
        ),
        State::Working | State::Stopped | State::Failed => None,
    };
    let lines: Vec<&str> = timeline.lines().filter(|l| !l.trim().is_empty()).collect();
    let steps = lines[lines.len().saturating_sub(STEPS)..]
        .iter()
        .filter_map(|line| serde_json::from_str::<RawStep>(line).ok())
        .map(|step| Step {
            at: step.at.as_deref().and_then(unix),
            state: step.state.as_deref().and_then(State::parse),
            detail: step.detail.unwrap_or_default(),
        })
        .collect();
    Some(Report {
        job: job.to_string(),
        name: non_empty(raw.name.as_deref()).unwrap_or_else(|| job.to_string()),
        state,
        text: said.or(detail).unwrap_or_default(),
        dir: raw.worktree_path.or(raw.cwd),
        updated,
        steps,
        waits_on: waits_on.filter(|_| state == State::Working),
    })
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The tree a report's job works in: the one whose sidecar names the job,
/// or where its agent runs now. A job is never placed by its directory
/// alone, since a tree that has been returned and handed out again would
/// show the last agent's report.
pub fn tree_of<'a>(report: &Report, trees: &'a [Tree]) -> Option<&'a Tree> {
    let job = Some(report.job.as_str());
    trees.iter().find(|tree| {
        tree.sidecar.as_ref().and_then(|s| s.job.as_deref()) == job
            || tree.agents.iter().any(|a| a.job.as_deref() == job)
    })
}

fn is_recent(report: &Report, now: SystemTime) -> bool {
    now.duration_since(report.updated)
        .is_ok_and(|age| age <= RECENT)
}

fn is_old_ask(report: &Report, now: SystemTime) -> bool {
    report.state == State::Blocked && !is_recent(report, now)
}

/// Whether `report` is worth showing, given the jobs whose session runs.
fn worth_showing(report: &Report, now: SystemTime, running: &HashSet<String>) -> bool {
    if report.state.is_settled() {
        return is_recent(report, now);
    }
    !is_old_ask(report, now) || running.contains(&report.job)
}

/// Reads the jobs again only where their files have changed since the last
/// read, since most sit still.
#[derive(Default)]
pub struct Reader {
    known: HashMap<String, (SystemTime, Option<Report>)>,
}

impl Reader {
    /// Every job worth showing: working, waiting on you, or
    /// settled within RECENT. A question older than RECENT whose session no
    /// longer runs is left out too: its process ended without saying so, and
    /// nothing is left to answer it.
    pub fn read(&mut self) -> Vec<Report> {
        let now = SystemTime::now();
        let reports = self.read_all();
        let running = if reports.iter().any(|r| is_old_ask(r, now)) {
            crate::agents::claude::running_jobs()
        } else {
            HashSet::new()
        };
        reports
            .into_iter()
            .filter(|r| worth_showing(r, now, &running))
            .collect()
    }

    /// Every job, however long ago it settled, since a finished agent still
    /// belongs to the tree it worked in.
    pub fn read_all(&mut self) -> Vec<Report> {
        let entries: Vec<fs::DirEntry> = crate::agents::claude::config_dirs()
            .iter()
            .filter_map(|config| fs::read_dir(config.join("jobs")).ok())
            .flat_map(|entries| entries.flatten())
            .collect();
        let mut seen = HashMap::new();
        for entry in entries {
            let dir = entry.path();
            let Some(job) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            let (state_file, timeline_file) = (dir.join("state.json"), dir.join("timeline.jsonl"));
            let Some(updated) = [modified(&state_file), modified(&timeline_file)]
                .into_iter()
                .flatten()
                .max()
            else {
                continue;
            };
            let report = match self.known.remove(&job) {
                Some((at, report)) if at == updated => report,
                _ => fs::read_to_string(&state_file).ok().and_then(|state| {
                    let timeline = fs::read_to_string(&timeline_file).unwrap_or_default();
                    report(&job, &state, &timeline, updated)
                }),
            };
            seen.insert(job, (updated, report));
        }
        self.known = seen;
        self.known
            .values()
            .filter_map(|(_, report)| report.clone())
            .collect()
    }
}

/// Seconds since the epoch of an RFC 3339 stamp in UTC, as Claude Code writes
/// them (`2026-10-14T00:28:12.336Z`). Anything else is None.
pub fn unix(stamp: &str) -> Option<i64> {
    let stamp = stamp.strip_suffix('Z')?;
    let (date, time) = stamp.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let time = time.split('.').next()?;
    let mut time = time.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (hour, minute, second) = (time.next()??, time.next()??, time.next()??);
    // Days from the civil date, after Howard Hinnant's `days_from_civil`.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// `HH:MM` in local time.
pub fn clock(secs: i64) -> String {
    let time = secs as libc::time_t;
    // SAFETY: localtime_r reads `time` and fills the zeroed `tm` we own.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    #[cfg(unix)]
    if unsafe { libc::localtime_r(&time, &mut tm) }.is_null() {
        return "--:--".into();
    }
    // SAFETY: localtime_s, the MSVC CRT's localtime_r, with its arguments swapped.
    #[cfg(windows)]
    if unsafe { libc::localtime_s(&mut tm, &time) } != 0 {
        return "--:--".into();
    }
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

/// How long ago, as short as it can be said: `now`, `4m`, `3h`, `2d`.
pub fn age(since: SystemTime) -> String {
    let secs = SystemTime::now()
        .duration_since(since)
        .map_or(0, |age| age.as_secs());
    match secs {
        0..60 => "now".into(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_working_job_says_whether_its_shell_waits_on_ci_or_mergify() {
        let waiting = |label: &str, state: &str| {
            let json = serde_json::json!({
                "state": state,
                "fan": [{"id": "b1", "kind": "shell", "label": label}],
            });
            report("j1", &json.to_string(), "", SystemTime::UNIX_EPOCH)
                .unwrap()
                .waits_on
        };
        let watch = "cd /p/2/app; gh run watch 4933 --exit-status; gh pr view 1194";
        assert_eq!(waiting(watch, "working"), Some("CI"));
        assert_eq!(waiting("gh pr checks 12 --watch", "working"), Some("CI"));
        let queue = "until gh pr view 12 --json mergedAt -q .mergedAt; do sleep 30; done";
        assert_eq!(waiting(queue, "working"), Some("Mergify"));
        assert_eq!(waiting("mergify queue show 12", "working"), Some("Mergify"));
        assert_eq!(waiting("npm run build", "working"), Some("a command"));
        assert_eq!(
            waiting("npm run start", "done"),
            None,
            "only while it works"
        );
        let none = report("j1", r#"{"state":"working"}"#, "", SystemTime::UNIX_EPOCH);
        assert_eq!(none.unwrap().waits_on, None);
    }

    #[test]
    fn a_job_that_ended_its_turn_watching_its_pr_is_still_at_work() {
        let ended = |kind: &str, label: &str| {
            let json = serde_json::json!({
                "state": "done",
                "detail": "PR #12 open; ops assistant now splits bonus kinds",
                "output": {"result": "PR #12 opened"},
                "fan": [{"id": "b1", "kind": kind, "label": label}],
            });
            report("j1", &json.to_string(), "", SystemTime::UNIX_EPOCH).unwrap()
        };
        let watching = ended("monitor", "PR #12 checks and state");
        assert_eq!(watching.state, State::Working);
        assert_eq!(watching.waits_on, Some("CI"));
        assert_eq!(
            watching.text,
            "PR #12 open; ops assistant now splits bonus kinds"
        );
        // A dev server left running leaves it done.
        let serving = ended("shell", "npm run start");
        assert_eq!((serving.state, serving.waits_on), (State::Done, None));
        assert_eq!(serving.text, "PR #12 opened");
    }

    #[test]
    fn a_job_watching_its_pr_with_a_monitor_says_whether_it_is_ci_or_mergify() {
        let watching = |detail: &str, label: &str| {
            let json = serde_json::json!({
                "state": "working",
                "detail": detail,
                "fan": [{"id": "b1", "kind": "monitor", "label": label}],
            });
            report("j1", &json.to_string(), "", SystemTime::UNIX_EPOCH)
                .unwrap()
                .waits_on
        };
        let pr = "PR #12 checks, comments, reviews and merge state";
        assert_eq!(watching("waiting on CI gate", pr), Some("CI"));
        let queued = "Mergify queue still merging; no action needed";
        assert_eq!(watching(queued, pr), Some("Mergify"));
        assert_eq!(watching("decided the order", pr), Some("CI"), "its label");
        assert_eq!(watching("tailing", "the dev log"), Some("a command"));
        // Beside a dev server started before it.
        let json = serde_json::json!({
            "state": "working",
            "detail": "PR in merge queue; red CI gate is expected",
            "fan": [
                {"id": "b1", "kind": "shell", "label": "npm run start"},
                {"id": "b2", "kind": "monitor", "label": pr},
            ],
        });
        let both = report("j1", &json.to_string(), "", SystemTime::UNIX_EPOCH);
        assert_eq!(both.unwrap().waits_on, Some("Mergify"));
    }

    /// The shape of a job's state as Claude Code writes it, trimmed.
    const BLOCKED: &str = r#"{"state":"blocked","detail":"asking about the branch",
      "name":"end-759-pickup","needs":"Retry the dead jobs now or after deploy?",
      "output":null,"worktreePath":"/p/10/app","cwd":"/home/me/app","tokens":12}"#;

    const TIMELINE: &str = concat!(
        r#"{"at":"2026-10-14T00:26:26.595Z","state":"working","detail":"fixing a query","text":""}"#,
        "\n",
        r#"{"at":"2026-10-14T00:28:12.336Z","state":"blocked","detail":"asking","text":"x"}"#,
        "\n",
        "{not json\n",
    );

    fn read(state: &str) -> Report {
        report("48af0855", state, TIMELINE, SystemTime::UNIX_EPOCH).unwrap()
    }

    #[test]
    fn an_old_question_shows_only_while_its_session_runs() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10 * 86_400);
        let at = |days: u64, state: &str| Report {
            updated: now - Duration::from_secs(days * 86_400),
            ..report("48af0855", state, "", SystemTime::UNIX_EPOCH).unwrap()
        };
        let none = HashSet::new();
        let running = HashSet::from(["48af0855".to_string()]);
        assert!(
            worth_showing(&at(0, BLOCKED), now, &none),
            "a fresh question"
        );
        assert!(
            !worth_showing(&at(18, BLOCKED), now, &none),
            "nothing left to answer it"
        );
        assert!(
            worth_showing(&at(18, BLOCKED), now, &running),
            "still waiting"
        );
        let working = BLOCKED.replace(r#""state":"blocked""#, r#""state":"working""#);
        assert!(
            worth_showing(&at(18, &working), now, &none),
            "working stays"
        );
        let done = BLOCKED.replace(r#""state":"blocked""#, r#""state":"done""#);
        assert!(
            !worth_showing(&at(2, &done), now, &running),
            "settled ages out"
        );
    }

    #[test]
    fn a_blocked_job_says_its_question_and_works_in_its_tree() {
        let report = read(BLOCKED);
        assert_eq!(report.state, State::Blocked);
        assert_eq!(report.name, "end-759-pickup");
        assert_eq!(report.text, "Retry the dead jobs now or after deploy?");
        assert_eq!(report.dir, Some(PathBuf::from("/p/10/app")));
        assert_eq!(report.steps.len(), 2, "a line that is not json is skipped");
        assert_eq!(report.steps[1].state, Some(State::Blocked));
    }

    #[test]
    fn a_done_job_says_its_result_else_its_detail() {
        let done = BLOCKED
            .replace(r#""state":"blocked""#, r#""state":"done""#)
            .replace(r#""output":null"#, r#""output":{"result":"Tests green."}"#);
        assert_eq!(read(&done).text, "Tests green.");
        let bare = BLOCKED.replace(r#""state":"blocked""#, r#""state":"done""#);
        assert_eq!(read(&bare).text, "asking about the branch");
    }

    #[test]
    fn a_job_with_no_tree_works_where_it_started_and_an_unknown_state_is_left_out() {
        let in_place = BLOCKED.replace(r#""worktreePath":"/p/10/app","#, "");
        assert_eq!(read(&in_place).dir, Some(PathBuf::from("/home/me/app")));
        let odd = BLOCKED.replace(r#""state":"blocked""#, r#""state":"pondering""#);
        assert_eq!(report("x", &odd, "", SystemTime::UNIX_EPOCH), None);
    }

    #[test]
    fn reads_utc_stamps() {
        assert_eq!(unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix("2026-10-14T00:28:12.336Z"), Some(1_791_937_692));
        assert_eq!(unix("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(unix("2026-10-14 00:28"), None);
    }
}
