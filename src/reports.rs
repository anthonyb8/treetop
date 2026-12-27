//! What background agents report back. Claude Code keeps every background
//! session's progress under `<config>/jobs/<id>/`, the id being the short one
//! `claude --bg` prints, so treetop reads what is already written and needs
//! nothing from the agents:
//!
//! - `state.json`: its `state` (working, blocked, done, stopped or failed), a one-line
//!   `detail`, the question in `needs` and `needsAsk` while blocked (blocked
//!   without either is your message arriving, read as working), the answer in
//!   `output.result` once done, and where it works (`worktreePath`, else `cwd`).
//! - its `fan`: the background tasks it waits on, a shell's `label` being
//!   its command, which says whether it waits on CI or on the merge, and a
//!   monitor's what it watches, in words.
//! - `timeline.jsonl`: one `{at, state, detail, text}` line per step, `text`
//!   being the agent's own message at that step, empty where it had none.
//!
//! What it said is in its own words, never `detail`, a status line that can
//! even be your own reply.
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
    /// The question it asked, while its report says blocked.
    pub needs: Option<String>,
    /// Its last message: its answer once done, else the latest its timeline
    /// holds; empty when it has said nothing.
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
    detail: Option<Value>,
    #[serde(default)]
    needs: Option<Value>,
    #[serde(default)]
    needs_ask: Option<Value>,
    #[serde(default)]
    output: Option<Value>,
    #[serde(default)]
    worktree_path: Option<PathBuf>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    /// Read a task at a time in `report`, so one that treetop cannot read
    /// costs itself and not the report.
    #[serde(default)]
    fan: Value,
}

#[derive(Deserialize)]
struct RawTask {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    label: String,
    /// When it ended; Claude Code keeps it listed for a while after.
    #[serde(default, rename = "doneAt")]
    done_at: Option<Value>,
}

/// What a job waits on while its PR's checks or a workflow run go.
pub const CI: &str = "CI";

/// What a job waits on while its PR is in a merge queue or merging.
pub const MERGE: &str = "the merge";

/// What a job waits on where it is neither CI nor the merge: a test run, a
/// build or another command of its own on this computer.
pub const LOCAL_RUN: &str = "a local run";

/// What a background shell running `command` waits on: [`MERGE`] for a
/// merge or its queue, [`CI`] for checks or a workflow run, else a local run.
/// None for a server, which runs until it is stopped.
/// shortcut: a server is told by its command's usual names; one started
/// another way reads as a run while its job says it is still working.
pub fn wait_of(command: &str) -> Option<&'static str> {
    let command = command.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| command.contains(w));
    if has(&["mergify", "merge queue", "merge_queue", "mergequeue"]) {
        Some(MERGE)
    } else if has(&[
        "gh run watch",
        "gh run view",
        "gh pr checks",
        "statuscheckrollup",
        "/check-runs",
        "/actions/runs",
    ]) {
        Some(CI)
    } else if has(&["mergedat", "gh pr merge", "\"merged\""]) {
        Some(MERGE)
    } else if has(&[
        "npm start",
        "yarn start",
        "pnpm start",
        "run start",
        "run dev",
        "yarn dev",
        "pnpm dev",
        "http.server",
    ]) {
        None
    } else {
        Some(LOCAL_RUN)
    }
}

/// What a monitor waits on, from what its job last said, which follows the
/// PR from its checks to the queue, else from the monitor's own `label`.
fn watch_of(detail: Option<&str>, label: &str) -> &'static str {
    let said = |text: &str| {
        let text = text.to_lowercase();
        let mut words = text.split(|c: char| !c.is_alphanumeric());
        if text.contains("mergify") || text.contains("merge queue") {
            Some(MERGE)
        } else if words.any(|w| matches!(w, "ci" | "checks")) {
            Some(CI)
        } else {
            None
        }
    };
    detail
        .and_then(said)
        .or_else(|| said(label))
        .unwrap_or(LOCAL_RUN)
}

#[derive(Deserialize)]
struct RawStep {
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The job as a report, from the text of its two files.
fn report(job: &str, state_json: &str, timeline: &str, updated: SystemTime) -> Option<Report> {
    let raw: Raw = serde_json::from_str(state_json).ok()?;
    let detail = raw.detail.as_ref().and_then(Value::as_str);
    // The merge, then CI, over a local run.
    let waits_on = raw
        .fan
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|task| RawTask::deserialize(task).ok())
        .filter(|task| task.done_at.as_ref().is_none_or(Value::is_null))
        .filter_map(|task| match task.kind.as_str() {
            "shell" => wait_of(&task.label),
            "monitor" => Some(watch_of(detail, &task.label)),
            _ => None,
        })
        .min_by_key(|on| match *on {
            MERGE => 0,
            CI => 1,
            _ => 2,
        });
    let needs_ask = raw.needs_ask.as_ref().filter(|a| !a.is_null());
    // The question in its own words: `needs`, else `needsAsk`'s text.
    let needs = non_empty(raw.needs.as_ref().and_then(Value::as_str)).or_else(|| {
        non_empty(
            needs_ask
                .and_then(|a| a.get("text"))
                .and_then(Value::as_str),
        )
    });
    // Claude Code writes blocked as your message arrives, before the agent
    // has asked anything, with no question and your words in `detail`: only
    // a question, `needs` or `needsAsk`, makes it an ask.
    let asks = needs.is_some() || needs_ask.is_some();
    let state = match State::parse(&raw.state)? {
        State::Blocked if !asks => State::Working,
        // A job that ended its turn still watching its PR is not done: it
        // wakes when the watch fires.
        State::Done if waits_on.is_some_and(|on| on != LOCAL_RUN) => State::Working,
        state => state,
    };
    let needs = needs.filter(|_| state == State::Blocked);
    let result = non_empty(
        raw.output
            .as_ref()
            .and_then(|o| o.get("result"))
            .and_then(Value::as_str),
    )
    .filter(|_| state == State::Done);
    let lines: Vec<&str> = timeline.lines().filter(|l| !l.trim().is_empty()).collect();
    let last_message = lines.iter().rev().find_map(|line| {
        let step: RawStep = serde_json::from_str(line).ok()?;
        non_empty(step.text.as_deref())
    });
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
        needs,
        text: result.or(last_message).unwrap_or_default(),
        dir: raw.worktree_path.or(raw.cwd),
        updated,
        steps,
        waits_on: waits_on.filter(|_| state == State::Working),
    })
}

impl Report {
    /// What it says at `state`, the state it is read as: the question it
    /// asked while that is blocked, else its last message.
    pub fn says(&self, state: State) -> &str {
        match &self.needs {
            Some(needs) if state == State::Blocked => needs,
            _ => &self.text,
        }
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The tree a report's job works in: where its agent is placed, else the
/// one whose sidecar names the job. The agent comes first, since a session
/// that took another tree with `EnterWorktree` leaves its job named in the
/// sidecar of the tree treetop started it in. A job is never placed by its
/// directory alone, since a tree that has been returned and handed out
/// again would show the last agent's report.
pub fn tree_of<'a>(report: &Report, trees: &'a [Tree]) -> Option<&'a Tree> {
    let job = Some(report.job.as_str());
    trees
        .iter()
        .find(|tree| tree.agents.iter().any(|a| a.job.as_deref() == job))
        .or_else(|| {
            trees
                .iter()
                .find(|tree| tree.sidecar.as_ref().and_then(|s| s.job.as_deref()) == job)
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

/// Seconds since the epoch of an RFC 3339 stamp, as Claude Code writes
/// them (`2026-10-14T00:28:12.336Z`). Anything else is None.
pub fn unix(stamp: &str) -> Option<i64> {
    crate::pool::seconds(stamp).and_then(|secs| i64::try_from(secs).ok())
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
    use crate::agents::Status;

    #[test]
    fn a_working_job_says_whether_its_shell_waits_on_ci_or_the_merge() {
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
        assert_eq!(waiting(queue, "working"), Some("the merge"));
        assert_eq!(
            waiting("mergify queue show 12", "working"),
            Some("the merge")
        );
        assert_eq!(waiting("npm run build", "working"), Some(LOCAL_RUN));
        assert_eq!(waiting("npm run start > start.log 2>&1", "working"), None);
        let ended =
            r#"{"state":"working","fan":[{"kind":"monitor","label":"PR #1 checks","doneAt":5}]}"#;
        let ended = report("j1", ended, "", SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(ended.waits_on, None, "a watch that ended");
        assert_eq!(
            waiting("npm run build", "done"),
            None,
            "only while it works"
        );
        let none = report("j1", r#"{"state":"working"}"#, "", SystemTime::UNIX_EPOCH);
        assert_eq!(none.unwrap().waits_on, None);
    }

    /// Claude Code's `fan` is undocumented: what cannot be read of it, or of
    /// `detail`, is left out, and the rest of the report stands.
    #[test]
    fn a_background_task_that_cannot_be_read_leaves_the_rest_of_the_report() {
        let watch = r#"{"kind":"shell","label":"gh run watch 1"}"#;
        for (rest, on) in [
            (r#""fan":null"#.to_string(), None),
            (r#""fan":{"b1":{}}"#.to_string(), None),
            (
                format!(r#""fan":[{{"kind":"shell","label":null}},{watch}]"#),
                Some("CI"),
            ),
            (format!(r#""detail":{{}},"fan":[{watch}]"#), Some("CI")),
        ] {
            let json = format!(r#"{{"state":"working","name":"login",{rest}}}"#);
            let read = report("j1", &json, "", SystemTime::UNIX_EPOCH)
                .unwrap_or_else(|| panic!("dropped: {json}"));
            assert_eq!((read.name.as_str(), read.waits_on), ("login", on), "{json}");
        }
    }

    #[test]
    fn a_job_that_ended_its_turn_watching_its_pr_is_still_at_work() {
        let ended = |kind: &str, label: &str| {
            let json = serde_json::json!({
                "state": "done",
                "detail": "PR #12 open; the sidebar now folds",
                "output": {"result": "PR #12 opened"},
                "fan": [{"id": "b1", "kind": kind, "label": label}],
            });
            report("j1", &json.to_string(), "", SystemTime::UNIX_EPOCH).unwrap()
        };
        let watching = ended("monitor", "PR #12 checks and state");
        assert_eq!(watching.state, State::Working);
        assert_eq!(watching.waits_on, Some("CI"));
        // Its `detail` is a status line, not its words, so it says nothing.
        assert_eq!(watching.text, "");
        // A dev server left running leaves it done.
        let serving = ended("shell", "npm run start");
        assert_eq!((serving.state, serving.waits_on), (State::Done, None));
        assert_eq!(serving.text, "PR #12 opened");
    }

    #[test]
    fn a_job_watching_its_pr_with_a_monitor_says_whether_it_is_ci_or_the_merge() {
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
        assert_eq!(watching(queued, pr), Some("the merge"));
        assert_eq!(watching("decided the order", pr), Some("CI"), "its label");
        assert_eq!(watching("tailing", "the dev log"), Some(LOCAL_RUN));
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
        assert_eq!(both.unwrap().waits_on, Some("the merge"));
    }

    /// The shape of a job's state as Claude Code writes it, trimmed.
    const BLOCKED: &str = r#"{"state":"blocked","detail":"asking about the branch",
      "name":"end-759-pickup","needs":"Retry the dead jobs now or after deploy?",
      "output":null,"worktreePath":"/p/10/app","cwd":"/home/me/app","tokens":12}"#;

    const TIMELINE: &str = concat!(
        r#"{"at":"2026-10-14T00:26:26.595Z","state":"working","detail":"fixing a query","text":""}"#,
        "\n",
        r#"{"at":"2026-10-14T00:28:12.336Z","state":"blocked","detail":"asking","text":"Two jobs died. Retry them now?"}"#,
        "\n",
        "{not json\n",
        // Your reply comes back as the step's detail, with no words of its own.
        r#"{"at":"2026-10-14T00:30:00.000Z","state":"blocked","detail":"after the deploy","text":""}"#,
        "\n",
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
        assert_eq!(
            report.says(State::Blocked),
            "Retry the dead jobs now or after deploy?"
        );
        // Answered since, it says its own last message, never the stale
        // question nor a step's detail.
        assert_eq!(
            report.says(State::Working),
            "Two jobs died. Retry them now?"
        );
        assert_eq!(report.dir, Some(PathBuf::from("/p/10/app")));
        assert_eq!(report.steps.len(), 3, "a line that is not json is skipped");
        assert_eq!(report.steps[1].state, Some(State::Blocked));
    }

    #[test]
    fn a_done_job_says_its_result_else_its_last_message_never_its_detail() {
        let done = BLOCKED
            .replace(r#""state":"blocked""#, r#""state":"done""#)
            .replace(r#""output":null"#, r#""output":{"result":"Tests green."}"#);
        assert_eq!(read(&done).says(State::Done), "Tests green.");
        let bare = BLOCKED.replace(r#""state":"blocked""#, r#""state":"done""#);
        assert_eq!(
            read(&bare).says(State::Done),
            "Two jobs died. Retry them now?"
        );
        let silent = report("48af0855", &bare, "", SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(
            silent.says(State::Done),
            "",
            "its detail is no word of its own"
        );
    }

    #[test]
    fn a_job_blocked_by_your_message_alone_does_not_ask_you_nor_say_your_words() {
        // Claude Code marks a job blocked as your message arrives, before
        // the agent has asked anything: no question, your words in `detail`.
        let yours = "Put the inbox beside the list";
        let state = format!(
            r#"{{"state":"blocked","detail":"{yours}","name":"j4","needs":null,
              "output":null,"worktreePath":"/pool/4/app"}}"#
        );
        let timeline = r#"{"at":"2026-11-06T16:57:00.000Z","state":"working","detail":"reading","text":"Reading the layout."}"#;
        for status in [Status::Busy, Status::Idle] {
            let mut app = crate::marks::tests::app();
            let mut reports: Vec<Report> = app
                .reports
                .iter()
                .filter(|r| r.job != "j4")
                .cloned()
                .collect();
            reports.push(report("j4", &state, timeline, SystemTime::now()).unwrap());
            app.apply_reports(reports);
            let four = app.trees.iter_mut().find(|t| t.name == "4").unwrap();
            four.agents[0].status = Some(status);
            app.select_tree("4");
            let four = app.trees.iter().find(|t| t.name == "4").unwrap();
            assert!(!app.needs_you(four), "{status:?}");
            app.tab = crate::app::WindowTab::Info;
            let row = crate::marks::row(&app, four);
            assert!(
                row.mark != crate::marks::Mark::Asks && row.line.is_none(),
                "{status:?}: {row:?}"
            );
            let lines = crate::ui::tests::screen_lines(&app, 200, 40);
            assert!(
                !lines.iter().any(|l| l.contains("asks:")),
                "{status:?}: {lines:#?}"
            );
            assert!(
                lines.iter().any(|l| l.contains("Reading the layout.")),
                "{status:?} says its own last message: {lines:#?}"
            );
            assert!(
                !lines.iter().any(|l| l.contains(yours)),
                "{status:?}: {lines:#?}"
            );
        }
    }

    #[test]
    fn a_blocked_job_asks_only_with_a_question_in_needs_or_needs_ask() {
        let question = r#""needs":"Retry the dead jobs now or after deploy?""#;
        let ask_only = BLOCKED.replace(
            question,
            r#""needsAsk":{"id":"b1","text":"Add the guide?"}"#,
        );
        let asks = read(&ask_only);
        assert_eq!(asks.state, State::Blocked);
        assert_eq!(
            asks.says(State::Blocked),
            "Add the guide?",
            "the question in its own words, not its last message"
        );
        // An ask in a shape treetop cannot read words from still asks.
        let wordless = BLOCKED.replace(question, r#""needsAsk":{"id":"b1"}"#);
        assert_eq!(read(&wordless).state, State::Blocked);
        let neither = BLOCKED.replace(question, r#""needs":null,"needsAsk":null"#);
        assert_eq!(read(&neither).state, State::Working);
    }

    #[test]
    fn a_job_with_no_tree_works_where_it_started_and_an_unknown_state_is_left_out() {
        let in_place = BLOCKED.replace(r#""worktreePath":"/p/10/app","#, "");
        assert_eq!(read(&in_place).dir, Some(PathBuf::from("/home/me/app")));
        let odd = BLOCKED.replace(r#""state":"blocked""#, r#""state":"pondering""#);
        assert_eq!(report("x", &odd, "", SystemTime::UNIX_EPOCH), None);
    }

    #[test]
    fn a_job_is_in_the_tree_its_agent_works_in_over_the_one_it_was_started_in() {
        use crate::agents::{Agent, Source};
        use crate::sidecar::Sidecar;
        // Started in tree 2, then took tree 3 with `EnterWorktree`.
        let mut trees = crate::pool::parse(
            r#"[
          {"name":"2","status":"leased","branch":"a","lease_holder":"me","path":"/p/2/app","leased_at":null,"processes":[]},
          {"name":"3","status":"leased","branch":"b","lease_holder":"me","path":"/p/3/app","leased_at":null,"processes":[]}
        ]"#,
        )
        .unwrap();
        trees[0].sidecar = Some(Box::new(Sidecar {
            job: Some("48af0855".into()),
            ..Sidecar::leased_now()
        }));
        let job = read(BLOCKED);
        assert_eq!(tree_of(&job, &trees).map(|t| t.name.as_str()), Some("2"));
        trees[1].agents.push(Agent {
            name: "end-759-pickup".into(),
            pid: Some(7),
            status: Some(Status::Busy),
            source: Source::Plugin,
            is_background: true,
            attach: None,
            job: Some("48af0855".into()),
            plugin: Some("claude".into()),
            active_at: None,
            answered_at: None,
            said: None,
            context: None,
            spend: None,
            label: None,
        });
        assert_eq!(tree_of(&job, &trees).map(|t| t.name.as_str()), Some("3"));
    }

    #[test]
    fn reads_utc_stamps() {
        assert_eq!(unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix("2026-10-14T00:28:12.336Z"), Some(1_791_937_692));
        assert_eq!(unix("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(unix("2026-10-14 00:28"), None);
    }
}
