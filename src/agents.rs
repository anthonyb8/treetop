//! Which coding agent is working in each tree, read from what agents already
//! leave behind, so nothing has to wrap or configure them. Three sources, each
//! answering which agents are alive and which directory each works in:
//!
//! - `holder`: an `agent.json` any agent or wrapper may write into the tree's
//!   git directory, the one open convention.
//! - agent plugins' `find`, Claude Code's built in (`claude`), which also
//!   report cold agents: ones not running now that can be started again.
//! - `procs`: a known agent's process standing in the tree, for any agent
//!   started inside it.
//!
//! A source that cannot read its files yields nothing rather than an error.

pub mod claude;
mod holder;
mod procs;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;

use crate::plugin::{self, Context, Kind, Seen, Spend, Usage};
use crate::pool::{self, Process, Tree};
use crate::sidecar::Sidecar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Busy,
    Idle,
    /// Waiting on you: a question or a permission prompt. A finished turn
    /// reads idle.
    Waiting,
    /// Not running: its session ended, and opening it starts it again.
    Cold,
}

impl Status {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "busy" => Some(Status::Busy),
            "idle" => Some(Status::Idle),
            // `shell` is left unread: its turn ended with a background shell
            // running, which may wake it (a build) or never end (a dev
            // server). Its job's own report, working or done, says which.
            "waiting" => Some(Status::Waiting),
            "cold" => Some(Status::Cold),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Busy => "busy",
            Status::Idle => "idle",
            Status::Waiting => "waiting",
            Status::Cold => "cold",
        }
    }
}

/// Where an agent was seen, most specific first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Holder,
    /// An agent plugin, Claude Code's built in among them.
    Plugin,
    Process,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Holder => "agent.json",
            Source::Plugin => "plugin",
            Source::Process => "process",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    /// None for an agent with no process now: a cold one, which can be
    /// started again.
    pub pid: Option<u32>,
    /// None where the source cannot say, as a bare process cannot.
    pub status: Option<Status>,
    pub source: Source,
    /// Runs with no terminal of its own, so there is no pane to switch to.
    pub is_background: bool,
    /// The command that opens its chat in a terminal, which `c` runs inside
    /// treetop; None when the agent offers none.
    pub attach: Option<Vec<String>>,
    /// The background job Claude Code keeps its reports under, which joins
    /// the agent to its report.
    pub job: Option<String>,
    /// The agent plugin that reported it, which `send` and `stop` go
    /// through; None for one seen another way.
    pub plugin: Option<String>,
    /// When it last worked, in seconds since the epoch, where its source
    /// can tell.
    pub active_at: Option<u64>,
    /// When it was last given a prompt typed to it, in seconds since the
    /// epoch, where that is known: what answers what it asked.
    pub answered_at: Option<u64>,
    /// How full its context window is, where its source can tell.
    pub context: Option<Context>,
    /// The tokens its session has spent, where its source can tell.
    pub spend: Option<Spend>,
    /// What sets it apart from its plugin's other agents, such as `keel`
    /// for a Claude Code session under keel's config dir.
    pub label: Option<String>,
    /// Where it works, when that is inside its tree rather than the tree
    /// itself: a worktree of its own, whose name may say its issue.
    pub dir: Option<PathBuf>,
    /// The Linear issue it noted it works on, through the
    /// `treetop-linear-issue` skill.
    pub issue: Option<Box<linear::Issue>>,
}

/// An agent and the directory it works in, before it is placed in a tree.
type Sighting = (PathBuf, Agent);

fn is_alive(pid: u32) -> bool {
    if cfg!(windows) {
        return crate::live::stat(pid).is_some();
    }
    Path::new(&format!("/proc/{pid}")).exists()
}

/// An agent plugin's sighting as an agent, where it works.
fn from_plugin(plugin: &str, seen: Seen) -> Sighting {
    let status = if seen.live {
        seen.status.as_deref().and_then(Status::parse)
    } else {
        Some(Status::Cold)
    };
    let agent = Agent {
        name: seen.name,
        pid: seen.pid.filter(|_| seen.live),
        status,
        source: Source::Plugin,
        is_background: seen.background,
        attach: seen.attach.filter(|command| !command.is_empty()),
        job: seen.id,
        plugin: Some(plugin.to_string()),
        active_at: seen.active_at,
        answered_at: seen.answered_at,
        context: seen.context,
        spend: seen.spend,
        label: seen.label,
        dir: None,
        issue: None,
    };
    (seen.dir, agent)
}

/// What every agent plugin sees in `dirs`. A plugin that fails or answers
/// in a shape treetop cannot read adds nothing.
/// The agents plugins report, and when each cold one last worked, by its
/// job.
fn from_plugins(dirs: &[PathBuf]) -> (Vec<Sighting>, HashMap<String, u64>) {
    #[derive(Deserialize)]
    struct Found {
        #[serde(default)]
        agents: Vec<Seen>,
    }
    let mut active = HashMap::new();
    let sightings = plugin::of_kind(Kind::Agent)
        .iter()
        .filter_map(|plugin| {
            let result = plugin.call("find", json!({ "dirs": dirs })).ok()?;
            let found: Found = serde_json::from_value(result).ok()?;
            Some((plugin.name().to_string(), found.agents))
        })
        .flat_map(|(name, agents)| agents.into_iter().map(move |seen| (name.clone(), seen)))
        .map(|(name, seen)| {
            if let (Some(id), Some(at)) = (&seen.id, seen.active_at) {
                active.insert(id.clone(), at);
            }
            from_plugin(&name, seen)
        })
        .collect();
    (sightings, active)
}

/// The agents working in each tree. `processes` is the fast clock's latest
/// read, so the process scan looks only at processes already in a tree, and
/// `sidecars` the record of each tree treetop leased, which is how a cold
/// agent finds its tree.
pub fn find(
    trees: &[Tree],
    processes: &HashMap<PathBuf, Vec<Process>>,
    sidecars: &HashMap<PathBuf, Sidecar>,
) -> HashMap<PathBuf, Vec<Agent>> {
    let dirs: Vec<PathBuf> = trees.iter().map(|t| t.path.clone()).collect();
    let mut sightings = holder::find(trees);
    let (seen, active) = from_plugins(&dirs);
    sightings.extend(seen);
    sightings.extend(procs::find(processes));
    let mut placed = place(trees, sightings, sidecars, &active);
    let titles = crate::state::titles();
    for (tree, agents) in &mut placed {
        for agent in agents {
            if let Some(title) = agent.job.as_ref().and_then(|job| titles.get(job)) {
                agent.name.clone_from(title);
            }
            let dir = agent.dir.as_deref().unwrap_or(tree);
            agent.issue = crate::tree_issues::noted(dir, agent.job.as_deref()).map(Box::new);
        }
    }
    placed
}

/// How much of the plan the agents run on is used, from the first agent
/// plugin that answers `usage`; None when none can say.
pub fn usage() -> Option<Usage> {
    plugin::of_kind(Kind::Agent)
        .iter()
        .filter(|p| {
            p.description()
                .is_ok_and(|d| d.ops.iter().any(|o| o == "usage"))
        })
        .filter_map(|p| p.call("usage", json!({})).ok())
        .filter_map(|result| serde_json::from_value::<Usage>(result).ok())
        .find(|usage| !usage.limits.is_empty())
}

/// Puts each sighting in the tree its directory is in. A pid seen by two
/// sources counts once, where the more specific one saw it: a Claude Code
/// session that started in one tree and moved to another still stands in the
/// first, but works in the second. An agent a plugin reports, running or
/// cold, counts in the tree whose sidecar names its job, else in the tree it
/// last worked in, if that was since the tree's lease began, by `active`,
/// when each last worked: a tree that has been returned and handed out again
/// is not still the old agent's, even while that agent runs on. Its process
/// is then not counted there by another source either.
fn place(
    trees: &[Tree],
    sightings: Vec<Sighting>,
    sidecars: &HashMap<PathBuf, Sidecar>,
    active: &HashMap<String, u64>,
) -> HashMap<PathBuf, Vec<Agent>> {
    let mut seen = HashSet::new();
    let mut by_tree: HashMap<PathBuf, Vec<Agent>> = HashMap::new();
    for (dir, mut agent) in sightings {
        let is_timed = agent
            .job
            .as_ref()
            .is_some_and(|job| active.contains_key(job));
        let tree = if agent.status == Some(Status::Cold) || is_timed {
            let named = trees.iter().find(|t| {
                let (Some(job), Some(record)) = (&agent.job, sidecars.get(&t.path)) else {
                    return false;
                };
                record.job.as_ref() == Some(job) || record.also.contains(job)
            });
            // A tree whose sidecar names another job is that job's, for a
            // stopped agent. One running there counts there all the same, so
            // a session started in a tree without treetop keeps it from
            // looking idle and being returned under it.
            let is_cold = agent.status == Some(Status::Cold);
            let worked_in = pool::holding(trees, &dir).filter(|t| {
                let is_another_jobs =
                    is_cold && sidecars.get(&t.path).is_some_and(|s| s.job.is_some());
                let last = agent.job.as_ref().and_then(|job| active.get(job));
                !is_another_jobs
                    && last
                        .zip(t.lease_began(sidecars.get(&t.path)))
                        .is_some_and(|(at, began)| *at >= began)
            });
            named.or(worked_in)
        } else {
            pool::holding(trees, &dir)
        };
        let Some(tree) = tree else {
            // A process kept from a tree is kept from it whoever saw it.
            if let Some(pid) = agent.pid {
                seen.insert(pid);
            }
            continue;
        };
        if agent.pid.is_none_or(|pid| seen.insert(pid)) {
            // Its own worktree inside the tree, kept for the issue it names.
            agent.dir = (dir != tree.path).then_some(dir);
            by_tree.entry(tree.path.clone()).or_default().push(agent);
        }
    }
    by_tree
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::parse;

    /// A session waiting on its background shell has no status of its own,
    /// so its job's working report is not read as done.
    #[test]
    fn a_session_waiting_on_its_shell_leaves_its_report_to_say() {
        assert_eq!(Status::parse("shell"), None);
    }

    fn agent(name: &str, pid: u32, source: Source) -> Agent {
        Agent {
            name: name.into(),
            pid: Some(pid),
            status: None,
            source,
            is_background: false,
            attach: None,
            job: None,
            plugin: None,
            active_at: None,
            answered_at: None,
            context: None,
            spend: None,
            label: None,
            dir: None,
            issue: None,
        }
    }

    #[test]
    fn a_pid_counts_once_where_the_most_specific_source_saw_it() {
        let trees = parse(
            r#"[
          {"name":"4","status":"leased","branch":"b","lease_holder":"me","path":"/p/4/app","leased_at":null,"processes":[]},
          {"name":"9","status":"leased","branch":"c","lease_holder":"me","path":"/p/9/app","leased_at":null,"processes":[]}
        ]"#,
        )
        .unwrap();
        let sightings = vec![
            (
                PathBuf::from("/p/9/app"),
                agent("fix-login", 7, Source::Plugin),
            ),
            (
                PathBuf::from("/home/me"),
                agent("elsewhere", 8, Source::Plugin),
            ),
            (
                PathBuf::from("/p/4/app/ui"),
                agent("claude", 7, Source::Process),
            ),
            (
                PathBuf::from("/p/4/app"),
                agent("codex", 12, Source::Process),
            ),
        ];
        let by_tree = place(&trees, sightings, &HashMap::new(), &HashMap::new());
        let names = |path: &str| -> Vec<String> {
            by_tree[Path::new(path)]
                .iter()
                .map(|a| a.name.clone())
                .collect()
        };
        assert_eq!(names("/p/9/app"), ["fix-login"]);
        assert_eq!(names("/p/4/app"), ["codex"]);
        assert_eq!(by_tree.len(), 2);
    }

    #[test]
    fn a_cold_agent_counts_only_in_the_tree_whose_sidecar_names_its_job() {
        let trees = parse(
            r#"[
          {"name":"4","status":"leased","branch":"b","lease_holder":"treetop","path":"/p/4/app","leased_at":null,"processes":[]},
          {"name":"9","status":"leased","branch":"c","lease_holder":"treetop","path":"/p/9/app","leased_at":null,"processes":[]}
        ]"#,
        )
        .unwrap();
        let cold = |name: &str, job: &str| {
            from_plugin(
                "claude",
                Seen {
                    id: Some(job.into()),
                    name: name.into(),
                    // Both last worked in tree 4; tree 4 has since been handed
                    // to a new agent, recorded in its sidecar.
                    dir: PathBuf::from("/p/4/app"),
                    live: false,
                    pid: Some(5),
                    status: Some("busy".into()),
                    background: true,
                    attach: None,
                    active_at: None,
                    answered_at: None,
                    context: None,
                    spend: None,
                    label: None,
                },
            )
        };
        let sidecars = HashMap::from([(
            PathBuf::from("/p/9/app"),
            Sidecar {
                job: Some("aaaa1111".into()),
                // A second agent started there with n.
                also: vec!["cccc3333".into()],
                ..Sidecar::leased_now()
            },
        )]);
        let by_tree = place(
            &trees,
            vec![
                cold("moved", "aaaa1111"),
                cold("stale", "bbbb2222"),
                cold("second", "cccc3333"),
            ],
            &sidecars,
            &HashMap::new(),
        );
        let agents = &by_tree[Path::new("/p/9/app")];
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[1].name, "second");
        assert_eq!(agents[0].name, "moved");
        assert_eq!(agents[0].status, Some(Status::Cold));
        assert_eq!(agents[0].pid, None, "a cold agent has no process");
        assert!(!by_tree.contains_key(Path::new("/p/4/app")));
    }

    #[test]
    fn a_running_agent_counts_in_its_tree_though_the_sidecar_names_another_job() {
        let trees = parse(
            r#"[
          {"name":"3","status":"leased","branch":"b","lease_holder":"treetop","path":"/p/3/app","leased_at":null,"processes":[]}
        ]"#,
        )
        .unwrap();
        let seen = |live: bool| {
            from_plugin(
                "claude",
                Seen {
                    id: Some("bbbb2222".into()),
                    name: "started by hand".into(),
                    dir: PathBuf::from("/p/3/app"),
                    live,
                    pid: live.then_some(7),
                    status: Some("busy".into()),
                    background: true,
                    attach: None,
                    active_at: None,
                    answered_at: None,
                    context: None,
                    spend: None,
                    label: None,
                },
            )
        };
        let sidecars = HashMap::from([(
            PathBuf::from("/p/3/app"),
            Sidecar {
                job: Some("aaaa1111".into()),
                ..Sidecar::leased_now()
            },
        )]);
        let active = HashMap::from([("bbbb2222".to_string(), u64::MAX)]);
        let by_tree = place(&trees, vec![seen(true)], &sidecars, &active);
        assert_eq!(by_tree[Path::new("/p/3/app")][0].name, "started by hand");
        let by_tree = place(&trees, vec![seen(false)], &sidecars, &active);
        assert!(by_tree.is_empty(), "a stopped one stays the named job's");
    }

    #[test]
    fn a_cold_agent_stays_in_the_tree_it_worked_in_since_its_lease_began() {
        // Tree 4 was leased by someone other than treetop, so it has no
        // sidecar; the main checkout is never handed out again.
        let trees = parse(
            r#"[
          {"name":"4","status":"leased","branch":"b","lease_holder":"claude:b","path":"/p/4/app","leased_at":"2026-10-17T12:00:00.5-04:00","processes":[]},
          {"name":"5","status":"available","branch":"","lease_holder":null,"path":"/p/5/app","leased_at":null,"processes":[]}
        ]"#,
        )
        .unwrap();
        let cold = |name: &str, job: &str, dir: &str| {
            from_plugin(
                "claude",
                Seen {
                    id: Some(job.into()),
                    name: name.into(),
                    dir: PathBuf::from(dir),
                    live: false,
                    pid: None,
                    status: None,
                    background: true,
                    attach: None,
                    active_at: None,
                    answered_at: None,
                    context: None,
                    spend: None,
                    label: None,
                },
            )
        };
        let at = |time: &str| pool::seconds(time).unwrap();
        let active = HashMap::from([
            ("now0000".to_string(), at("2026-10-17T16:30:00Z")),
            ("then000".to_string(), at("2026-10-17T15:59:00Z")),
            ("idle000".to_string(), at("2026-10-17T16:30:00Z")),
        ]);
        let by_tree = place(
            &trees,
            vec![
                cold("this lease's", "now0000", "/p/4/app/src"),
                cold("an earlier lease's", "then000", "/p/4/app"),
                cold("in a returned tree", "idle000", "/p/5/app"),
            ],
            &HashMap::new(),
            &active,
        );
        let names: Vec<&str> = by_tree[Path::new("/p/4/app")]
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(names, ["this lease's"]);
        assert!(
            !by_tree.contains_key(Path::new("/p/5/app")),
            "a returned tree keeps none"
        );
    }

    #[test]
    fn a_running_agent_from_a_trees_earlier_lease_is_not_the_new_leases() {
        // Tree 4 was returned while a session that had entered it kept
        // running, then leased again for other work.
        let trees = parse(
            r#"[
          {"name":"4","status":"leased","branch":"b","lease_holder":"claude:b","path":"/p/4/app","leased_at":"2026-10-17T12:00:00-04:00","processes":[]}
        ]"#,
        )
        .unwrap();
        let running = |name: &str, job: &str, pid: u32| {
            from_plugin(
                "claude",
                Seen {
                    id: Some(job.into()),
                    name: name.into(),
                    dir: PathBuf::from("/p/4/app"),
                    live: true,
                    pid: Some(pid),
                    status: Some("idle".into()),
                    background: true,
                    attach: None,
                    active_at: None,
                    answered_at: None,
                    context: None,
                    spend: None,
                    label: None,
                },
            )
        };
        let at = |time: &str| pool::seconds(time).unwrap();
        let active = HashMap::from([
            ("old0000".to_string(), at("2026-10-17T15:00:00Z")),
            ("new0000".to_string(), at("2026-10-17T16:05:00Z")),
        ]);
        // The process scan sees the old one too, standing where it began.
        let mut stray = agent("old, by its process", 41, Source::Process);
        stray.status = None;
        let by_tree = place(
            &trees,
            vec![
                running("earlier lease's", "old0000", 41),
                running("this lease's", "new0000", 42),
                (PathBuf::from("/p/4/app"), stray),
            ],
            &HashMap::new(),
            &active,
        );
        let names: Vec<&str> = by_tree[Path::new("/p/4/app")]
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(names, ["this lease's"]);
    }

    #[test]
    fn a_sidecar_written_after_the_lease_does_not_move_its_start() {
        // treetop wrote tree 4's sidecar this morning, parking a tree it
        // did not lease; the lease began weeks before, as treehouse says.
        let trees = parse(
            r#"[
          {"name":"4","status":"leased","branch":"b","lease_holder":"me","path":"/p/4/app","leased_at":"2026-09-24T15:23:37-04:00","processes":[]}
        ]"#,
        )
        .unwrap();
        let at = |time: &str| pool::seconds(time).unwrap();
        let sidecars = HashMap::from([(
            PathBuf::from("/p/4/app"),
            Sidecar {
                leased_at: at("2026-10-19T12:52:06Z"),
                ..Sidecar::leased_now()
            },
        )]);
        let etl = from_plugin(
            "claude",
            Seen {
                id: Some("83f4be50".into()),
                name: "etl".into(),
                dir: PathBuf::from("/p/4/app"),
                live: true,
                pid: Some(43),
                status: Some("idle".into()),
                background: true,
                attach: None,
                active_at: None,
                answered_at: None,
                context: None,
                spend: None,
                label: None,
            },
        );
        let active = HashMap::from([("83f4be50".to_string(), at("2026-10-18T17:14:24Z"))]);
        let by_tree = place(&trees, vec![etl], &sidecars, &active);
        assert_eq!(by_tree[Path::new("/p/4/app")][0].name, "etl");
    }
}
