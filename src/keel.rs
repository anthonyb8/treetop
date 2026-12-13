//! keel's runs: what a routed task is doing in each tree, as `keel status
//! --json` prints them. keel writes them to files outside the trees and that
//! command only reads those files, so it is cheap enough to poll. Its output
//! is a JSON array of version 1 runs, whose fields are only ever added (see
//! keel's `docs/status.md`); every field is read by name, extra ones are
//! ignored, and a run that does not read is skipped. keel need not be
//! installed: with no `keel` on PATH there are simply no runs.
//!
//! keel's repo config, as `keel config --json --sources <checkout>` prints
//! it, also names the Linear team a repository's issues are filed in, and
//! the variable holding its key; `linear` reads that, so treetop lists the
//! team agents file in.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::child::{self, End};

/// How long `keel status --json` and `keel config --json` get.
const LIMIT: Duration = Duration::from_secs(5);

/// The stage of a playbook a step sits under, in the order a run goes
/// through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Understanding,
    Building,
    Checking,
    Shipping,
}

impl Stage {
    /// The stage as [2] Trees heads its group, such as `Check`.
    pub fn word(self) -> &'static str {
        match self {
            Stage::Understanding => "Understand",
            Stage::Building => "Build",
            Stage::Checking => "Check",
            Stage::Shipping => "Ship",
        }
    }
}

/// A stage as keel prints it: one keel adds later, or any value that is not
/// a stage's name, is no stage, so the run it is on still reads.
fn stage<'de, D: Deserializer<'de>>(printed: D) -> Result<Option<Stage>, D::Error> {
    Ok(Stage::deserialize(Value::deserialize(printed)?).ok())
}

/// One step of a run's playbook.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Step {
    #[serde(default)]
    pub title: String,
    /// `pending`, `doing`, `done` or `skipped`.
    #[serde(default)]
    pub state: String,
    /// The stage it sits under; None under no stage, or from a keel that
    /// predates stages.
    #[serde(default, deserialize_with = "stage")]
    pub stage: Option<Stage>,
}

/// A routed task in a tree, as keel records it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Run {
    /// The tree's absolute path, its git toplevel, which joins the run to
    /// its tree.
    pub tree: PathBuf,
    /// The playbook the router matched, such as `bug-fix`.
    pub playbook: String,
    #[serde(default)]
    pub goal: String,
    /// The issue ids it works on, such as `ANB-140`, in the order they
    /// joined it; the first is the one in progress.
    #[serde(default)]
    pub issues: Vec<String>,
    /// `active`, `paused`, `done`, `stopped` or `failed`.
    pub state: String,
    #[serde(default)]
    pub steps: Vec<Step>,
    /// The 1-based step being worked on, else the first still open.
    #[serde(default)]
    pub current: Option<usize>,
    /// The stage of the step being worked on, which keel works out as it
    /// prints the run.
    #[serde(default, deserialize_with = "stage")]
    pub stage: Option<Stage>,
    /// How many of its decisions are flagged for attention.
    #[serde(default)]
    pub attention: u64,
    /// Active, but its tree had no live process at keel's last sweep.
    #[serde(default)]
    pub stale: bool,
    /// When it started, as RFC 3339.
    #[serde(default)]
    pub started_at: Option<String>,
}

impl Run {
    /// Whether it is the work of the lease that began at `lease`, in
    /// seconds since the epoch. keel keeps a run until it is stopped, so a
    /// tree returned and handed out again can still list the last lease's;
    /// one whose start or lease is not known is taken as the tree's.
    pub fn is_of_lease(&self, lease: Option<u64>) -> bool {
        let started = self.started_at.as_deref().and_then(crate::pool::seconds);
        started
            .zip(lease)
            .is_none_or(|(started, lease)| started >= lease)
    }

    /// Whether keel keeps its tree: an active or paused run is unfinished
    /// work, even with every change committed and pushed.
    pub fn holds_tree(&self) -> bool {
        matches!(self.state.as_str(), "active" | "paused")
    }

    /// The step being worked on out of the playbook's, such as `3/6`; all
    /// done when no step is open.
    pub fn step(&self) -> String {
        let total = self.steps.len();
        match self.current {
            Some(at) => format!("{at}/{total}"),
            None => format!("{total}/{total}"),
        }
    }

    /// The step being worked on's title, if any.
    pub fn step_title(&self) -> Option<&str> {
        let at = self.current?.checked_sub(1)?;
        self.steps
            .get(at)
            .map(|step| step.title.as_str())
            .filter(|title| !title.is_empty())
    }

    /// What it is doing in a few words, as [3] Issues says: its stage, then
    /// its step's title cut before its first detail, such as
    /// `Check · write its tests`.
    pub fn doing(&self) -> String {
        let title = self.step_title().map(short_title).unwrap_or_default();
        let Some(stage) = self.stage else {
            return title.to_string();
        };
        let mut chars = title.chars();
        match chars.next() {
            None => stage.word().to_string(),
            Some(first) => format!(
                "{} · {}{}",
                stage.word(),
                first.to_lowercase(),
                chars.as_str()
            ),
        }
    }

    /// How the run reads in a few words: its playbook, step and state, then
    /// what needs looking at.
    pub fn summary(&self) -> String {
        let mut words = vec![format!("{} {}", self.playbook, self.step())];
        if self.state != "active" {
            words.push(self.state.clone());
        }
        if self.attention > 0 {
            words.push(format!("{} need attention", self.attention));
        }
        if self.stale {
            words.push("stale".into());
        }
        words.join(" · ")
    }
}

/// A step's title before its first detail, which starts at the first of
/// ` with \``, `: `, `; ` or `, `.
fn short_title(title: &str) -> &str {
    let end = [" with `", ": ", "; ", ", "]
        .iter()
        .filter_map(|cut| title.find(cut))
        .min()
        .unwrap_or(title.len());
    title[..end].trim_end()
}

/// The run that holds the tree at `path`, if any: active or paused, so
/// keel's own sweep and hooks keep the tree.
pub fn holding<'a>(runs: &'a HashMap<PathBuf, Run>, path: &std::path::Path) -> Option<&'a Run> {
    runs.get(path).filter(|run| run.holds_tree())
}

/// Why a tree whose run holds it is not returned by an agent.
pub fn refusal(name: &str, run: &Run) -> String {
    format!(
        "tree {name} has a keel run ({}) and keel keeps it until the run stops; \
         stop it with `keel run stop`, or only the user can return it, from treetop",
        run.summary()
    )
}

/// The runs in `text`, keel's output, by tree. A run that does not read is
/// left out rather than failing the rest.
pub fn parse(text: &str) -> HashMap<PathBuf, Run> {
    let Ok(Value::Array(runs)) = serde_json::from_str::<Value>(text) else {
        return HashMap::new();
    };
    runs.into_iter()
        .filter_map(|run| serde_json::from_value::<Run>(run).ok())
        .map(|run| (run.tree.clone(), run))
        .collect()
}

/// Every run keel lists, by tree; None when keel is not installed, so a
/// setup without it shows nothing about runs. A keel that fails or answers
/// in a shape treetop cannot read lists none.
pub fn status() -> Option<HashMap<PathBuf, Run>> {
    let mut command = Command::new("keel");
    command.args(["status", "--json"]);
    let ran = match child::run(&mut command, None, LIMIT) {
        Ok(ran) => ran,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => return Some(HashMap::new()),
    };
    match ran.end {
        End::Exited(status) if status.success() => {
            Some(parse(&String::from_utf8_lossy(&ran.stdout)))
        }
        _ => Some(HashMap::new()),
    }
}

/// What keel's repo config says of a repository's Linear team.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Linear {
    /// keel is not installed, or its config names no Linear team and key
    /// for the repository.
    Unset,
    /// The team its issues are in, the variable holding the API key, and
    /// the config file that names them.
    Team {
        team: String,
        key_env: String,
        file: String,
    },
    /// keel could not read its config, and why, naming the file where keel
    /// does.
    Broken(String),
}

/// What `keel config --json --sources` printed, as far as treetop reads it.
#[derive(Deserialize)]
struct Printed {
    #[serde(default)]
    value: Values,
    #[serde(default)]
    sources: HashMap<String, String>,
}

#[derive(Default, Deserialize)]
struct Values {
    #[serde(default)]
    linear: Option<LinearValues>,
}

#[derive(Deserialize)]
struct LinearValues {
    #[serde(default)]
    team: Option<String>,
    /// The name of the variable holding the key, not the key.
    #[serde(default)]
    key: Option<String>,
}

/// The Linear team in `text`, keel's output. A team without a key is not
/// enough to read issues with, so it is taken as none.
pub fn parse_config(text: &str) -> Linear {
    let Ok(printed) = serde_json::from_str::<Printed>(text) else {
        return Linear::Broken("keel config answered in a shape treetop cannot read".into());
    };
    let Some(linear) = printed.value.linear else {
        return Linear::Unset;
    };
    let given = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let (Some(team), Some(key_env)) = (given(linear.team), given(linear.key)) else {
        return Linear::Unset;
    };
    let file = printed
        .sources
        .get("linear.team")
        .cloned()
        .unwrap_or_else(|| "keel's repo config".into());
    Linear::Team {
        team,
        key_env,
        file,
    }
}

/// Each checkout's Linear team from keel, read once a process: keel's
/// config changes rarely, and the Issues screen and the phone ask often.
static CONFIGS: LazyLock<Mutex<HashMap<PathBuf, Linear>>> = LazyLock::new(Mutex::default);

/// The Linear team keel's repo config gives the repository checked out at
/// `checkout`.
pub fn linear(checkout: &Path) -> Linear {
    // Held across the read, so two asking at once run keel once.
    let mut configs = CONFIGS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = configs.get(checkout) {
        return found.clone();
    }
    let found = read_linear(checkout);
    configs.insert(checkout.to_path_buf(), found.clone());
    found
}

fn read_linear(checkout: &Path) -> Linear {
    let mut command = Command::new("keel");
    command
        .args(["config", "--json", "--sources"])
        .arg(checkout);
    let ran = match child::run(&mut command, None, LIMIT) {
        Ok(ran) => ran,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Linear::Unset,
        Err(err) => return Linear::Broken(format!("keel config: {err}")),
    };
    match ran.end {
        End::Exited(status) if status.success() => {
            parse_config(&String::from_utf8_lossy(&ran.stdout))
        }
        End::Exited(_) => {
            // keel says `keel: <file>: <what is wrong>`, on a line of its own.
            let said = String::from_utf8_lossy(&ran.stderr);
            let said = said.trim().lines().next().unwrap_or("");
            let said = said.strip_prefix("keel:").unwrap_or(said).trim();
            Linear::Broken(match said {
                "" => "keel config failed".into(),
                said => format!("keel config {said}"),
            })
        }
        End::TimedOut | End::HeldOpen(_) => Linear::Broken(format!(
            "keel config did not answer in {}s",
            LIMIT.as_secs()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two runs as keel's version 1 prints them before issues and stages, one
    /// with fields added since.
    const STATUS: &str = r#"[
      {"version":1,"tree":"/p/3/app","branch":"fix/login","playbook":"bug-fix",
       "goal":"users get two notifications after a retry","state":"active","reason":"",
       "steps":[{"title":"Reproduce it","state":"done","reason":null},
                {"title":"Narrow the cause","state":"doing","reason":null},
                {"title":"Fix it at the root","state":"pending","reason":null}],
       "current":2,"started_at":"2026-11-05T10:00:00Z","updated_at":"2026-11-05T10:20:00Z",
       "stale":false,"attention":2,"done_check":null,"contract_hash":null,"verifier":null,
       "gate":null,"added_later":{"x":1}},
      {"version":1,"tree":"/p/4/app","playbook":"investigation","state":"paused",
       "steps":[{"title":"Read","state":"done"}],"current":null,"stale":true},
      {"version":1,"tree":"/p/5/app"}
    ]"#;

    #[test]
    fn reads_each_run_by_its_tree_and_skips_one_that_does_not_read() {
        let runs = parse(STATUS);
        assert_eq!(runs.len(), 2);
        let fixing = &runs[&PathBuf::from("/p/3/app")];
        assert_eq!(fixing.step(), "2/3");
        assert_eq!(fixing.step_title(), Some("Narrow the cause"));
        assert_eq!(fixing.summary(), "bug-fix 2/3 · 2 need attention");
        assert!(fixing.holds_tree());
        let paused = &runs[&PathBuf::from("/p/4/app")];
        assert_eq!(paused.summary(), "investigation 1/1 · paused · stale");
        assert!(paused.holds_tree());
    }

    #[test]
    fn a_run_reads_its_issues_in_order_and_the_stage_of_each_step() {
        let runs = parse(
            r#"[{"version":1,"tree":"/p/3/app","playbook":"issue","state":"active",
                 "issues":["ANB-155","ANB-156"],
                 "steps":[{"title":"Audit it","state":"done","stage":"understanding"},
                          {"title":"Build it","state":"done","stage":"building"},
                          {"title":"Verify it","state":"doing","stage":"checking"},
                          {"title":"Note it","state":"pending","stage":null}],
                 "current":3,"stage":"checking"}]"#,
        );
        let run = &runs[&PathBuf::from("/p/3/app")];
        assert_eq!(run.issues, ["ANB-155", "ANB-156"]);
        assert_eq!(run.stage, Some(Stage::Checking));
        let stages: Vec<Option<Stage>> = run.steps.iter().map(|step| step.stage).collect();
        assert_eq!(
            stages,
            [
                Some(Stage::Understanding),
                Some(Stage::Building),
                Some(Stage::Checking),
                None
            ]
        );
    }

    #[test]
    fn a_run_says_what_it_is_doing_by_its_stage_and_its_steps_title_in_short() {
        let doing = |stage: &str, title: &str| {
            let runs = parse(&format!(
                r#"[{{"tree":"/p/3/app","playbook":"issue","state":"active","stage":{stage},
                     "steps":[{{"title":{title:?},"state":"doing"}}],
                     "current":1}}]"#
            ));
            runs[&PathBuf::from("/p/3/app")].doing()
        };
        let title = "Write its tests with `/keel-write-tests`, at the lowest layer";
        assert_eq!(doing(r#""checking""#, title), "Check · write its tests");
        // Cut at whichever detail comes first.
        for (title, short) in [
            ("Ship it; then watch, it", "Ship it"),
            ("Audit it: in a fresh agent, then", "Audit it"),
            ("Run the checks, then read them: all", "Run the checks"),
        ] {
            assert_eq!(doing("null", title), short);
        }
        assert_eq!(doing(r#""shipping""#, ""), "Ship");
    }

    #[test]
    fn a_stage_treetop_does_not_know_is_none_and_keeps_its_run() {
        let runs = parse(
            r#"[{"tree":"/p/3/app","playbook":"issue","state":"active","stage":"reviewing",
                 "steps":[{"title":"Look","state":"doing","stage":7}],"current":1}]"#,
        );
        let run = &runs[&PathBuf::from("/p/3/app")];
        assert_eq!(run.stage, None);
        assert_eq!(run.steps[0].stage, None);
    }

    #[test]
    fn a_repo_config_gives_a_team_only_with_its_key() {
        let printed = |linear: &str| {
            format!(
                r#"{{"value":{{"match":["x"],{linear}"later":1}},
                    "sources":{{"linear.team":"/k/repos/me.toml","linear.key":"/k/repos/me.toml"}}}}"#
            )
        };
        assert_eq!(
            parse_config(&printed(r#""linear":{"team":"ANB","key":"LINEAR_KEY"},"#)),
            Linear::Team {
                team: "ANB".into(),
                key_env: "LINEAR_KEY".into(),
                file: "/k/repos/me.toml".into(),
            }
        );
        assert_eq!(parse_config(&printed("")), Linear::Unset);
        assert_eq!(
            parse_config(&printed(r#""linear":{"team":"ANB"},"#)),
            Linear::Unset,
            "a team with no key reads no issues"
        );
        assert!(matches!(parse_config("usage: keel"), Linear::Broken(_)));
    }

    #[test]
    fn an_ended_run_does_not_hold_its_tree() {
        let mut runs = parse(STATUS);
        let mut run = runs.remove(&PathBuf::from("/p/3/app")).unwrap();
        for state in ["done", "stopped", "failed"] {
            run.state = state.into();
            assert!(!run.holds_tree(), "{state}");
        }
    }

    #[test]
    fn output_that_is_not_a_list_of_runs_lists_none() {
        assert!(parse("").is_empty());
        assert!(parse("{\"tree\":\"/p\"}").is_empty());
        assert!(parse("not json").is_empty());
    }
}
