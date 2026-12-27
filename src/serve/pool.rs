//! The pool as the phone draws it: a group per base, as [2] has a board per
//! base, then Parked, with the trees waiting on you lifted out above them,
//! and each tree as a card carrying what its row shows. Built from the
//! screen's own `App`, so the marks and order are the list's, not a second
//! reading; the phone does not split a base by status as [2] does.

use crate::marks::Said;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::agents::Status;
use crate::app::{App, Group};
use crate::pool::Tree;

/// The whole Pool screen.
pub fn pool_json(app: &App, workspace: &str) -> Value {
    let now = now();
    let main = app.trees.iter().find(|t| t.is_main);
    let mut needs_you = Vec::new();
    let mut groups = Vec::new();
    let bases = bases(app);
    for base in &bases {
        let mut cards = Vec::new();
        let in_base =
            |t: &Tree| !t.is_main && !App::is_parked(t) && app.board_of(t).as_ref() == Some(base);
        for tree in members(app, in_base) {
            if app.needs_you(tree) {
                needs_you.push(card(app, tree, now));
            } else {
                cards.push(card(app, tree, now));
            }
        }
        let checkout = main
            .filter(|m| m.branch.as_ref() == Some(base))
            .map(|m| json!({ "ports": m.ports(), "git": git(m) }));
        if cards.is_empty() && checkout.is_none() {
            continue;
        }
        groups.push(json!({
            "base": base,
            "checkout": checkout,
            "cards": cards,
        }));
    }
    let parked: Vec<Value> = members(app, |t| app.group_of(t) == Some(Group::Parked))
        .into_iter()
        .map(|t| card(app, t, now))
        .collect();
    json!({
        "workspace": workspace,
        // The listing on show is the last one saved, not yet a live one.
        "is_stale": app.is_cached,
        "error": app.error,
        "needs_you": needs_you,
        "groups": groups,
        "free": app.trees.iter().filter(|t| !t.is_held()).count(),
        "parked": parked,
        "bases": bases,
    })
}

/// The bases the phone groups trees under: each one with a board in [2],
/// and the main checkout's branch, whose group carries the checkout's ports
/// and git state whether or not an agent works there.
fn bases(app: &App) -> Vec<String> {
    let mut bases = app.bases_in_use();
    let branch = app
        .trees
        .iter()
        .find(|t| t.is_main)
        .and_then(|t| t.branch.clone());
    if let Some(branch) = branch.filter(|b| !bases.contains(b)) {
        bases.push(branch);
        // The pool's first, as [2]'s boards are, then by name.
        bases.sort_by_key(|b| (Some(b) != app.base.as_ref(), b.clone()));
    }
    bases
}

/// Seconds since the epoch, which `active_ago` counts back from.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The trees `is_member` takes, in the order of a group in the list,
/// folded or not.
fn members(app: &App, is_member: impl Fn(&Tree) -> bool) -> Vec<&Tree> {
    let mut trees: Vec<&Tree> = app.trees.iter().filter(|t| is_member(t)).collect();
    trees.sort_by_cached_key(|t| app.order_in_group(t));
    trees
}

/// One tree as a card: what its row in the list says, its mark, task and
/// second line as `row`.
pub fn card(app: &App, tree: &Tree, now: u64) -> Value {
    let agents = App::agents_of(tree);
    let says = app.says(tree);
    // As the lists have it, so the card and its section agree.
    let mark = match (crate::marks::said(app, tree), agents.first()) {
        (Some(Said::NeedsYou), _) => "waiting",
        (Some(Said::Done), _) => "done",
        (Some(Said::Died), _) => "failed",
        (_, Some(agent)) => match agent.status {
            Some(Status::Waiting) => "waiting",
            Some(Status::Busy) => "busy",
            Some(Status::Idle) => "idle",
            Some(Status::Cold) => "cold",
            None => "unknown",
        },
        (_, None) if tree.is_held() && app.is_agents_read => "no-agent",
        (_, None) => "none",
    };
    let ticket = app.issue_on(tree).map(|key| key.id);
    let row = crate::marks::row(app, tree);
    json!({
        "tree": tree.name,
        "title": title(tree.branch.as_deref(), ticket.as_deref()),
        "branch": tree.branch,
        "ticket": ticket,
        "mark": mark,
        "row": {
            "mark": row.mark,
            "task": row.task,
            "line": row.line,
        },
        "says": says
            .map(|i| i.report.says(i.state).to_string())
            .filter(|t| !t.is_empty()),
        "needs_you": app.needs_you(tree),
        "parked": App::is_parked(tree),
        "git": git(tree),
        "ports": tree.ports(),
        "pr": tree.ship.as_ref().map(|s| json!({
            "label": s.label,
            "stage": s.stage,
            "url": s.url,
        })),
        "active_ago": app.active_at(tree).map(|at| now.saturating_sub(at)),
        "run": app.run_of(tree).map(|run| json!({
            "playbook": run.playbook,
            "step": run.step(),
            "step_title": run.step_title(),
            "state": run.state,
            "goal": run.goal,
            "attention": run.attention,
            "stale": run.stale,
            "holds": run.holds_tree(),
        })),
    })
}

/// The tree's git state as the GIT column counts it; `unknown` where git
/// could not read a held tree, and null for a free one.
fn git(tree: &Tree) -> Value {
    match tree.work {
        Some(w) => json!({
            "unpushed": w.unpushed,
            "staged": w.staged,
            "unstaged": w.unstaged,
            "untracked": w.untracked,
        }),
        None if tree.is_held() => json!("unknown"),
        None => Value::Null,
    }
}

/// What a card is headed with: the issue the tree works on and the slug
/// after it on the branch's last segment, as `END-123 fix-login` for
/// `anthony/END-123-fix-login`; the segment alone when the tree works on no
/// issue; None for a tree on no branch.
fn title(branch: Option<&str>, ticket: Option<&str>) -> Option<String> {
    let segment = branch?.rsplit('/').next()?;
    let Some(ticket) = ticket else {
        return Some(segment.to_string());
    };
    let rest = segment
        .get(..ticket.len())
        .filter(|head| head.eq_ignore_ascii_case(ticket))
        .map(|_| segment[ticket.len()..].trim_start_matches(['-', '_']));
    Some(match rest {
        Some("") => ticket.to_string(),
        Some(rest) => format!("{ticket} {rest}"),
        None => format!("{ticket} {segment}"),
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::reports::State;

    #[test]
    fn a_card_is_headed_by_its_ticket_and_slug() {
        let cases = [
            (
                Some("anthony/END-123-fix-login"),
                Some("END-123"),
                Some("END-123 fix-login"),
            ),
            (
                Some("anthony/end-123-fix-login"),
                Some("END-123"),
                Some("END-123 fix-login"),
            ),
            (Some("anthony/END-123"), Some("END-123"), Some("END-123")),
            (Some("feature/copy-tweak"), None, Some("copy-tweak")),
            (Some("main"), None, Some("main")),
            (
                Some("anthony/fix-login"),
                Some("END-9"),
                Some("END-9 fix-login"),
            ),
            (
                Some("anthonyb8/anb-14-treetop-mobile"),
                None,
                Some("anb-14-treetop-mobile"),
            ),
            (Some("v2-release"), None, Some("v2-release")),
            (None, Some("END-1"), None),
        ];
        for (branch, ticket, want) in cases {
            assert_eq!(
                title(branch, ticket).as_deref(),
                want,
                "{branch:?} {ticket:?}"
            );
        }
    }

    /// ANB-163: the card names only the issue the tree works on, never one
    /// its branch happens to name.
    #[test]
    fn a_card_is_headed_by_its_trees_issue_not_its_branchs() {
        let mut app = pool();
        let twelve = |app: &App| {
            let tree = app.trees.iter().find(|t| t.name == "12").unwrap();
            card(app, tree, 0)
        };
        assert_eq!(twelve(&app)["title"], "END-131-copy-tweak");
        assert_eq!(twelve(&app)["ticket"], Value::Null);
        app.runs = crate::keel::parse(
            r#"[{"tree":"/pool/12","playbook":"issue","state":"active","issues":["END-131"],
                 "goal":"Copy","steps":[{"title":"Audit it","state":"doing"}],"current":1}]"#,
        );
        assert_eq!(twelve(&app)["title"], "END-131 copy-tweak");
        assert_eq!(twelve(&app)["ticket"], "END-131");
    }

    use std::collections::{BTreeSet, HashMap};
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::agents::{Agent, Source};
    use crate::pool::Work;
    use crate::reports::Report;

    pub fn tree(name: &str, branch: &str) -> Tree {
        Tree {
            name: name.into(),
            status: "leased".into(),
            branch: Some(branch.into()),
            holder: Some("me".into()),
            path: PathBuf::from(format!("/pool/{name}")),
            leased_at: None,
            processes: Vec::new(),
            agents: Vec::new(),
            work: Some(Work::default()),
            is_main: false,
            sidecar: None,
            ship: None,
        }
    }

    fn agent(name: &str, status: Status, active_at: u64) -> Agent {
        Agent {
            name: name.into(),
            pid: Some(1),
            status: Some(status),
            source: Source::Plugin,
            is_background: true,
            attach: None,
            job: Some(format!("job-{name}")),
            plugin: Some("claude".into()),
            active_at: Some(active_at),
            answered_at: None,
            said: None,
            context: None,
            spend: None,
            label: None,
        }
    }

    /// A pool of four held trees and one free: 12 idle, 14 busy and more
    /// recently active, 17 whose agent asks a question, 9 with no agent.
    pub fn pool() -> App {
        let mut app = App::new(None);
        let free = Tree {
            status: "available".into(),
            branch: None,
            holder: None,
            work: None,
            ..tree("3", "")
        };
        app.set_trees(vec![
            tree("12", "me/END-131-copy-tweak"),
            tree("14", "me/END-140-rate-limits"),
            tree("17", "me/END-123-fix-login"),
            tree("9", "me/END-118-csv-export"),
            free,
        ]);
        app.apply_agents(&HashMap::from([
            (
                PathBuf::from("/pool/12"),
                vec![agent("copy", Status::Idle, 100)],
            ),
            (
                PathBuf::from("/pool/14"),
                vec![agent("limits", Status::Busy, 300)],
            ),
            (
                PathBuf::from("/pool/17"),
                vec![agent("login", Status::Busy, 200)],
            ),
        ]));
        app.apply_reports(vec![Report {
            job: "job-login".into(),
            name: "login".into(),
            state: State::Blocked,
            needs: Some("Clerk or Supabase?".into()),
            text: "Reading the auth docs.".into(),
            dir: Some(PathBuf::from("/pool/17")),
            updated: UNIX_EPOCH + Duration::from_secs(200),
            steps: Vec::new(),
            waits_on: None,
        }]);
        app
    }

    #[test]
    fn the_pool_lifts_what_needs_you_and_keeps_the_list_s_order() {
        let json = pool_json(&pool(), "app");
        let trees = |cards: &Value| -> Vec<String> {
            cards
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["tree"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(trees(&json["needs_you"]), ["17"]);
        assert_eq!(json["needs_you"][0]["mark"], "waiting");
        assert_eq!(json["needs_you"][0]["says"], "Clerk or Supabase?");
        assert_eq!(
            json["needs_you"][0]["row"],
            json!({"mark": "asks", "task": "login", "line": "asks: Clerk or Supabase?"})
        );
        let cards = &json["groups"][0]["cards"];
        assert_eq!(trees(cards), ["14", "12", "9"]);
        let marks: Vec<&str> = cards
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["mark"].as_str().unwrap())
            .collect();
        // Tree 12's agent sits idle after its turn: done, not just idle.
        assert_eq!(marks, ["busy", "done", "no-agent"]);
        assert_eq!(json["free"], 1);
    }

    /// ANB-168: a tree a treetop with a Backburner put there reaches the
    /// phone as parked, under Parked, so it shows an Unpark.
    #[test]
    fn a_tree_on_the_old_backburner_is_a_parked_card_under_parked() {
        let mut app = pool();
        let record: crate::sidecar::Sidecar =
            serde_json::from_str(r#"{"version":1,"leased_at":1,"backburner":true}"#).unwrap();
        app.apply_sidecars(HashMap::from([(PathBuf::from("/pool/9"), record)]));
        let json = pool_json(&app, "app");
        let parked = json["parked"].as_array().unwrap();
        assert_eq!(parked.len(), 1, "{json:#}");
        assert_eq!(parked[0]["tree"], "9");
        assert_eq!(parked[0]["parked"], true);
        let in_groups = json["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["cards"].as_array().unwrap())
            .any(|c| c["tree"] == "9");
        assert!(!in_groups, "{json:#}");
    }

    #[test]
    fn the_checkouts_branch_keeps_its_group_with_no_agent_and_no_trees_there() {
        // ANB-165 gave [2] a board per base and the checkout a row only while
        // an agent works there; the phone still shows it on its branch.
        let mut app = pool();
        app.base = Some("development".into());
        let mut main = crate::pool::main_tree(std::path::Path::new("/repo"));
        main.branch = Some("feature/spike".into());
        let mut trees = app.trees.clone();
        trees.insert(0, main);
        app.set_trees(trees);
        let json = pool_json(&app, "app");
        let group = json["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["base"] == "feature/spike")
            .unwrap_or_else(|| panic!("no group for the checkout's branch: {json:#}"));
        assert_eq!(group["checkout"]["git"], "unknown");
        assert!(group["checkout"]["ports"].is_array());
        assert_eq!(json["bases"], json!(["development", "feature/spike"]));
    }

    /// The fields an interface in `web/src/api.ts` declares itself, by
    /// name; those it extends are the other interface's.
    pub fn declared(interface: &str) -> BTreeSet<String> {
        let api = include_str!("../../web/src/api.ts");
        let start = [" {", " extends "]
            .iter()
            .find_map(|after| api.find(&format!("export interface {interface}{after}")))
            .unwrap_or_else(|| panic!("api.ts has no {interface}"));
        let body = &api[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find("\n}").unwrap()];
        body.lines()
            .filter_map(|line| line.trim().split_once(':'))
            .map(|(name, _)| name.trim().trim_end_matches('?').to_string())
            .filter(|name| !name.starts_with('/') && !name.starts_with('*'))
            .collect()
    }

    pub fn keys(value: &Value) -> BTreeSet<String> {
        value.as_object().unwrap().keys().cloned().collect()
    }

    #[test]
    fn a_card_marks_a_tree_as_its_lists_have_it() {
        use crate::agents::{Agent, Source};
        let helper = |status: Status| Agent {
            name: "helper".into(),
            pid: Some(1),
            status: Some(status),
            source: Source::Plugin,
            is_background: true,
            attach: None,
            job: Some("jx".into()),
            plugin: None,
            active_at: Some(now() - 5),
            answered_at: None,
            said: None,
            context: None,
            spend: None,
            label: None,
        };
        let mark = |status: Status, tree: &str| {
            let mut app = crate::marks::tests::app();
            let t = app.trees.iter_mut().find(|t| t.name == tree).unwrap();
            t.agents.push(helper(status));
            let t = app.trees.iter().find(|t| t.name == tree).unwrap();
            card(&app, t, now())["mark"].as_str().unwrap().to_string()
        };
        // Tree 2's report says done; tree 9's that its agent died.
        assert_eq!(mark(Status::Waiting, "2"), "waiting", "an agent asking");
        assert_eq!(mark(Status::Waiting, "9"), "waiting", "over a death");
        assert_eq!(mark(Status::Busy, "2"), "busy", "a busy lead");
    }

    #[test]
    fn the_json_has_exactly_the_fields_the_app_reads() {
        let mut app = pool();
        app.runs = crate::keel::parse(
            r#"[{"tree":"/pool/12","playbook":"bug-fix","state":"active","goal":"g",
                 "steps":[{"title":"Reproduce it","state":"doing"}],"current":1}]"#,
        );
        let json = pool_json(&app, "app");
        let cards: Vec<&Value> = json["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["cards"].as_array().unwrap())
            .collect();
        let run = cards
            .iter()
            .find_map(|c| c["run"].as_object())
            .expect("the tree with a run carries it");
        assert_eq!(
            run.keys().cloned().collect::<BTreeSet<_>>(),
            declared("Run")
        );
        assert_eq!(run["step"], "1/1");
        assert_eq!(run["holds"], true);
        assert_eq!(keys(&json), declared("Pool"));
        assert_eq!(keys(&json["needs_you"][0]), declared("Card"));
        assert_eq!(keys(&json["needs_you"][0]["row"]), declared("Row"));
        assert_eq!(keys(&json["groups"][0]), declared("Group"));
        assert_eq!(keys(&json["groups"][0]["cards"][0]["git"]), declared("Git"));
    }
}
