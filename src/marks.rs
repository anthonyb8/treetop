//! What each tree's row says of it: its mark, the task it works on, and a
//! second line while it needs you, by what its agents came to, waiting on
//! you, finished or dead, from the reports placed in it and its agents'
//! running sessions, by its PR's stage and by its keel run.

use serde::Serialize;

use crate::agents::{Agent, Source, Status};
use crate::app::{App, JobState};
use crate::assistant;
use crate::keel;
use crate::pool::Tree;
use crate::reports::{CI, MERGE, Report, State};
use crate::ship::{Ship, Stage};

/// An agent's state as far as its tree's mark goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    NeedsYou,
    Done,
    Died,
    Other,
}

/// What the tree's agents last came to, by the reports placed in it and
/// its agents' running sessions: waiting on you, at a prompt or with a
/// question; finished; its process dead; else nothing worth saying. None
/// when neither a report nor a finished turn speaks for it.
pub fn said(app: &App, tree: &Tree) -> Option<Said> {
    judge(&placed(app, tree), tree, &app.trees)
}

/// What `agent`'s background command waits on, by its job's latest report:
/// `CI`, `the merge` or `a local run`. One watch can follow a PR from its
/// checks to its merge, so a wait on CI is on the merge once the PR, at
/// `stage`, has passed its checks.
fn waits_on(app: &App, agent: &Agent, stage: Option<Stage>) -> Option<&'static str> {
    let job = agent.job.as_deref()?;
    let on = app
        .reports
        .iter()
        .filter(|r| r.job == job)
        .max_by_key(|r| r.updated)?
        .waits_on?;
    let has_passed = matches!(stage, Some(Stage::Review | Stage::Approved | Stage::Queued));
    Some(if on == CI && has_passed { MERGE } else { on })
}

/// The reports placed in `tree`, one of this workspace's, the assistant's
/// left out.
fn placed<'a>(app: &'a App, tree: &Tree) -> Vec<&'a Report> {
    app.reports
        .iter()
        .filter(|r| !assistant::is_assistant(&r.name))
        .filter(|r| crate::reports::tree_of(r, &app.trees).is_some_and(|t| t.path == tree.path))
        .collect()
}

/// What `tree` comes to from `reports`, the ones placed in it, and its
/// agents, each report read by the running sessions in `live`. Each
/// agent's newest report is its word. In order: an agent asking, by its report or at a prompt, needs
/// you; else one whose report says it died is dead; else a busy lead keeps
/// the tree working, whatever another agent reported; else one whose turn
/// ended with a command of its own still running is not done; else a done
/// report, or a lead idle after its turn, is done.
fn judge(reports: &[&Report], tree: &Tree, live: &[Tree]) -> Option<Said> {
    let mut newest: Vec<(&Report, State)> = Vec::new();
    for report in reports {
        match newest.iter_mut().find(|(r, _)| r.job == report.job) {
            Some(kept) if kept.0.updated >= report.updated => {}
            Some(kept) => *kept = (report, crate::app::report_state(report, live)),
            None => newest.push((report, crate::app::report_state(report, live))),
        }
    }
    let any_in = |state: State| newest.iter().any(|(_, s)| *s == state);
    if any_in(State::Blocked) {
        return Some(Said::NeedsYou);
    }
    let agents = || {
        tree.agents
            .iter()
            .filter(|a| !assistant::is_assistant(&a.name))
    };
    if agents().any(|a| a.status == Some(Status::Waiting)) {
        return Some(Said::NeedsYou);
    }
    if any_in(State::Failed) {
        return Some(Said::Died);
    }
    // Claude Code marks a finished turn idle; one agent still busy leads.
    let lead = App::agents_of(tree).into_iter().next();
    if lead.is_some_and(|a| a.status == Some(Status::Busy)) {
        return Some(Said::Other);
    }
    let latest = newest.iter().max_by_key(|(r, _)| r.updated);
    if let Some((_, State::Done)) = latest {
        return Some(Said::Done);
    }
    if latest.is_some_and(|(r, s)| *s == State::Working && r.waits_on.is_some()) {
        return Some(Said::Other);
    }
    if lead.is_some_and(|a| a.status == Some(Status::Idle) && a.active_at.is_some()) {
        return Some(Said::Done);
    }
    latest.map(|_| Said::Other)
}

/// What a tree's row marks it as: it asks you, it failed, it is ready to
/// merge or merged, its agent works or plans, or finished its turn, or it
/// sits idle. Which wins is [`state`]'s to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Asks,
    Failed,
    Ready,
    Working,
    Planning,
    /// Its PR is open, on its checks or its review, and its agent at rest.
    Review,
    Done,
    Idle,
}

impl Mark {
    pub fn glyph(self) -> &'static str {
        match self {
            Mark::Asks => "●",
            Mark::Failed => "✗",
            Mark::Ready => "✓",
            Mark::Working => "◐",
            Mark::Planning => "◌",
            Mark::Review => "◎",
            Mark::Done => "✓",
            Mark::Idle => "○",
        }
    }

    /// The mark in words. A tree ready to merge says so on its second line,
    /// so a `✓` without one is merged.
    pub fn word(self) -> &'static str {
        match self {
            Mark::Asks => "asks you",
            Mark::Failed => "failed",
            Mark::Ready => "merged",
            Mark::Working => "working",
            Mark::Planning => "planning",
            Mark::Review => "review",
            Mark::Done => "done",
            Mark::Idle => "idle",
        }
    }
}

/// A tree's row in [2] Trees and on the phone: its mark, the task it works
/// on in words, and a line for [4] Info and the phone only while it needs
/// you, saying exactly what for, or while its PR is in review or its agent
/// waits on CI, a merge or a local run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub mark: Mark,
    pub task: String,
    /// `asks: <its question>`, `failed: <what failed>`, `ready to merge ·
    /// <why>`, `in review · <its PR>` or `waits on <what>`.
    pub line: Option<String>,
}

/// How wide [2]'s status column is: its longest word.
pub const STATUS_WIDTH: usize = 8;

impl Row {
    /// Its state in one word, for [2]'s status column: what its second line
    /// is about where it has one, else its mark. [4] Info says the rest.
    pub fn status(&self) -> &'static str {
        let line = self.line.as_deref().unwrap_or_default();
        let named = [
            // Before the rest it waits on: the first that fits is taken.
            ("waits on a local run", "running"),
            ("waits on", "waits"),
            ("ready to merge", "ready"),
        ];
        if let Some((_, word)) = named.iter().find(|(start, _)| line.starts_with(start)) {
            return word;
        }
        match self.mark {
            Mark::Asks => "asks",
            mark => mark.word(),
        }
    }
}

/// `tree`'s row.
pub fn row(app: &App, tree: &Tree) -> Row {
    let (mark, line) = state(app, tree);
    Row {
        mark,
        task: task(app, tree),
        line,
    }
}

/// `tree`'s mark and second line. An action treetop runs on it is the
/// newest word on it; then what [`standing`] says.
fn state(app: &App, tree: &Tree) -> (Mark, Option<String>) {
    match app.jobs.get(&tree.path) {
        Some(JobState::Queued(_) | JobState::Running(_)) => return (Mark::Working, None),
        Some(JobState::Failed(kind)) => {
            return (Mark::Failed, Some(format!("failed: {}", kind.noun())));
        }
        Some(JobState::Done(..)) | None => {}
    }
    if app.is_handing_off(&tree.path) {
        return (Mark::Working, None);
    }
    standing(app, tree)
}

/// `tree`'s mark and second line, whatever treetop is running on it: an ask,
/// by an agent or its PR; a failure, of its checks or of its agent's
/// process; a merged PR; a lead agent waiting on a background command of its
/// own, though its turn ended; a busy one working or, while its keel run is
/// still understanding the task, planning; a PR approved, or still open; its
/// agent's turn finished; else idle, its agent stopped or there is none. [2]
/// groups by it, so a row holds still while an action of treetop's own runs.
pub fn standing(app: &App, tree: &Tree) -> (Mark, Option<String>) {
    let said = said(app, tree);
    if said == Some(Said::NeedsYou) {
        return (Mark::Asks, Some(format!("asks: {}", question(app, tree))));
    }
    let ship = tree.ship.as_deref();
    if let Some(ship) = ship {
        match ship.stage {
            Stage::Changes => return (Mark::Asks, Some("asks: changes requested".into())),
            Stage::Conflicts => {
                return (Mark::Asks, Some("asks: conflicts with its base".into()));
            }
            Stage::Gate => return (Mark::Asks, Some(format!("asks: gate · {}", ship.label))),
            Stage::CiFailed | Stage::Failed => {
                return (Mark::Failed, Some(format!("failed: {}", failing(ship))));
            }
            _ => {}
        }
    }
    if said == Some(Said::Died) {
        return (Mark::Failed, Some("failed: agent died".into()));
    }
    let stage = ship.map(|s| s.stage);
    if stage == Some(Stage::Merged) {
        return (Mark::Ready, None);
    }
    let lead = App::agents_of(tree).into_iter().next();
    if let Some(on) = lead
        .filter(|a| matches!(a.status, None | Some(Status::Idle)))
        .and_then(|a| waits_on(app, a, stage))
    {
        return (Mark::Working, Some(format!("waits on {on}")));
    }
    if lead.is_some_and(|a| a.status == Some(Status::Busy)) {
        let is_planning = app
            .run_of(tree)
            .filter(|run| run.holds_tree())
            .is_some_and(|run| run.stage == Some(keel::Stage::Understanding));
        let mark = if is_planning {
            Mark::Planning
        } else {
            Mark::Working
        };
        return (mark, None);
    }
    // The GitHub plugin calls a PR approved only once no check is failing
    // or still running.
    if stage == Some(Stage::Approved) {
        return (
            Mark::Ready,
            Some("ready to merge · approved, checks green".into()),
        );
    }
    if let Some(ship) = ship.filter(|s| s.stage.is_open()) {
        return (Mark::Review, Some(format!("in review · {}", ship.label)));
    }
    if said == Some(Said::Done) {
        return (Mark::Done, None);
    }
    (Mark::Idle, None)
}

/// What a tree that asks you asks, on one line: the question of the newest
/// report read as blocked, else what an agent waiting at a prompt last
/// said, else that it waits at one.
fn question(app: &App, tree: &Tree) -> String {
    let asked = placed(app, tree)
        .into_iter()
        .filter(|r| crate::app::report_state(r, &app.trees) == State::Blocked)
        .max_by_key(|r| r.updated)
        .and_then(|r| r.needs.as_deref());
    let at_prompt = || {
        App::agents_of(tree)
            .into_iter()
            .filter(|a| a.status == Some(Status::Waiting))
            .find_map(|a| a.said.as_deref())
    };
    asked
        .or_else(at_prompt)
        .map(one_line)
        .filter(|q| !q.is_empty())
        .unwrap_or_else(|| "waiting at a prompt in its chat".into())
}

/// The checks that failed, as its ship plugin names them, else its label.
fn failing(ship: &Ship) -> String {
    if !ship.failing.is_empty() {
        ship.failing.join(", ")
    } else if !ship.label.is_empty() {
        ship.label.clone()
    } else {
        "checks".into()
    }
}

/// The task `tree` works on, in words, the same way on every row: where it
/// works on a ticket, the ticket and its issue's title once read, such as
/// `ANB-41 Show the PR checks`; else the task its keel run or its agent was
/// started with, else its lead agent's name where it was given one, else
/// its branch.
pub fn task(app: &App, tree: &Tree) -> String {
    let Some(key) = app.issue_on(tree) else {
        return task_said(app, tree);
    };
    let title = match app.tree_issues.issue(&key) {
        Some(issue) => one_line(&issue.title),
        None => task_said(app, tree),
    };
    crate::tree_issues::titled(&key.id, &title)
}

/// The task as its issue, run, start or agent says it, else its branch.
fn task_said(app: &App, tree: &Tree) -> String {
    let issue = app
        .issue_on(tree)
        .and_then(|key| app.tree_issues.issue(&key))
        .map(|issue| issue.title.as_str());
    let run = app.run_of(tree).map(|run| run.goal.as_str());
    let started = tree.sidecar.as_deref().and_then(|s| s.task.as_deref());
    let agents = App::agents_of(tree);
    let named = agents
        .first()
        .filter(|a| !is_default_name(a))
        .map(|a| a.name.as_str());
    [issue, run, started, named]
        .into_iter()
        .flatten()
        .map(one_line)
        .find(|task| !task.is_empty())
        .unwrap_or_else(|| match &tree.branch {
            Some(branch) => short_branch(app, branch).to_string(),
            None => "(detached)".into(),
        })
}

/// An agent's name says nothing of its task where it is the one its source
/// gives every agent: Claude Code's `claude` for a session never named, its
/// plugin's name, or the program a process was seen running.
fn is_default_name(agent: &Agent) -> bool {
    agent.name == "claude"
        || agent.plugin.as_deref() == Some(agent.name.as_str())
        || agent.source == Source::Process
}

/// `text` on one line, its runs of whitespace one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `branch` without your own prefix, which every one of yours has, so a
/// narrow row tells them apart.
fn short_branch<'a>(app: &App, branch: &'a str) -> &'a str {
    match branch.split_once('/') {
        Some((user, rest)) if !app.user.is_empty() && user == app.user => rest,
        _ => branch,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::sidecar::Sidecar;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    pub fn agent(name: &str, job: &str, status: Status) -> Agent {
        Agent {
            name: name.into(),
            pid: Some(1),
            status: Some(status),
            source: Source::Plugin,
            is_background: true,
            attach: Some(vec!["claude".into(), "attach".into(), job.into()]),
            job: Some(job.into()),
            plugin: None,
            active_at: None,
            answered_at: None,
            said: None,
            context: None,
            label: None,
            spend: None,
        }
    }

    pub fn tree(path: &str, name: &str, branch: &str, agents: Vec<Agent>) -> Tree {
        Tree {
            name: name.into(),
            status: "leased".into(),
            branch: Some(branch.into()),
            holder: Some("claude:x".into()),
            path: PathBuf::from(path),
            leased_at: None,
            processes: Vec::new(),
            agents,
            work: None,
            is_main: false,
            sidecar: None,
            ship: None,
        }
    }

    pub fn report(job: &str, dir: &str, state: State, text: &str, ago: u64) -> Report {
        Report {
            job: job.into(),
            name: job.into(),
            state,
            needs: (state == State::Blocked).then(|| text.into()),
            text: text.into(),
            dir: Some(PathBuf::from(dir)),
            updated: SystemTime::now() - Duration::from_secs(ago),
            steps: Vec::new(),
            waits_on: None,
        }
    }

    /// A pool with one tree of each kind.
    pub fn app() -> App {
        let mut app = App::new(None);
        let mut asking = tree(
            "/pool/4/app",
            "4",
            "me/anb-41-inbox-rail",
            vec![agent("inbox-rail", "j4", Status::Idle)],
        );
        asking.sidecar = Some(Box::new(Sidecar {
            ticket: Some("ANB-41".into()),
            ..Sidecar::leased_now()
        }));
        let mut failing = tree(
            "/pool/7/app",
            "7",
            "me/fix-login",
            vec![agent("fix-login", "j7", Status::Busy)],
        );
        failing.ship = Some(Box::new(Ship {
            branch: "me/fix-login".into(),
            stage: Stage::CiFailed,
            label: "#212 ✗ e2e".into(),
            url: None,
            head: None,
            detail: Vec::new(),
            failing: Vec::new(),
            plugin: "github".into(),
        }));
        app.trees = vec![
            asking,
            tree(
                "/pool/2/app",
                "2",
                "me/help-columns",
                vec![agent("help-columns", "j2", Status::Idle)],
            ),
            failing,
            tree(
                "/pool/9/app",
                "9",
                "me/port-menu",
                vec![agent("port-menu", "j9", Status::Cold)],
            ),
        ];
        app.is_loaded = true;
        app.is_agents_read = true;
        app.apply_reports(vec![
            report(
                "j4",
                "/pool/4/app",
                State::Blocked,
                "Where should the inbox sit?",
                120,
            ),
            report(
                "j2",
                "/pool/2/app",
                State::Done,
                "Done: opened PR #31",
                1_100,
            ),
            report("j9", "/pool/9/app", State::Failed, "", 1_900),
        ]);
        // Under the cursor, the tree asking you, whose panels the tests read.
        app.select_tree("4");
        app
    }

    /// `app` in `/code/main-app`.
    pub fn in_panels() -> App {
        let mut app = app();
        app.checkout = PathBuf::from("/code/main-app");
        app
    }

    /// Seconds since the epoch, `ago` seconds back.
    fn secs_ago(ago: u64) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            - ago
    }

    /// Whether tree `name` waits on you, and whether it is done, by what
    /// its agents said and its PR's stage.
    fn listed(app: &App, name: &str) -> (bool, bool) {
        let tree = app.trees.iter().find(|t| t.name == name).unwrap();
        let said = said(app, tree);
        let pr = tree.ship.as_ref().map(|s| s.stage);
        (
            matches!(said, Some(Said::NeedsYou | Said::Died))
                || matches!(pr, Some(Stage::CiFailed | Stage::Failed)),
            said == Some(Said::Done) || pr == Some(Stage::Merged),
        )
    }

    #[test]
    fn a_blocked_report_holds_until_its_session_works_past_it() {
        // Tree 4's agent asked ten minutes ago.
        let mut app = app();
        let mut reports = app.reports.clone();
        reports[0] = report("j4", "/pool/4/app", State::Blocked, "Which DB?", 600);
        app.apply_reports(reports);
        let mut now = |status: Status, active_ago: u64| {
            let four = &mut app.trees[0].agents[0];
            four.status = Some(status);
            four.active_at = Some(secs_ago(active_ago));
            listed(&app, "4")
        };
        assert_eq!(
            now(Status::Idle, 590),
            (true, false),
            "its turn ended a moment after it asked: it still waits"
        );
        assert_eq!(
            now(Status::Idle, 60),
            (false, true),
            "answered, it worked well past the report and stopped: done"
        );
        assert_eq!(
            now(Status::Idle, 500),
            (false, true),
            "answered at once, a short turn and stopped: done"
        );
        assert_eq!(now(Status::Busy, 5), (false, false), "working on it");
        assert_eq!(
            now(Status::Waiting, 5),
            (true, false),
            "asking again, however late, it waits"
        );
        // Answered seconds after it asked, and done as quick: the answer,
        // not the time, tells it from the ask's own turn.
        let four = &mut app.trees[0].agents[0];
        four.status = Some(Status::Idle);
        four.active_at = Some(secs_ago(590));
        assert_eq!(listed(&app, "4"), (true, false), "not yet answered");
        app.trees[0].agents[0].answered_at = Some(secs_ago(595));
        assert_eq!(listed(&app, "4"), (false, true), "answered, and finished");
    }

    #[test]
    fn a_tree_with_an_agent_still_busy_is_not_done() {
        let mut app = app();
        app.reports.retain(|r| r.job != "j2");
        let two = app.trees.iter_mut().find(|t| t.name == "2").unwrap();
        two.agents[0].active_at = Some(secs_ago(30));
        let mut busy = agent("helper", "jx", Status::Busy);
        busy.active_at = Some(secs_ago(5));
        two.agents.push(busy);
        assert_eq!(listed(&app, "2"), (false, false));
        // So with a report saying it is done.
        let mut reports = app.reports.clone();
        reports.push(report("j2", "/pool/2/app", State::Done, "Done", 60));
        app.apply_reports(reports);
        assert_eq!(listed(&app, "2"), (false, false));
    }

    #[test]
    fn an_agent_asking_after_its_report_said_done_needs_you_only() {
        let mut app = app();
        // Tree 2's report here says done, and its agent has since asked.
        let two = app.trees.iter_mut().find(|t| t.name == "2").unwrap();
        two.agents[0].status = Some(Status::Waiting);
        assert_eq!(listed(&app, "2"), (true, false));
    }

    #[test]
    fn an_ask_beside_a_newer_done_report_shows_as_needing_you_everywhere() {
        let mut app = app();
        let mut reports = app.reports.clone();
        reports.push(report("j4b", "/pool/4/app/sub", State::Done, "Tidied.", 30));
        app.apply_reports(reports);
        let four = app.trees.iter_mut().find(|t| t.name == "4").unwrap();
        four.agents.push(agent("tidy", "j4b", Status::Idle));
        let four = app.trees.iter().find(|t| t.name == "4").unwrap();
        assert!(
            app.needs_you(four),
            "the header count and the phone count it"
        );
        let lines = crate::ui::tests::screen_lines(&app, 200, 40);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with('│') && l.contains("● asks     ANB-41")),
            "named by its ticket: {}",
            lines.join("\n")
        );
        assert_eq!(
            row(&app, four).line.as_deref(),
            Some("asks: Where should the inbox sit?"),
            "[4] Info's status"
        );
    }

    /// The fixture's pool on `main`, its checkout there holding one stopped
    /// agent whose last report is `state`; the screen's lines.
    fn with_cold_agent_in_the_checkout(state: State) -> Vec<String> {
        let mut app = app();
        app.base = Some("main".into());
        let mut main = tree(
            "/repo/app",
            "main",
            "main",
            vec![agent("on-main", "jm", Status::Cold)],
        );
        main.is_main = true;
        main.status = "checkout".into();
        app.trees.insert(0, main);
        let mut reports = app.reports.clone();
        reports.push(report("jm", "/repo/app", state, "Which?", 60));
        app.apply_reports(reports);
        crate::ui::tests::screen_lines(&app, 200, 40)
    }

    #[test]
    fn the_main_checkout_is_a_row_only_while_its_cold_agent_needs_you() {
        for (state, said) in [
            (State::Failed, Some("✗ failed   main")),
            (State::Blocked, Some("● asks     main")),
            (State::Working, None),
            (State::Done, None),
        ] {
            let lines = with_cold_agent_in_the_checkout(state);
            let row = lines.iter().position(|l| l.starts_with("│  main "));
            match said {
                Some(said) => {
                    let at = row.unwrap_or_else(|| panic!("{state:?}: {}", lines.join("\n")));
                    assert!(lines[at].contains(said), "{state:?}: {}", lines[at]);
                }
                None => assert!(row.is_none(), "{state:?}: {}", lines.join("\n")),
            }
        }
    }

    #[test]
    fn a_session_idle_after_a_turn_is_done_not_needing_you() {
        // Tree 2's agent sits idle with no report.
        let mut app = app();
        app.reports.retain(|r| r.job != "j2");
        assert_eq!(listed(&app, "2"), (false, false), "no turn yet");
        app.trees[1].agents[0].active_at = Some(secs_ago(30));
        assert_eq!(listed(&app, "2"), (false, true), "idle after a turn");
        // A background job left on working whose session went idle is done.
        let mut reports = app.reports.clone();
        reports.push(report(
            "j2",
            "/pool/2/app",
            State::Working,
            "Running the tests",
            300,
        ));
        app.apply_reports(reports);
        assert_eq!(listed(&app, "2"), (false, true), "its turn over");
        app.trees[1].agents[0].status = Some(Status::Busy);
        assert_eq!(listed(&app, "2"), (false, false), "still working");
    }

    #[test]
    fn an_agent_asking_in_the_main_checkout_needs_action() {
        // An agent started on the main heading, as `n` there starts one.
        let mut app = app();
        let mut main = tree(
            "/repo/app",
            "main",
            "main",
            vec![agent("on-main", "jm", Status::Waiting)],
        );
        main.is_main = true;
        main.status = "checkout".into();
        app.trees.push(main);
        assert_eq!(listed(&app, "main"), (true, false), "at a prompt");
        let main = app.trees.last().unwrap().clone();
        assert!(app.needs_you(&main), "the header counts what the list has");
        app.trees.last_mut().unwrap().agents[0].status = Some(Status::Idle);
        app.trees.last_mut().unwrap().agents[0].active_at = Some(secs_ago(30));
        assert_eq!(listed(&app, "main"), (false, true), "idle after its turn");
    }

    #[test]
    fn a_merged_pr_is_done_and_a_failed_one_needs_action() {
        let mut app = app();
        assert_eq!(listed(&app, "7"), (true, false), "its checks failed");
        app.trees[2].ship.as_mut().unwrap().stage = Stage::Merged;
        assert_eq!(listed(&app, "7"), (false, true), "merged");
    }

    #[test]
    fn an_ask_in_a_tree_holds_though_another_agent_there_reports_done_later() {
        // Tree 4: agent j4 asked, and a second agent there reported done
        // after it.
        let mut app = app();
        let mut reports = app.reports.clone();
        reports.push(report("j4b", "/pool/4/app/sub", State::Done, "Tidied.", 30));
        app.apply_reports(reports);
        let four = app.trees.iter_mut().find(|t| t.name == "4").unwrap();
        four.agents.push(agent("tidy", "j4b", Status::Idle));
        assert_eq!(listed(&app, "4"), (true, false));
    }

    /// An agent that asks says so in [2]'s status column, on one line like
    /// every row, its question in [4] Info.
    #[test]
    fn an_asking_agent_says_asks_on_its_one_line_and_its_question_in_info() {
        let mut app = app();
        app.reports.clear();
        let mut asking = agent("cookie-ttl", "j4", Status::Waiting);
        asking.said = Some("Extend the cookie TTL,\nor refresh on a 401?".into());
        app.trees[0].agents = vec![asking];
        app.trees[2].ship = None;
        let lines = crate::ui::tests::screen_lines(&app, 200, 40);
        let at = |text: &str| {
            lines
                .iter()
                .position(|l| l.contains(text))
                .unwrap_or_else(|| panic!("{text}:\n{}", lines.join("\n")))
        };
        let asks = at("● asks     ANB-41");
        let under = lines[asks + 1].split('│').nth(1).unwrap_or("").trim();
        assert!(!under.contains("asks:"), "{}", lines.join("\n"));
        assert_eq!(
            row(&app, &app.trees[0]).line.as_deref(),
            Some("asks: Extend the cookie TTL, or refresh on a 401?")
        );
        // Under the working tree's row is the next tree's or heading, or
        // nothing.
        let under = &lines[at("◐ working  fix-login") + 1];
        let under = under.split('│').nth(1).unwrap_or("").trim();
        assert!(
            under.is_empty() || under.starts_with(|c: char| c == '▾' || c.is_ascii_digit()),
            "{}",
            lines.join("\n")
        );
    }

    #[test]
    fn a_busy_agent_plans_while_its_run_is_understanding_the_task() {
        let mut app = app();
        let seven = |app: &App| row(app, &app.trees[2]).mark;
        app.trees[2].ship = None;
        assert_eq!(seven(&app), Mark::Working);
        let run = |stage: &str| {
            keel::parse(&format!(
                r#"[{{"tree":"/pool/7/app","playbook":"issue","state":"active","goal":"g",
                     "stage":"{stage}","steps":[{{"title":"Audit it","state":"doing"}}],"current":1}}]"#
            ))
        };
        app.runs = run("understanding");
        assert_eq!(seven(&app), Mark::Planning);
        app.runs = run("building");
        assert_eq!(seven(&app), Mark::Working);
        app.runs = run("understanding");
        app.trees[2].agents[0].status = Some(Status::Idle);
        assert_eq!(seven(&app), Mark::Idle, "planning only while it works");
    }

    #[test]
    fn a_row_names_its_task_by_issue_then_run_then_start_then_agent_then_branch() {
        let mut app = app();
        app.user = "me".into();
        let task_of_seven = |app: &App| task(app, &app.trees[2]);
        app.trees[2].agents[0].name = "claude".into();
        assert_eq!(
            task_of_seven(&app),
            "fix-login",
            "its branch, without your prefix"
        );
        app.trees[2].agents[0].name = "login-loop".into();
        assert_eq!(task_of_seven(&app), "login-loop", "a name it was given");
        app.trees[2].sidecar = Some(Box::new(Sidecar {
            task: Some("Fix the login\nredirect loop".into()),
            ..Sidecar::leased_now()
        }));
        assert_eq!(task_of_seven(&app), "Fix the login redirect loop");
        app.runs = keel::parse(
            r#"[{"tree":"/pool/7/app","playbook":"issue","state":"active","goal":"Stop the loop",
                 "issues":["ANB-41"],"steps":[{"title":"Audit it","state":"doing"}],"current":1}]"#,
        );
        assert_eq!(
            task_of_seven(&app),
            "ANB-41 Stop the loop",
            "its ticket, then its task until its issue is read"
        );
        app.tree_issues = crate::tree_issues::tests::one_read();
        assert_eq!(task_of_seven(&app), "ANB-41 title");
    }

    /// A turn ended with a command of its own still running is neither done
    /// nor idle: its row is at work and says what on, until that ends.
    #[test]
    fn a_session_waiting_on_its_background_command_says_on_what() {
        use crate::app::Group;
        let mut app = app();
        let at = app.trees.iter().position(|t| t.name == "2").unwrap();
        app.trees[at].agents[0].active_at = Some(1);
        let mut open = app.trees.iter().find_map(|t| t.ship.clone()).unwrap();
        open.stage = Stage::Draft;
        for (status, on, line) in [
            (Some(Status::Idle), "CI", "waits on CI"),
            (Some(Status::Idle), "the merge", "waits on the merge"),
            (
                Some(Status::Idle),
                crate::reports::LOCAL_RUN,
                "waits on a local run",
            ),
            (None, "CI", "waits on CI"),
        ] {
            let mut waiting = report("j2", "/pool/2/app", State::Working, "", 1);
            waiting.waits_on = Some(on);
            app.reports = vec![waiting];
            app.trees[at].agents[0].status = status;
            let row = row(&app, &app.trees[at]);
            assert_eq!((row.mark, row.line.as_deref()), (Mark::Working, Some(line)));
            let is_local = on == crate::reports::LOCAL_RUN;
            assert_eq!(row.status(), if is_local { "running" } else { "waits" });
            // With its PR open, waiting on CI or the merge is its review.
            let mut tree = app.trees[at].clone();
            assert_eq!(app.group_of(&tree), Some(Group::Working));
            tree.ship = Some(open.clone());
            let group = if is_local {
                Group::Working
            } else {
                Group::Reviewing
            };
            assert_eq!(app.group_of(&tree), Some(group), "{line}");
            assert_eq!(said(&app, &app.trees[at]), Some(Said::Other), "not done");
        }
        app.trees[at].agents[0].status = Some(Status::Idle);
        app.reports[0].waits_on = None;
        assert_eq!(said(&app, &app.trees[at]), Some(Said::Done), "it ended");
        assert_eq!(row(&app, &app.trees[at]).mark, Mark::Done);
    }

    /// One watch can follow a PR from its checks to its merge, its words
    /// unchanged: once the PR's checks have passed, it waits on the merge.
    #[test]
    fn a_wait_on_ci_is_on_the_merge_once_the_prs_checks_have_passed() {
        let mut app = app();
        let at = app.trees.iter().position(|t| t.name == "2").unwrap();
        app.trees[at].agents[0].status = Some(Status::Idle);
        let ship = app.trees.iter().find_map(|t| t.ship.clone()).unwrap();
        for (on, stage, line) in [
            ("CI", Stage::Draft, "waits on CI"),
            ("CI", Stage::Checks, "waits on CI"),
            ("CI", Stage::Review, "waits on the merge"),
            ("CI", Stage::Approved, "waits on the merge"),
            ("CI", Stage::Queued, "waits on the merge"),
            (
                crate::reports::LOCAL_RUN,
                Stage::Approved,
                "waits on a local run",
            ),
        ] {
            let mut waiting = report("j2", "/pool/2/app", State::Working, "", 1);
            waiting.waits_on = Some(on);
            app.reports = vec![waiting];
            let mut ship = ship.clone();
            ship.stage = stage;
            app.trees[at].ship = Some(ship);
            let row = row(&app, &app.trees[at]);
            assert_eq!(row.line.as_deref(), Some(line), "{on} at {stage:?}");
        }
    }

    /// An action treetop runs on a tree is the newest word on it: at work
    /// while it is queued or runs, failed with the action's name once it
    /// fails, and done, what the tree said before.
    #[test]
    fn an_action_on_a_tree_marks_its_row_over_what_its_agent_said() {
        use crate::jobs::Kind as Job;
        let mut app = app();
        let four = |app: &App| row(app, &app.trees[0]);
        let path = app.trees[0].path.clone();
        for (job, mark, line) in [
            (JobState::Queued(Job::Return), Mark::Working, None),
            (JobState::Running(Job::Return), Mark::Working, None),
            (
                JobState::Failed(Job::Start),
                Mark::Failed,
                Some("failed: agent start"),
            ),
            (
                JobState::Done(Job::Send, std::time::Instant::now()),
                Mark::Asks,
                Some("asks: Where should the inbox sit?"),
            ),
        ] {
            app.jobs.insert(path.clone(), job);
            let four = four(&app);
            assert_eq!((four.mark, four.line.as_deref()), (mark, line), "{job:?}");
        }
    }

    #[test]
    fn a_failed_pr_names_its_failing_checks() {
        let mut app = app();
        let ship = app.trees[2].ship.as_mut().unwrap();
        ship.failing = vec!["test (ubuntu)".into(), "lint".into()];
        let seven = row(&app, &app.trees[2]);
        assert_eq!(seven.mark, Mark::Failed);
        assert_eq!(seven.line.as_deref(), Some("failed: test (ubuntu), lint"));
    }
}
