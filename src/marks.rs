//! What each tree's agents came to, for the marks on its row: waiting on
//! you, finished, or dead, by the reports placed in it and its agents'
//! running sessions, and its PR's stage where that is worth a mark.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::agents::Status;
use crate::app::App;
use crate::assistant;
use crate::pool::Tree;
use crate::reports::{Report, State};
use crate::ship::Stage;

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

/// What `agent` last came to by its own newest report, for its row: asking
/// you, finished or dead; None when its report says nothing of the kind.
pub fn said_by(app: &App, agent: &crate::agents::Agent) -> Option<Said> {
    let report = latest(app, agent)?;
    match crate::app::report_state(report, &app.trees) {
        State::Blocked => Some(Said::NeedsYou),
        State::Failed => Some(Said::Died),
        State::Done => Some(Said::Done),
        _ => None,
    }
}

/// What `agent`'s background shell waits on, by its job's latest report:
/// `CI`, `Mergify` or `a command`.
pub fn waits_on(app: &App, agent: &crate::agents::Agent) -> Option<&'static str> {
    latest(app, agent)?.waits_on
}

fn latest<'a>(app: &'a App, agent: &crate::agents::Agent) -> Option<&'a Report> {
    let job = agent.job.as_deref()?;
    app.reports
        .iter()
        .filter(|r| r.job == job)
        .max_by_key(|r| r.updated)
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
/// the tree working, whatever another agent reported; else a done report,
/// or a lead idle after its turn, is done.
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
    if lead.is_some_and(|a| a.status == Some(Status::Idle) && a.active_at.is_some()) {
        return Some(Said::Done);
    }
    latest.map(|_| Said::Other)
}

/// The PR stages worth telling you about: its checks failed, or it merged.
fn pr_kind(stage: Stage) -> Option<Kind> {
    match stage {
        Stage::CiFailed | Stage::Failed => Some(Kind::Failed),
        Stage::Merged => Some(Kind::Merged),
        _ => None,
    }
}

/// What a tree's mark says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    NeedsYou,
    /// Its PR's checks failed.
    Failed,
    /// Its agent's process died.
    Died,
    Done,
    /// Its PR merged.
    Merged,
}

/// What each held tree of the pool comes to, by path: its agents' word and
/// its PR's stage, an ask over a failed PR over a dead agent over what is
/// done.
pub fn kinds(app: &App) -> HashMap<PathBuf, Kind> {
    let mut kinds = HashMap::new();
    for tree in app.trees.iter().filter(|t| t.is_held()) {
        let said = match said(app, tree) {
            Some(Said::NeedsYou) => Some(Kind::NeedsYou),
            Some(Said::Died) => Some(Kind::Died),
            Some(Said::Done) => Some(Kind::Done),
            Some(Said::Other) | None => None,
        };
        let pr = tree.ship.as_ref().and_then(|s| pr_kind(s.stage));
        if let Some(kind) = said.into_iter().chain(pr).min() {
            kinds.insert(tree.path.clone(), kind);
        }
    }
    kinds
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::agents::{Agent, Source};
    use crate::ship::Ship;
    use crate::sidecar::Sidecar;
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
            context: None,
            label: None,
            dir: None,
            issue: None,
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
        // The table layout, which these trees were drawn in first.
        app.look = crate::config::Look::Table;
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
            queue: None,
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
        app
    }

    /// `app` in the panels layout, on screen, in `/code/main-app`.
    pub fn in_panels() -> App {
        let mut app = app();
        app.checkout = PathBuf::from("/code/main-app");
        app.look = crate::config::Look::Panels;
        app.show_panels(true);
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
        let pr = tree.ship.as_ref().and_then(|s| pr_kind(s.stage));
        (
            matches!(said, Some(Said::NeedsYou | Said::Died)) || pr == Some(Kind::Failed),
            said == Some(Said::Done) || pr == Some(Kind::Merged),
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
    fn the_table_does_not_mark_a_tree_done_while_its_lead_is_busy() {
        let mut app = app();
        let two = app.trees.iter_mut().find(|t| t.name == "2").unwrap();
        let mut busy = agent("helper", "jx", Status::Busy);
        busy.active_at = Some(secs_ago(5));
        two.agents.push(busy);
        let row = crate::ui::tests::screen_lines(&app, 200, 40)
            .into_iter()
            .find(|l| l.contains("me/help-columns"))
            .unwrap();
        assert!(!row.contains("✓ helper"), "{row}");
        assert!(row.contains("helper"), "{row}");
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
        let row = crate::ui::tests::screen_lines(&app, 200, 40)
            .into_iter()
            .find(|l| l.contains("me/anb-41-inbox-rail"))
            .unwrap();
        assert!(row.contains("● ANB-41"), "named by its ticket: {row}");
    }

    #[test]
    fn the_table_marks_a_tree_as_its_lists_have_it() {
        let row = |status: Status, tree: &str, branch: &str| {
            let mut app = app();
            let t = app.trees.iter_mut().find(|t| t.name == tree).unwrap();
            t.agents.push(agent("helper", "jx", status));
            crate::ui::tests::screen_lines(&app, 200, 40)
                .into_iter()
                .find(|l| l.contains(branch))
                .unwrap()
        };
        let asking = row(Status::Waiting, "2", "me/help-columns");
        assert!(asking.contains("● helper"), "{asking}");
        let over_death = row(Status::Waiting, "9", "me/port-menu");
        assert!(over_death.contains("● helper"), "{over_death}");
    }

    #[test]
    fn the_main_checkouts_row_for_its_cold_agent_marks_what_it_left() {
        let heading = |state: State| {
            let mut app = app();
            // Stopped a minute ago, so it is listed under the heading.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let stopped = crate::agents::Agent {
                active_at: Some(now - 60),
                ..agent("on-main", "jm", Status::Cold)
            };
            let mut main = tree("/repo/app", "main", "trunk", vec![stopped]);
            main.is_main = true;
            main.status = "checkout".into();
            app.trees.insert(0, main);
            let mut reports = app.reports.clone();
            reports.push(report("jm", "/repo/app", state, "Which?", 60));
            app.apply_reports(reports);
            crate::ui::tests::screen_lines(&app, 200, 40)
                .into_iter()
                .find(|l| l.contains("└ on-main"))
                .unwrap()
        };
        let died = heading(State::Failed);
        assert!(died.contains("✗ on-main"), "{died}");
        let asking = heading(State::Blocked);
        assert!(asking.contains("● on-main"), "{asking}");
    }

    #[test]
    fn the_main_checkouts_heading_shows_no_cold_agent_with_nothing_to_say() {
        let mut app = app();
        let mut main = tree(
            "/repo/app",
            "main",
            "trunk",
            vec![agent("on-main", "jm", Status::Cold)],
        );
        main.is_main = true;
        main.status = "checkout".into();
        app.trees.insert(0, main);
        let mut reports = app.reports.clone();
        reports.push(report("jm", "/repo/app", State::Working, "Building", 60));
        app.apply_reports(reports);
        let heading = crate::ui::tests::screen_lines(&app, 200, 40)
            .into_iter()
            .find(|l| l.contains("main checkout"))
            .unwrap();
        assert!(!heading.contains("on-main"), "{heading}");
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
}
