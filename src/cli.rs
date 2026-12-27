//! treetop's commands that print and exit rather than open the screen:
//! `status`, `send`, `dispatch`, `resume`, `return`, `guard`, `tickets`,
//! `tickets new` and `pick`.
//! They are how the assistant sees and steers the other agents, and work as
//! well from any shell. Each reads only what it needs, so a call costs the assistant one
//! small JSON read.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::agents::{self, Status};
use crate::app::report_state;
use crate::assistant;
use crate::builtin;
use crate::cache;
use crate::chat::Chats;
use crate::dispatch::Recipient;
use crate::guard::{self, Caller};
use crate::jobs::{self, Job, Kind, Launch};
use crate::live;
use crate::plugin;
use crate::pool::{self, Tree};
use crate::reports::{self, Report, State as ReportState};
use crate::ship;
use crate::sidecar;
use crate::tickets::Filters;
use crate::tree_issues::{Key, TreeIssues};
use crate::watch::Check;
use linear::Issue;

const USAGE: &str = "usage:
  treetop                          open the pool view
  treetop issues                   open it on the Issues screen
  treetop serve [--port N]         serve treetop to a phone, on 127.0.0.1, shared
                                   with the config's `share`, `tether share` by default
  treetop serve --install [--port N]
                                   keep it running as a systemd user service
  treetop serve --uninstall        stop and remove the service
  treetop update [vX.Y.Z]          install the latest release, or the one named,
                                   over this binary, and restart the service
  treetop status                   every tree, agent, report and PR, as JSON
  treetop send <tree|agent> <msg>  type a message into an agent's chat and send it
  treetop dispatch <new|main|N> <task>
                                   start a new agent on a task in a fresh tree,
                                   the main checkout or tree N
  treetop resume <tree|job>        start a stopped or failed agent again in its
                                   tree, with its conversation and flags
  treetop return <tree>            give a tree back to the pool: one you hold, or
                                   one whose PR merged with nothing unpushed or
                                   uncommitted; never one something runs in
  treetop guard <tree> [--in-tree] whether you may return the tree, or with
                                   --in-tree run a command that acts on it
  treetop hook pre-tool-use        Claude Code's PreToolUse hook: holds an agent's
                                   shell commands to the guard
  treetop tickets [--mine] [words] this repository's open tickets, from its ticket source
  treetop tickets new --title <t> --body <file> [--image <path>]...
                                   file a ticket in that source, each image uploaded
                                   and shown in its description
  treetop pick <ID>                pick a ticket up: an agent on it in a fresh tree
  treetop keys                     every action, where it is read, its keys,
                                   with the config's [keys], and what it does
  treetop keys --init              add every action to the config's [keys],
                                   commented out, to uncomment and change
  treetop plugins                  every plugin, built in or found, and what each is
  treetop plugin <name>            answer one request on stdin as a built-in plugin
  treetop -C <dir> <command>       run the command as if treetop started in dir";

/// How long `send` waits for every message to go in.
const SEND_TIMEOUT: Duration = Duration::from_secs(45);

/// How long a chat is kept open after its message went in, so the Enter
/// reaches the session before the chat client is ended.
const SEND_GRACE: Duration = Duration::from_secs(1);

/// The size of the terminal a message is typed into, unseen.
const SEND_SIZE: (u16, u16) = (40, 120);

/// Answers `--help`, `--version` and `plugins`, which need no repository,
/// so they work from any directory. None for every other command.
pub fn answer_anywhere(args: &[String]) -> Option<String> {
    match args {
        [flag] if flag == "-h" || flag == "--help" || flag == "help" => Some(USAGE.into()),
        [flag] if flag == "-V" || flag == "--version" => {
            Some(format!("treetop {}", env!("CARGO_PKG_VERSION")))
        }
        [command] if command == "plugins" => Some(plugins()),
        _ => None,
    }
}

/// One line per file in the plugin directory: its name, kind, path and
/// ops, or why treetop cannot use it; then each built-in none replaces.
fn plugins() -> String {
    let Some(dir) = plugin::dir() else {
        return "no plugin directory: neither XDG_CONFIG_HOME nor HOME is set".into();
    };
    let found = plugin::discover(&dir);
    let mut lines: Vec<String> = found
        .iter()
        .map(|found| match &found.description {
            Ok(d) => format!(
                "{:<16} {:<8} {} ({})",
                d.name,
                d.kind.label(),
                found.path.display(),
                d.ops.join(", ")
            ),
            Err(err) => format!("{:<16} {:<8} {}: {err}", "-", "-", found.path.display()),
        })
        .collect();
    if found.is_empty() {
        lines.push(format!("no plugins in {}", dir.display()));
    }
    let replaced = |name: &str| {
        found
            .iter()
            .any(|f| f.description.as_ref().is_ok_and(|d| d.name == name))
    };
    for (name, kind) in builtin::KINDS {
        if !replaced(name) {
            lines.push(format!(
                "{name:<16} {:<8} built in (treetop plugin {name})",
                kind.label()
            ));
        }
    }
    lines.join("\n")
}

/// Runs the command `args` names, from the main checkout `checkout`; it was
/// run in `start`.
pub fn run(args: &[String], checkout: &Path, start: &Path) -> Result<()> {
    match args {
        [command] if command == "status" => status(checkout),
        [command, target, message @ ..] if command == "send" && !message.is_empty() => {
            send(checkout, target, &message.join(" "))
        }
        [command, place, task @ ..] if command == "dispatch" && !task.is_empty() => {
            dispatch(checkout, place, &task.join(" "))
        }
        [command, target] if command == "resume" => resume(checkout, target),
        [command, name] if command == "return" => give_back(checkout, name, start),
        [command, name] if command == "guard" => check(checkout, name, false, start),
        [command, name, flag] if command == "guard" && flag == "--in-tree" => {
            check(checkout, name, true, start)
        }
        [command, new, rest @ ..] if command == "tickets" && new == "new" => {
            file_ticket(checkout, rest, start)
        }
        [command, rest @ ..] if command == "tickets" => tickets(checkout, rest),
        [command, id] if command == "pick" => pick(checkout, id),
        _ => bail!("{USAGE}"),
    }
}

/// The pool as treehouse lists it now, with the main checkout first.
fn listing(checkout: &Path) -> Result<Vec<Tree>> {
    let (mut trees, raw) = pool::status(checkout)?;
    cache::write(checkout, &raw);
    trees.insert(0, pool::main_tree(checkout));
    Ok(trees)
}

/// The last listing the screen saved, which is enough to find an agent's
/// tree and costs nothing; a live one when there is none.
fn cached_listing(checkout: &Path) -> Result<Vec<Tree>> {
    match cache::read(checkout) {
        Some(mut trees) => {
            trees.insert(0, pool::main_tree(checkout));
            Ok(trees)
        }
        None => listing(checkout),
    }
}

/// Fills in each tree's processes and agents.
pub fn read_agents(trees: &mut [Tree]) {
    let processes = live::processes(trees);
    let sidecars = sidecar::read_all(trees);
    let mut agents = agents::find(trees, &processes, &sidecars);
    for tree in trees.iter_mut() {
        tree.processes = processes.get(&tree.path).cloned().unwrap_or_default();
        tree.agents = agents.remove(&tree.path).unwrap_or_default();
        tree.sidecar = sidecars.get(&tree.path).cloned().map(Box::new);
    }
}

/// Fills in where each held tree's PR stands, as the repository's ship
/// plugins say; a plugin that cannot say leaves it out. Returns why any
/// could not, so a PR left out is not taken for none.
pub fn read_ship(checkout: &Path, trees: &mut [Tree]) -> Option<String> {
    let (plugins, missing) = ship::plugins(checkout);
    let mut why: Vec<String> = missing
        .iter()
        .map(|name| format!("{name}: no ship plugin by that name"))
        .collect();
    match ship::status(&plugins, checkout, &ship::asked(trees)) {
        Ok(ship::Answer {
            mut ships,
            failures,
        }) => {
            why.extend(failures);
            for tree in trees.iter_mut() {
                tree.ship = ships.remove(&tree.path).map(Box::new);
            }
        }
        Err(err) => why.push(err.to_string()),
    }
    (!why.is_empty()).then(|| why.join("; "))
}

/// The tickets of the trees whose PRs have merged, each with its issue source.
pub fn merged_tickets(trees: &[Tree]) -> Vec<(&str, Option<&str>)> {
    trees
        .iter()
        .filter(|t| {
            t.ship
                .as_ref()
                .is_some_and(|s| s.stage == ship::Stage::Merged)
        })
        .filter_map(|t| {
            let record = t.sidecar.as_ref()?;
            Some((record.ticket.as_deref()?, record.source.as_deref()))
        })
        .collect()
}

/// The tickets the merged trees' tickets leave with nothing blocking them,
/// and nobody working on them yet.
pub fn ready_after_merges(checkout: &Path, trees: &[Tree]) -> Vec<String> {
    let worked_on = |id: &String| {
        trees
            .iter()
            .any(|t| t.sidecar.as_ref().and_then(|s| s.ticket.as_ref()) == Some(id))
    };
    let mut ready: Vec<String> = merged_tickets(trees)
        .into_iter()
        .filter_map(|(id, source)| {
            crate::tickets::named(source, checkout)
                .and_then(|backend| backend.ready_after(id))
                .ok()
        })
        .flatten()
        .filter(|id| !worked_on(id))
        .collect();
    ready.sort();
    ready.dedup();
    ready
}

fn minutes_since(at: SystemTime, now: SystemTime) -> u64 {
    now.duration_since(at).map_or(0, |age| age.as_secs() / 60)
}

fn report_json(report: &Report, trees: &[Tree], now: SystemTime) -> Value {
    let state = report_state(report, trees);
    json!({
        "job": report.job,
        "name": report.name,
        "state": state.label(),
        "says": report.says(state),
        "minutes_ago": minutes_since(report.updated, now),
    })
}

/// What whoever read the pool knows of it beyond its trees and reports.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// The issues the merged trees' issues leave ready.
    pub ready: Vec<String>,
    /// Why the ship plugins could not say where some PRs stand, so a PR
    /// left out is not taken for none.
    pub ship_error: Option<String>,
    /// Each tree's issue as its source last said, by the tree's path.
    pub issues: HashMap<PathBuf, Value>,
}

/// How `treetop status` gives a tree's issue: what its source said of it,
/// else only its id, with why it could not be read.
pub fn issue_json(key: &Key, issue: Option<&Issue>, error: Option<&str>) -> Value {
    let mut said = match issue {
        Some(issue) => json!({
            "id": issue.id,
            "title": issue.title,
            "state": issue.state,
            "assignee": issue.assignee,
            "url": issue.url,
        }),
        None => json!({ "id": key.id }),
    };
    said["source"] = json!(key.source);
    if let Some(why) = error {
        said["error"] = json!(why);
    }
    said
}

/// Each held tree's issue, read now: the one its record names. One call per
/// source for all of them, so twenty trees on Linear cost one request.
fn read_issues(checkout: &Path, trees: &[Tree]) -> HashMap<PathBuf, Value> {
    let mut resolver = TreeIssues::default();
    resolver.own = crate::tickets::own_name(checkout);
    let keys: Vec<(PathBuf, Key)> = trees
        .iter()
        .filter(|t| t.is_held() && !t.is_main)
        .filter_map(|t| {
            let record = t.sidecar.as_deref();
            let key = resolver.on(
                record.and_then(|r| r.ticket.as_deref()),
                record.and_then(|r| r.source.as_deref()),
            )?;
            Some((t.path.clone(), key))
        })
        .collect();
    let mut by_source: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
    for (_, key) in &keys {
        let ids = by_source.entry(key.source.clone()).or_default();
        if !ids.contains(&key.id) {
            ids.push(key.id.clone());
        }
    }
    let read: HashMap<Option<String>, Result<Vec<Issue>, String>> = by_source
        .into_iter()
        .map(|(source, ids)| {
            let issues = crate::tickets::named(source.as_deref(), checkout)
                .and_then(|backend| backend.issues(&ids));
            (source, issues)
        })
        .collect();
    keys.into_iter()
        .map(|(path, key)| {
            let said = read.get(&key.source);
            let issue = said
                .and_then(|r| r.as_ref().ok())
                .and_then(|issues| issues.iter().find(|i| i.id.eq_ignore_ascii_case(&key.id)));
            let error = match said {
                Some(Err(why)) => Some(why.as_str()),
                Some(Ok(_)) if issue.is_none() => Some("the issue source does not have it"),
                _ => None,
            };
            (path, issue_json(&key, issue, error))
        })
        .collect()
}

/// The one line `summary.needs_you` gives a tree waiting on you.
fn waiting(tree: &Tree, why: String, url: Option<&str>) -> Value {
    json!({ "tree": tree.name, "branch": tree.branch, "why": why, "url": url })
}

/// Why `tree` waits on you: its PR failed, conflicts, was asked for
/// changes or stopped at a gate, or one of its agents asks you something.
fn needs_you(tree: &Tree, reports: &[&Report], trees: &[Tree]) -> Vec<Value> {
    let mut found = Vec::new();
    if let Some(ship) = tree.ship.as_ref().filter(|s| s.stage.needs_you()) {
        let why = format!("{} ({})", ship.label, ship.plugin);
        found.push(waiting(tree, why, ship.url.as_deref()));
    }
    let mut asking: Vec<&str> = tree
        .agents
        .iter()
        .filter(|a| a.status == Some(Status::Waiting) && !assistant::is_assistant(&a.name))
        .map(|a| a.name.as_str())
        .chain(
            reports
                .iter()
                .filter(|r| report_state(r, trees) == ReportState::Blocked)
                .map(|r| r.name.as_str()),
        )
        .collect();
    asking.sort_unstable();
    asking.dedup();
    for name in asking {
        found.push(waiting(tree, format!("agent {name} asks you"), None));
    }
    found
}

/// Every tree that is held or has an agent or report in it, with its agents,
/// reports, PR and issue, then the reports from outside the pool, then a
/// summary of where it all stands. Available trees with nothing in them are
/// only counted. The assistant is left out of what it reads about.
pub fn status_json(trees: &[Tree], reports: &[Report], known: &Known, now: SystemTime) -> Value {
    let reports: Vec<&Report> = reports
        .iter()
        .filter(|r| !assistant::is_assistant(&r.name))
        .collect();
    let holding = |report: &Report| reports::tree_of(report, trees).map(|tree| tree.path.clone());
    let mut listed = Vec::new();
    let mut available = 0;
    let mut stages: BTreeMap<String, usize> = BTreeMap::new();
    let mut waiting_on_you = Vec::new();
    for tree in trees {
        let agents: Vec<Value> = tree
            .agents
            .iter()
            .filter(|a| !assistant::is_assistant(&a.name))
            .map(|a| {
                json!({
                    "name": a.name,
                    "state": a.status.map(|s| s.label()),
                    "says": a.said,
                    "job": a.job,
                    "has_chat": a.attach.is_some(),
                })
            })
            .collect();
        let tree_reports: Vec<Value> = reports
            .iter()
            .filter(|r| holding(r).as_ref() == Some(&tree.path))
            .map(|r| report_json(r, trees, now))
            .collect();
        if !tree.is_held() && agents.is_empty() && tree_reports.is_empty() {
            available += 1;
            continue;
        }
        if let Some(ship) = &tree.ship {
            let stage = json!(ship.stage).as_str().unwrap_or_default().to_string();
            *stages.entry(stage).or_default() += 1;
        }
        let its_reports: Vec<&Report> = reports
            .iter()
            .copied()
            .filter(|r| holding(r).as_ref() == Some(&tree.path))
            .collect();
        waiting_on_you.extend(needs_you(tree, &its_reports, trees));
        listed.push(json!({
            "tree": tree.name,
            "status": tree.status,
            "branch": tree.branch,
            "holder": tree.holder,
            "changed": tree.work.map(|w| w.changed),
            "unpushed": tree.work.map(|w| w.unpushed),
            "staged": tree.work.map(|w| w.staged),
            "unstaged": tree.work.map(|w| w.unstaged),
            "untracked": tree.work.map(|w| w.untracked),
            "ports": tree.ports(),
            "agents": agents,
            "reports": tree_reports,
            "sidecar": tree.sidecar,
            "ship": tree.ship,
            "issue": known.issues.get(&tree.path),
        }));
    }
    let elsewhere: Vec<Value> = reports
        .iter()
        .filter(|r| holding(r).is_none())
        .map(|r| {
            let mut value = report_json(r, trees, now);
            value["dir"] = json!(r.dir);
            value
        })
        .collect();
    json!({
        "summary": {
            "held_trees": listed.len(),
            "prs": stages,
            "needs_you": waiting_on_you,
            "ship_error": known.ship_error,
        },
        "trees": listed,
        "available_trees": available,
        "reports_outside_the_pool": elsewhere,
        "ready": known.ready,
    })
}

/// The pool as treehouse lists it now, with each tree's agents and
/// processes.
pub fn agent_listing(checkout: &Path) -> Result<Vec<Tree>> {
    let mut trees = listing(checkout)?;
    read_agents(&mut trees);
    Ok(trees)
}

/// The pool as treehouse lists it now, with every held tree's agents,
/// processes, git state and PR.
pub fn full_listing(checkout: &Path) -> Result<Vec<Tree>> {
    let mut trees = work_listing(checkout)?;
    read_ship(checkout, &mut trees);
    Ok(trees)
}

/// The pool with every held tree's agents, processes and git state.
fn work_listing(checkout: &Path) -> Result<Vec<Tree>> {
    let mut trees = agent_listing(checkout)?;
    let held: Vec<(PathBuf, Check)> = trees
        .iter()
        .filter(|t| t.is_held())
        .map(|t| (t.path.clone(), Check::Full))
        .collect();
    let mut work = live::work(held);
    for tree in &mut trees {
        tree.work = work.remove(&tree.path).flatten();
    }
    Ok(trees)
}

/// Prints the snapshot an open treetop or `treetop serve` keeps of this
/// workspace when it is fresh, else reads the pool in full, which takes
/// seconds.
fn status(checkout: &Path) -> Result<()> {
    if let Some(status) = crate::snapshot::fresh(checkout) {
        println!("{}", status.trim_end());
        return Ok(());
    }
    let mut trees = work_listing(checkout)?;
    let ship_error = read_ship(checkout, &mut trees);
    let known = Known {
        ready: ready_after_merges(checkout, &trees),
        ship_error,
        issues: read_issues(checkout, &trees),
    };
    let reports = reports::Reader::default().read();
    let status = status_json(&trees, &reports, &known, SystemTime::now());
    println!("{}", serde_json::to_string_pretty(&status)?);
    Ok(())
}

/// Whom `target` names: every agent with a chat in the tree of that number
/// (or `main`), else the agents of that name, else a stopped agent of that
/// name, which `claude attach` starts again. Never the assistant itself.
fn recipients(trees: &[Tree], reports: &[Report], target: &str) -> Vec<Recipient> {
    let chats = |tree: &Tree, is_named: &dyn Fn(&str) -> bool| -> Vec<Recipient> {
        tree.agents
            .iter()
            .filter(|a| !assistant::is_assistant(&a.name) && is_named(&a.name))
            .filter_map(|a| Recipient::of(a, &tree.name))
            .collect()
    };
    if let Some(tree) = trees.iter().find(|t| t.name == target) {
        return chats(tree, &|_| true);
    }
    let named: Vec<Recipient> = trees
        .iter()
        .flat_map(|tree| chats(tree, &|name| name.eq_ignore_ascii_case(target)))
        .collect();
    if !named.is_empty() {
        return named;
    }
    reports
        .iter()
        .filter(|r| !assistant::is_assistant(&r.name) && r.name.eq_ignore_ascii_case(target))
        .max_by_key(|r| r.updated)
        .map(|r| {
            let tree = reports::tree_of(r, trees);
            let is_running = trees
                .iter()
                .flat_map(|t| &t.agents)
                .any(|a| a.job.as_deref() == Some(r.job.as_str()) && a.pid.is_some());
            Recipient::of_job(
                &r.name,
                tree.map_or_else(|| "outside the pool".into(), |t| t.name.clone()),
                &r.job,
                is_running,
            )
        })
        .into_iter()
        .collect()
}

fn send(checkout: &Path, target: &str, message: &str) -> Result<()> {
    let mut trees = cached_listing(checkout)?;
    read_agents(&mut trees);
    let reports = reports::Reader::default().read();
    let to = recipients(&trees, &reports, target);
    if to.is_empty() {
        bail!("no agent with a chat to type into at {target}; `treetop status` lists them");
    }
    let mut chats = Chats::default();
    let (mut delivered, mut failed) = (0, Vec::new());
    let mut typed = 0;
    for recipient in &to {
        let (agent, tree) = (recipient.agent.clone(), recipient.tree.clone());
        if let (true, Some(plugin), Some(id)) =
            (recipient.is_cold, &recipient.plugin, &recipient.job)
        {
            let message = jobs::Message {
                plugin: plugin.clone(),
                id: id.clone(),
                text: message.to_string(),
            };
            match jobs::send_cold(&message) {
                Ok(()) => {
                    println!("sent to {agent} in tree {tree}, starting it again");
                    delivered += 1;
                }
                Err(why) => failed.push((agent, tree, why)),
            }
            continue;
        }
        let hints = recipient.plugin.as_deref().and_then(plugin::screen_of);
        chats.deliver(&recipient.command, message, SEND_SIZE, (agent, tree), hints)?;
        typed += 1;
    }
    let started = Instant::now();
    let (mut typed_in, mut typed_failed) = (0, 0);
    while typed_in + typed_failed < typed && started.elapsed() < SEND_TIMEOUT {
        let pumped = chats.pump();
        for (agent, tree) in pumped.delivered {
            println!("sent to {agent} in tree {tree}");
            typed_in += 1;
        }
        typed_failed += pumped.failed.len();
        failed.extend(pumped.failed);
        thread::sleep(Duration::from_millis(20));
    }
    delivered += typed_in;
    // The Enter has been written; give the session a moment to take it
    // before the chat clients are ended.
    let grace = Instant::now();
    while grace.elapsed() < SEND_GRACE {
        chats.pump();
        thread::sleep(Duration::from_millis(20));
    }
    for (agent, tree, why) in &failed {
        eprintln!("not sent to {agent} in tree {tree}: {why}");
    }
    if delivered < to.len() {
        bail!("sent to {delivered} of {} agent(s)", to.len());
    }
    Ok(())
}

/// One line per open ticket of the repository's source: its id, state and
/// title. `--mine` keeps those assigned to you; other words search titles.
fn tickets(checkout: &Path, args: &[String]) -> Result<()> {
    let source = crate::tickets::own(checkout).map_err(anyhow::Error::msg)?;
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| *a != "--mine")
        .collect();
    let filters = Filters {
        mine: args.iter().any(|a| a == "--mine"),
        query: (!words.is_empty()).then(|| words.join(" ")),
        ..Filters::default()
    };
    let tickets = source.list(&filters).map_err(anyhow::Error::msg)?;
    if tickets.is_empty() {
        println!("no open tickets in {}", source.name());
    }
    for ticket in tickets {
        println!("{:<10} {:<14} {}", ticket.id, ticket.state, ticket.title);
    }
    Ok(())
}

/// What `tickets new` is given: the title, the file the description is in,
/// and the images it shows, `[image 1]` first.
#[derive(Debug, PartialEq, Eq)]
struct Filing {
    title: String,
    body: PathBuf,
    images: Vec<PathBuf>,
}

/// `tickets new`'s arguments, each path taken from `start`, where it was run.
fn filing(args: &[String], start: &Path) -> Result<Filing> {
    let (mut title, mut body, mut images) = (None, None, Vec::new());
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let Some(value) = args.next() else {
            bail!("{flag} takes a value\n{USAGE}");
        };
        match flag.as_str() {
            "--title" => title = Some(value.trim().to_string()),
            "--body" => body = Some(start.join(value)),
            "--image" => images.push(start.join(value)),
            _ => bail!("tickets new takes --title, --body and --image, not {flag}\n{USAGE}"),
        }
    }
    let (Some(title), Some(body)) = (title.filter(|t| !t.is_empty()), body) else {
        bail!("tickets new needs a --title and a --body\n{USAGE}");
    };
    Ok(Filing {
        title,
        body,
        images,
    })
}

/// The type of the image at `path`, by its extension, as Linear is told it.
fn image_type(path: &Path) -> Result<&'static str> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    Ok(match extension.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => bail!("{}: not a PNG, JPEG, GIF or WebP image", path.display()),
    })
}

/// `body` with each image in `urls` embedded wherever it says `[image N]`,
/// N counting from 1, or added at its end where it never does.
fn embed(body: &str, urls: &[String]) -> String {
    let mut body = body.trim_end().to_string();
    for (at, url) in urls.iter().enumerate() {
        let name = format!("image {}", at + 1);
        let shown = format!("![{name}]({url})");
        let named = format!("[{name}]");
        if body.contains(&named) {
            body = body.replace(&named, &shown);
        } else {
            body.push_str(&format!("\n\n{shown}"));
        }
    }
    body
}

/// Files a ticket in the repository's own source, as `tickets new` is given
/// it, uploading its images first so a refused one files nothing, and
/// prints its id and URL.
fn file_ticket(checkout: &Path, args: &[String], start: &Path) -> Result<()> {
    let filing = filing(args, start)?;
    let body = std::fs::read_to_string(&filing.body)
        .map_err(|err| anyhow::anyhow!("{}: {err}", filing.body.display()))?;
    let source = crate::tickets::own(checkout).map_err(anyhow::Error::msg)?;
    let team = match source.team().map_err(anyhow::Error::msg)? {
        Some(team) => team,
        None => bail!("{}: {}", source.name(), issues::READ_ONLY),
    };
    let mut urls = Vec::new();
    for path in &filing.images {
        let content_type = image_type(path)?;
        let bytes =
            std::fs::read(path).map_err(|err| anyhow::anyhow!("{}: {err}", path.display()))?;
        let name = path
            .file_name()
            .map_or_else(|| "image".into(), |n| n.to_string_lossy().into_owned());
        let url = source
            .upload(&name, content_type, &bytes)
            .map_err(|err| anyhow::anyhow!("{}: {err}", path.display()))?;
        urls.push(url);
    }
    let description = embed(&body, &urls);
    let new = linear::NewIssue {
        team_id: team.id.clone(),
        title: filing.title,
        description: (!description.trim().is_empty()).then_some(description),
        ..linear::NewIssue::default()
    };
    let issue = source.create(&new).map_err(anyhow::Error::msg)?;
    println!(
        "filed {} {}",
        issue.id,
        issue.url.as_deref().unwrap_or_default()
    );
    Ok(())
}

/// Picks ticket `id` up as Enter on it does: an agent on it in a fresh tree,
/// unless a tree already has it.
fn pick(checkout: &Path, id: &str) -> Result<()> {
    let mut trees = cached_listing(checkout)?;
    let sidecars = sidecar::read_all(&trees);
    for tree in &mut trees {
        tree.sidecar = sidecars.get(&tree.path).cloned().map(Box::new);
    }
    let picked = trees.iter().find(|t| {
        t.sidecar
            .as_ref()
            .and_then(|s| s.ticket.as_deref())
            .is_some_and(|ticket| ticket.eq_ignore_ascii_case(id))
    });
    if let Some(tree) = picked {
        bail!("{id} is already in tree {}", tree.name);
    }
    let mut job = Job {
        launch: Some(Launch::pick(id.to_string(), checkout.to_path_buf(), None)),
        ..Job::new(Kind::Start, pool::stand_in(PathBuf::from("(new tree)")))
    };
    let (is_ok, output) = jobs::run(&mut job);
    print!("{output}");
    if !is_ok {
        bail!("{id} was not picked up");
    }
    println!("picked up {id} in tree {}", job.tree.name);
    Ok(())
}

fn dispatch(checkout: &Path, place: &str, task: &str) -> Result<()> {
    let (tree, is_new_tree) = match place {
        "new" => (pool::stand_in(PathBuf::from("(new tree)")), true),
        "main" => (pool::main_tree(checkout), false),
        number => match listing(checkout)?.into_iter().find(|t| t.name == number) {
            Some(tree) => (tree, false),
            None => bail!("no tree {number} in the pool; give new, main or a tree number"),
        },
    };
    let mut job = Job {
        launch: Some(Launch::agent(task.to_string(), is_new_tree)),
        ..Job::new(Kind::Start, tree)
    };
    let (is_ok, output) = jobs::run(&mut job);
    print!("{output}");
    if !is_ok {
        bail!("the agent did not start in tree {}", job.tree.name);
    }
    println!("started an agent in tree {}", job.tree.name);
    // Its name comes from a model after it starts, and this process is
    // what puts it in place.
    jobs::wait_for_names();
    Ok(())
}

/// Starts the stopped or failed agent of tree `target` again, or job
/// `target` when no tree has that name.
fn resume(checkout: &Path, target: &str) -> Result<()> {
    let trees = cached_listing(checkout)?;
    let Some(tree) = trees.iter().find(|t| t.name == target) else {
        let id = jobs::resume_job(target).map_err(anyhow::Error::msg)?;
        println!("resumed {target} as {id}");
        return Ok(());
    };
    let mut tree = tree.clone();
    read_agents(std::slice::from_mut(&mut tree));
    let mut job = Job::new(Kind::Resume, tree);
    let (is_ok, output) = jobs::run(&mut job);
    print!("{output}");
    if !is_ok {
        bail!("nothing was resumed in tree {target}");
    }
    Ok(())
}

/// Says whether the guard lets this caller, standing in `start`, return
/// tree `name`, or with `is_in_tree` run a command that acts on it; a
/// refusal fails with the reason. `name` may be a path in the tree.
fn check(checkout: &Path, name: &str, is_in_tree: bool, start: &Path) -> Result<()> {
    let trees = if is_in_tree {
        agent_listing(checkout)?
    } else {
        full_listing(checkout)?
    };
    let path = start.join(name);
    let tree = trees.iter().find(|t| t.name == name).or_else(|| {
        path.canonicalize()
            .ok()
            .and_then(|path| pool::holding(&trees, &path))
    });
    let Some(tree) = tree else {
        bail!("no tree {name} in the pool; `treetop status` lists them");
    };
    let caller = Caller::this(start);
    let verdict = if is_in_tree {
        guard::may_act_in(&trees, tree, &caller)
    } else {
        guard::may_return(&trees, tree, &caller)
    };
    match verdict {
        Ok(()) => {
            println!("ok: tree {}", tree.name);
            Ok(())
        }
        Err(why) => bail!("{why}"),
    }
}

/// Returns tree `name` as treetop's return does, if `guard` lets this
/// caller: never from under a live process, and only a tree it holds or
/// whose work is finished. The caller stands in `start`.
fn give_back(checkout: &Path, name: &str, start: &Path) -> Result<()> {
    let trees = full_listing(checkout)?;
    let Some(tree) = trees.iter().find(|t| t.name == name) else {
        bail!("no tree {name} in the pool; `treetop status` lists them");
    };
    if let Err(why) = guard::may_return(&trees, tree, &Caller::this(start)) {
        bail!("not returned: {why}");
    }
    let runs = crate::keel::status().unwrap_or_default();
    if let Some(run) = crate::keel::holding(&runs, &tree.path) {
        bail!("not returned: {}", crate::keel::refusal(name, run));
    }
    let mut job = Job::new(Kind::Return, tree.clone());
    let (is_ok, output) = jobs::run(&mut job);
    print!("{output}");
    if !is_ok {
        bail!("tree {name} was not returned");
    }
    println!("returned tree {name}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{Agent, Source, Status};
    #[cfg(unix)]
    use crate::jobs::tests::{in_process_of_its_own, tracker_fixture};
    use crate::reports::State;
    #[cfg(unix)]
    use crate::sidecar::Sidecar;

    #[test]
    fn tickets_new_takes_a_title_a_body_and_images_in_order_from_where_it_ran() {
        let args = [
            "--title",
            " Ranked is blank ",
            "--body",
            "draft.md",
            "--image",
            "/s/1.png",
            "--image",
            "2.png",
        ]
        .map(String::from);
        assert_eq!(
            filing(&args, Path::new("/here")).unwrap(),
            Filing {
                title: "Ranked is blank".into(),
                body: PathBuf::from("/here/draft.md"),
                images: vec![PathBuf::from("/s/1.png"), PathBuf::from("/here/2.png")],
            }
        );
        for wrong in [
            &["--title", "x"][..],
            &["--body", "b.md"],
            &["--title", " ", "--body", "b.md"],
            &["--title", "x", "--body"],
            &["--title", "x", "--body", "b.md", "--label", "bug"],
        ] {
            let args: Vec<String> = wrong.iter().map(|a| a.to_string()).collect();
            assert!(filing(&args, Path::new("/here")).is_err(), "{wrong:?}");
        }
        assert!(image_type(Path::new("shot.PNG")).is_ok_and(|t| t == "image/png"));
        assert!(image_type(Path::new("notes.txt")).is_err());
    }

    #[test]
    fn each_image_shows_where_the_body_names_it_else_at_its_end() {
        let urls = ["https://u/1.png", "https://u/2.png"].map(String::from);
        assert_eq!(
            embed("## Evidence\n[image 2] then [image 1]\n", &urls),
            "## Evidence\n![image 2](https://u/2.png) then ![image 1](https://u/1.png)"
        );
        assert_eq!(
            embed("Blank after a switch.", &urls[..1]),
            "Blank after a switch.\n\n![image 1](https://u/1.png)"
        );
        assert_eq!(
            embed("[image 1] before, [image 1] after", &urls[..1]),
            "![image 1](https://u/1.png) before, ![image 1](https://u/1.png) after",
            "named twice, shown twice"
        );
    }

    /// `treetop status` and the phone both ask this; each merged ticket is
    /// read in the source it came from.
    #[test]
    #[cfg(unix)]
    fn a_merge_readies_tickets_in_the_source_of_the_ticket_that_merged() {
        let root = tracker_fixture("status-ready");
        if !in_process_of_its_own(
            "cli::tests::a_merge_readies_tickets_in_the_source_of_the_ticket_that_merged",
            &root,
        ) {
            return;
        }
        let merged = |ticket: &str, source: Option<&str>| Tree {
            ship: Some(Box::new(
                serde_json::from_value(json!({ "branch": "b", "stage": "merged" })).unwrap(),
            )),
            sidecar: Some(Box::new(Sidecar {
                ticket: Some(ticket.into()),
                source: source.map(str::to_string),
                ..Sidecar::leased_now()
            })),
            ..tree("4", "leased", Vec::new())
        };
        let trees = [merged("END-1", None), merged("PER-1", Some("personal"))];
        assert_eq!(
            ready_after_merges(&root.join("main"), &trees),
            ["END-2", "PER-2"]
        );
        assert_eq!(merged_tickets(&trees)[1], ("PER-1", Some("personal")));
    }

    fn tree(name: &str, status: &str, agents: Vec<Agent>) -> Tree {
        Tree {
            name: name.into(),
            status: status.into(),
            branch: Some(format!("feature/{name}")),
            agents,
            ..pool::stand_in(PathBuf::from(format!("/p/{name}/app")))
        }
    }

    fn agent(name: &str, job: &str) -> Agent {
        Agent {
            name: name.into(),
            pid: Some(1),
            status: Some(Status::Busy),
            source: Source::Plugin,
            is_background: true,
            attach: Some(vec!["claude".into(), "attach".into(), job.into()]),
            job: Some(job.into()),
            plugin: None,
            active_at: None,
            answered_at: None,
            said: None,
            context: None,
            spend: None,
            label: None,
        }
    }

    fn report(job: &str, name: &str, state: State, dir: &str) -> Report {
        Report {
            job: job.into(),
            name: name.into(),
            state,
            needs: (state == State::Blocked).then(|| format!("{name} says")),
            text: format!("{name} says"),
            dir: Some(PathBuf::from(dir)),
            updated: SystemTime::UNIX_EPOCH,
            steps: Vec::new(),
            waits_on: None,
        }
    }

    fn pool() -> (Vec<Tree>, Vec<Report>) {
        let trees = vec![
            tree("4", "leased", vec![agent("fix-login", "aa")]),
            tree("7", "available", vec![]),
            tree("8", "leased", vec![agent(assistant::NAME, "cc")]),
        ];
        let reports = vec![
            report("aa", "fix-login", State::Blocked, "/p/4/app"),
            report("bb", "old-task", State::Stopped, "/home/me/elsewhere"),
            report("cc", assistant::NAME, State::Working, "/p/8/app"),
        ];
        (trees, reports)
    }

    #[test]
    fn status_lists_what_is_held_counts_the_rest_and_leaves_out_the_assistant() {
        let (trees, reports) = pool();
        let status = status_json(&trees, &reports, &Known::default(), SystemTime::UNIX_EPOCH);
        let listed: Vec<&str> = status["trees"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["tree"].as_str().unwrap())
            .collect();
        assert_eq!(listed, ["4", "8"]);
        assert_eq!(status["available_trees"], 1);
        let four = &status["trees"][0];
        assert_eq!(four["agents"][0]["name"], "fix-login");
        assert_eq!(four["reports"][0]["state"], "needs you");
        assert_eq!(four["reports"][0]["says"], "fix-login says");
        assert_eq!(status["trees"][1]["agents"], json!([]));
        assert_eq!(status["trees"][1]["reports"], json!([]));
        assert_eq!(status["reports_outside_the_pool"][0]["name"], "old-task");
    }

    #[test]
    fn status_says_the_question_while_it_asks_and_its_own_last_message_once_answered() {
        let (mut trees, mut reports) = pool();
        reports[0].needs = Some("Postgres or SQLite?".into());
        trees[0].agents[0].said = Some("Running the migrations.".into());
        let four = |trees: &[Tree]| {
            status_json(trees, &reports, &Known::default(), SystemTime::UNIX_EPOCH)["trees"][0]
                .clone()
        };
        let asking = four(&trees);
        assert_eq!(asking["reports"][0]["state"], "needs you");
        assert_eq!(asking["reports"][0]["says"], "Postgres or SQLite?");
        assert_eq!(asking["agents"][0]["says"], "Running the migrations.");
        // A prompt typed to it after its report answered it.
        trees[0].agents[0].answered_at = Some(10);
        let answered = four(&trees);
        assert_eq!(answered["reports"][0]["state"], "working");
        assert_eq!(answered["reports"][0]["says"], "fix-login says");
    }

    #[test]
    fn the_summary_counts_prs_and_says_what_waits_on_you() {
        let (mut trees, reports) = pool();
        let ship = |stage: &str, label: &str| {
            let mut ship: crate::ship::Ship = serde_json::from_value(json!({
                "branch": "b", "stage": stage, "label": label,
                "url": "https://github.com/o/r/pull/12",
            }))
            .unwrap();
            ship.plugin = "github".into();
            Some(Box::new(ship))
        };
        trees[0].ship = ship("conflicts", "#12 conflicts");
        trees[2].ship = ship("queued", "#13 queued");
        let issue = json!({ "id": "END-1", "state": "In Progress", "source": null });
        let known = Known {
            ready: vec!["END-2".into()],
            ship_error: Some("github: gh is not installed".into()),
            issues: HashMap::from([(trees[0].path.clone(), issue.clone())]),
        };
        let status = status_json(&trees, &reports, &known, SystemTime::UNIX_EPOCH);
        let summary = &status["summary"];
        assert_eq!(summary["held_trees"], 2);
        assert_eq!(summary["prs"], json!({ "conflicts": 1, "queued": 1 }));
        assert_eq!(
            summary["needs_you"],
            json!([
                { "tree": "4", "branch": "feature/4", "why": "#12 conflicts (github)",
                  "url": "https://github.com/o/r/pull/12" },
                { "tree": "4", "branch": "feature/4", "why": "agent fix-login asks you",
                  "url": null },
            ])
        );
        assert_eq!(summary["ship_error"], "github: gh is not installed");
        assert_eq!(status["trees"][0]["issue"], issue);
        assert_eq!(status["trees"][1]["issue"], Value::Null);
        assert_eq!(status["ready"], json!(["END-2"]));
    }

    #[test]
    fn send_finds_a_tree_by_number_an_agent_by_name_or_a_stopped_one() {
        let (trees, reports) = pool();
        let by_tree = recipients(&trees, &reports, "4");
        assert_eq!(by_tree[0].agent, "fix-login");
        assert_eq!(by_tree[0].command, ["claude", "attach", "aa"]);
        assert_eq!(recipients(&trees, &reports, "FIX-LOGIN")[0].tree, "4");
        let stopped = recipients(&trees, &reports, "old-task");
        assert_eq!(stopped[0].command, ["claude", "attach", "bb"]);
        assert_eq!(stopped[0].tree, "outside the pool");
        assert!(recipients(&trees, &reports, "8").is_empty(), "never itself");
        assert!(recipients(&trees, &reports, assistant::NAME).is_empty());
        assert!(recipients(&trees, &reports, "nobody").is_empty());
    }
}
