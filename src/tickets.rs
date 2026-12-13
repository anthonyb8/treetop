//! Issue sources: each `[issues.<name>]` table in `config.toml` as a backend,
//! which is how everything in treetop reads and changes issues. Linear is
//! called directly; any other source goes through its ticket plugin, on the
//! wire format below. A source's backend is built once a process, so its
//! client and team are shared by whatever asks. Keys come from `config::key`.
//!
//! Where keel's repo config names a repository's Linear team and key, that
//! is the repository's own source, ahead of `[repos]`, so treetop lists the
//! team agents file in (see `Config::with_keel`). Without keel, or with no
//! team in its config, the tables below are used alone; with a config keel
//! cannot read, they are too, and the Issues screen says so.
//!
//! ```toml
//! [issues.work]
//! plugin = "linear"                 # the default
//! key_env = "LINEAR_API_KEY_WORK"   # the variable holding a personal API key
//! team = "END"                      # the team whose issues are listed
//! ```

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Value, json};

use issues::Backend;
pub use issues::Filters;
use linear::Issue;

use crate::config;
use crate::keel;
use crate::plugin::{self, Kind, Plugin};

/// A ticket as a ticket plugin reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
struct Ticket {
    /// The id people use, such as `END-123`.
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub cycle: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// The ticket's own text; `get` gives it, `list` may leave it out.
    #[serde(default)]
    pub description: Option<String>,
    /// The branch the ticket system names for it.
    #[serde(default)]
    pub branch: Option<String>,
    /// The tickets it is linked to; `get` may give them, `list` leaves them
    /// out.
    #[serde(default)]
    pub links: Vec<Link>,
}

/// Another ticket a ticket is linked to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
struct Link {
    pub id: String,
    /// `blocks`, `blocked by` or `related`, from the ticket's side.
    pub kind: String,
    /// It is done or cancelled, so it holds nothing up.
    #[serde(default)]
    pub done: bool,
}

/// A source on a ticket plugin other than Linear: it reads and marks through
/// the plugin contract, and its edits say they cannot.
#[derive(Debug, Clone, PartialEq)]
struct Plugged {
    name: String,
    plugin: Plugin,
    config: Value,
}

impl Plugged {
    fn call(&self, op: &str, args: Value) -> Result<Value, String> {
        self.plugin
            .call_with(op, args, self.config.clone())
            .map_err(|err| format!("{}: {err}", self.name))
    }
}

/// The prompt an agent picking up `ticket` starts with: `template` from the
/// config with `{id}`, `{title}`, `{description}`, `{url}` and `{branch}`
/// filled in, else the ticket's id and title, its text and its link.
pub fn prompt(template: Option<&str>, ticket: &Issue) -> String {
    const DEFAULT: &str = "{id}: {title}\n\n{description}\n\n{url}";
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    let filled = template
        .unwrap_or(DEFAULT)
        .replace("{id}", &ticket.id)
        .replace("{title}", &ticket.title)
        .replace("{description}", &text(&ticket.description))
        .replace("{url}", &text(&ticket.url))
        .replace("{branch}", &text(&ticket.branch));
    // A field the ticket lacks leaves no run of blank lines behind.
    let mut out = String::new();
    for part in filled.split("\n\n").filter(|p| !p.trim().is_empty()) {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(part.trim_end());
    }
    out
}

/// A ticket as an issue.
fn issue(ticket: Ticket) -> Issue {
    Issue {
        uuid: ticket.id.clone(),
        id: ticket.id,
        title: ticket.title,
        state: ticket.state,
        labels: ticket.labels,
        assignee: ticket.assignee,
        project: ticket.project,
        cycle: ticket.cycle,
        url: ticket.url,
        description: ticket.description,
        branch: ticket.branch,
        ..linear::Issue::default()
    }
}

impl Backend for Plugged {
    fn name(&self) -> &str {
        &self.name
    }

    fn list(&self, filters: &Filters) -> Result<Vec<Issue>, String> {
        let reply = self.call("list", json!({ "filters": filters }))?;
        let tickets: Vec<Ticket> =
            serde_json::from_value(reply.get("tickets").cloned().unwrap_or(json!([])))
                .map_err(|err| format!("{}: unreadable tickets: {err}", self.name))?;
        Ok(tickets.into_iter().map(issue).collect())
    }

    fn detail(&self, id: &str) -> Result<linear::Detail, String> {
        let ticket: Ticket = serde_json::from_value(self.call("get", json!({ "id": id }))?)
            .map_err(|err| format!("{}: unreadable ticket: {err}", self.name))?;
        let links = ticket
            .links
            .iter()
            .map(|link| linear::Link {
                kind: link.kind.clone(),
                id: link.id.clone(),
                title: String::new(),
                state: String::new(),
                is_done: link.done,
            })
            .collect();
        Ok(linear::Detail {
            issue: issue(ticket),
            comments: Vec::new(),
            links,
        })
    }

    fn start(&self, id: &str) -> Result<(), String> {
        self.call("start", json!({ "id": id })).map(|_| ())
    }

    fn finish(&self, id: &str) -> Result<(), String> {
        self.call("finish", json!({ "id": id })).map(|_| ())
    }

    fn finishes(&self) -> bool {
        self.config.get("finish").and_then(Value::as_bool) == Some(true)
    }
}

/// The config's own views for the Issues screen, in name order; none when
/// the config cannot be read, which the screen's source says instead.
pub fn views() -> Vec<issues::View> {
    config::load()
        .map(|config| {
            config
                .views
                .iter()
                .map(|(name, text)| issues::View::parse(name, text))
                .collect()
        })
        .unwrap_or_default()
}

/// The repository's own issue source, by its place among the backends, or
/// why it has none.
pub type Own = Result<usize, String>;

/// Each source's backend, by everything that makes it what it is, its key
/// too, so a change to the config or a key added to the `env` file takes
/// effect without one source being built twice.
static BUILT: LazyLock<Mutex<HashMap<String, Arc<dyn Backend>>>> = LazyLock::new(Mutex::default);

/// The backend of source `name`: its plugin where it has one, which is how a
/// plugin of your own named `linear` replaces the built-in client.
fn build(
    name: &str,
    source: &config::Source,
    key: Result<String, String>,
) -> Result<Arc<dyn Backend>, String> {
    if let Some(plugin) = plugin::named(Kind::Tickets, &source.plugin) {
        return Ok(Arc::new(Plugged {
            name: name.to_string(),
            plugin,
            config: source.config(),
        }));
    }
    if source.plugin != config::LINEAR {
        return Err(format!(
            "[issues.{name}]: no ticket plugin {}",
            source.plugin
        ));
    }
    let team = source.settings.get("team").and_then(|t| t.as_str());
    let finishes = source.settings.get("finish").and_then(toml::Value::as_bool);
    let linear = issues::Linear::new(name, key, team.map(str::to_string), finishes == Some(true));
    Ok(Arc::new(match &source.from {
        Some(file) => linear.team_from(format!("linear.team from keel config {file}")),
        None => linear,
    }))
}

/// The API key source `name` names in `key_env`, or why it has none.
fn key_of(name: &str, source: &config::Source) -> Result<String, String> {
    let key_env = source.settings.get("key_env").and_then(|k| k.as_str());
    let key_env = key_env.ok_or_else(|| {
        format!("[issues.{name}] needs key_env, the variable holding a Linear API key")
    })?;
    let key = config::key(key_env);
    match &source.from {
        Some(file) => key.map_err(|why| format!("{why} (linear.key from keel config {file})")),
        None => key,
    }
}

fn backend(name: &str, source: &config::Source) -> Result<Arc<dyn Backend>, String> {
    let api_key = key_of(name, source);
    let made_of = format!(
        "{name}\0{}\0{}\0{:?}\0{api_key:?}",
        source.plugin,
        source.config(),
        source.from,
    );
    let mut built = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(backend) = built.get(&made_of) {
        return Ok(Arc::clone(backend));
    }
    let backend = build(name, source, api_key)?;
    built.insert(made_of, Arc::clone(&backend));
    Ok(backend)
}

/// The config, with the Linear team keel's repo config gives the repository
/// checked out at `checkout` as its own source.
fn load(checkout: &Path) -> Result<config::Config, String> {
    let config = config::load()?;
    Ok(match keel::linear(checkout) {
        keel::Linear::Team {
            team,
            key_env,
            file,
        } => config.with_keel(checkout, &team, &key_env, &file),
        keel::Linear::Unset | keel::Linear::Broken(_) => config,
    })
}

/// Why keel's repo config is not used for the repository checked out at
/// `checkout` when keel cannot read it, for the Issues screen to say once
/// as it opens. keel not installed, or naming no team, is not worth a word.
pub fn keel_trouble(checkout: &Path) -> Option<String> {
    match keel::linear(checkout) {
        keel::Linear::Broken(why) => Some(format!("{why}; using treetop's [issues]")),
        keel::Linear::Unset | keel::Linear::Team { .. } => None,
    }
}

/// The issue source of the repository checked out at `checkout`, or what to
/// set to have one. Only that source is built, so a broken table for another
/// one does not stand in the way.
pub fn own(checkout: &Path) -> Result<Arc<dyn Backend>, String> {
    let config = load(checkout)?;
    let (name, source) = config.source_for(checkout)?;
    backend(name, source)
}

/// The repository's own issue source, by name, and the team its issues are
/// in; None without one.
pub fn own_team(checkout: &Path) -> Option<crate::tree_issues::Own> {
    let config = load(checkout).ok()?;
    let (name, source) = config.source_for(checkout).ok()?;
    Some(crate::tree_issues::Own {
        name: name.to_string(),
        team: source
            .settings
            .get("team")
            .and_then(|t| t.as_str())
            .map(str::to_string),
    })
}

/// The issue source called `name`, or the repository's own for None, which is
/// what a tree picked up before sources were recorded works from.
pub fn named(name: Option<&str>, checkout: &Path) -> Result<Arc<dyn Backend>, String> {
    let Some(name) = name else {
        return own(checkout);
    };
    let config = load(checkout)?;
    let source = config
        .issues
        .get(name)
        .ok_or_else(|| format!("no issue source {name} in the config"))?;
    backend(name, source)
}

/// Every issue source in the config as a backend for the Issues screen, and
/// the index of the repository's own, or why it has none.
pub fn backends(checkout: &Path) -> Result<(Vec<Arc<dyn Backend>>, Own), String> {
    let config = load(checkout)?;
    // The backends follow the config's order, so the repository's source
    // is at its place there.
    let own = config
        .source_for(checkout)
        .map(|(name, _)| config.issues.keys().position(|n| n == name).unwrap_or(0));
    let backends = config
        .issues
        .iter()
        .map(|(name, source)| backend(name, source))
        .collect::<Result<_, _>>()?;
    Ok((backends, own))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_fills_the_template_and_drops_what_the_ticket_lacks() {
        let ticket = Issue {
            id: "END-812".into(),
            title: "Fix the login redirect".into(),
            description: Some("Keep return_to through SSO.".into()),
            url: None,
            ..Issue::default()
        };
        assert_eq!(
            prompt(None, &ticket),
            "END-812: Fix the login redirect\n\nKeep return_to through SSO."
        );
        assert_eq!(
            prompt(Some("Work on {id}. Use /pickup {id}."), &ticket),
            "Work on END-812. Use /pickup END-812."
        );
    }

    /// A source on a ticket plugin that knows END-1, which blocks END-2
    /// (blocked by nothing else), END-3 (blocked by END-9, still open) and
    /// END-4 (done already).
    fn linked_source(test: &str) -> Plugged {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("treetop-tickets-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tracker");
        let reply = |links: &str| {
            format!(
                r#"{{\"ok\":true,\"result\":{{\"id\":\"$id\",\"title\":\"t\",\"links\":[{links}]}}}}"#
            )
        };
        let script = format!(
            "#!/bin/sh\nid=$(sed 's/.*\"id\": *\"\\([^\"]*\\)\".*/\\1/')\ncase $id in\n\
             END-1) echo \"{}\" ;;\nEND-2) echo \"{}\" ;;\nEND-3) echo \"{}\" ;;\n\
             *) echo \"{}\" ;;\nesac\n",
            reply(
                r#"{\"id\":\"END-2\",\"kind\":\"blocks\"},{\"id\":\"END-3\",\"kind\":\"blocks\"},{\"id\":\"END-4\",\"kind\":\"blocks\",\"done\":true},{\"id\":\"END-7\",\"kind\":\"related\"}"#
            ),
            reply(r#"{\"id\":\"END-1\",\"kind\":\"blocked by\"}"#),
            reply(
                r#"{\"id\":\"END-1\",\"kind\":\"blocked by\"},{\"id\":\"END-9\",\"kind\":\"blocked by\"}"#
            ),
            r#"{\"ok\":true,\"result\":{\"tickets\":[{\"id\":\"END-1\",\"title\":\"t\",\"state\":\"Todo\"}]}}"#,
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Plugged {
            name: "test".into(),
            plugin: Plugin::External {
                name: "tracker".into(),
                path,
            },
            config: json!({ "finish": true }),
        }
    }

    fn source(table: &str) -> config::Source {
        toml::from_str(table).unwrap()
    }

    /// ANB-26: where a key comes from, in a process of its own for the sake
    /// of the environment, and with a config directory of its own.
    #[test]
    fn a_key_comes_from_the_shell_else_the_env_file_and_its_lack_says_where_it_looked() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = crate::jobs::tests::config_root("key");
        if !crate::jobs::tests::in_process_of_its_own(
            "tickets::tests::a_key_comes_from_the_shell_else_the_env_file_and_its_lack_says_where_it_looked",
            &root,
        ) {
            return;
        }
        let env = root.join("config/treetop/env");
        let linear = source("key_env = \"TREETOP_TEST_KEY\"");
        let without = backend("work", &linear).unwrap();
        assert_eq!(
            without.list(&Filters::default()).unwrap_err(),
            format!(
                "TREETOP_TEST_KEY is not set, in the environment or in {}; \
                 it should hold a Linear API key",
                env.display()
            )
        );
        std::fs::write(&env, "TREETOP_TEST_KEY=from-the-file\n").unwrap();
        std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            key_of("work", &linear).as_deref(),
            Ok("from-the-file"),
            "a service has only the file"
        );
        let with = backend("work", &linear).unwrap();
        assert!(!Arc::ptr_eq(&without, &with), "a key added takes effect");
        assert!(
            Arc::ptr_eq(&with, &backend("work", &linear).unwrap()),
            "whatever asks shares one client"
        );
        // SAFETY: this process runs only this test, on this thread.
        unsafe { std::env::set_var("TREETOP_TEST_KEY", "from-the-shell") };
        assert_eq!(key_of("work", &linear).as_deref(), Ok("from-the-shell"));
        assert!(key_of("work", &source("")).unwrap_err().contains("key_env"));
    }

    /// ANB-160: keel's repo config names the repository's Linear team, ahead
    /// of `[repos]`; without keel, or with no team in its config, treetop's
    /// own tables are used, and a config keel cannot read says so. In a
    /// process of its own, for PATH's sake, with a stand-in `keel` that
    /// answers by the checkout it is asked about.
    #[test]
    fn keel_names_the_repositorys_team_and_treetops_own_stands_in_without_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = crate::jobs::tests::config_root("keel");
        if !crate::jobs::tests::in_process_of_its_own(
            "tickets::tests::keel_names_the_repositorys_team_and_treetops_own_stands_in_without_it",
            &root,
        ) {
            return;
        }
        std::fs::write(
            root.join("config/treetop/config.toml"),
            "[issues.personal]\nkey_env = \"TREETOP_TEST_KEEL_KEY\"\nteam = \"ANB\"\nfinish = true\n\
             [issues.work]\nkey_env = \"TREETOP_TEST_WORK_KEY\"\nteam = \"END\"\n\
             [repos.\"/x/named\"]\nissues = \"work\"\n\
             [repos.\"/x/plain\"]\nissues = \"work\"\n\
             [repos.\"/x/broken\"]\nissues = \"work\"\n\
             [repos.\"/x/without\"]\nissues = \"work\"\n",
        )
        .unwrap();
        let owning = |name: &str, team: &str| crate::tree_issues::Own {
            name: name.into(),
            team: Some(team.into()),
        };
        let checkout = Path::new;

        // No keel on PATH: treetop's own [repos] entry, and nothing to say.
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        // SAFETY: this process runs only this test, on this thread.
        unsafe { std::env::set_var("PATH", &empty) };
        assert_eq!(
            own_team(checkout("/x/without")),
            Some(owning("work", "END"))
        );
        assert_eq!(keel_trouble(checkout("/x/without")), None);

        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let keel = bin.join("keel");
        let printed = |linear: &str| {
            format!(
                r#"{{"value":{{"branches":{{"base":"main"}}{linear}}},"sources":{{"linear.team":"/k/repos/me.toml"}}}}"#
            )
        };
        std::fs::write(
            &keel,
            format!(
                "#!/bin/sh\nfor dir; do :; done\ncase $dir in\n\
                 /x/named) echo '{}' ;;\n\
                 /x/new) echo '{}' ;;\n\
                 /x/plain) echo '{}' ;;\n\
                 /x/broken) echo 'keel: /k/repos/me.toml: linar: unknown key' >&2; exit 1 ;;\n\
                 esac\n",
                printed(r#","linear":{"team":"ANB","key":"TREETOP_TEST_KEEL_KEY"}"#),
                printed(r#","linear":{"team":"NEW","key":"TREETOP_TEST_NEW_KEY"}"#),
                printed(""),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&keel, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: as above.
        unsafe { std::env::set_var("PATH", &bin) };

        // keel's team wins over the [repos] entry, in the table that has it,
        // which keeps its name and its finish.
        let named = checkout("/x/named");
        assert_eq!(own_team(named), Some(owning("personal", "ANB")));
        let (listed, at) = backends(named).unwrap();
        let mine = &listed[at.unwrap()];
        assert_eq!(mine.name(), "personal");
        assert!(mine.finishes());
        assert!(
            Arc::ptr_eq(mine, &named_source(Some("personal"), named)),
            "a tree recorded under the table's name finds the same source"
        );
        // Its errors say where the key is named.
        assert_eq!(
            own(named).unwrap().list(&Filters::default()).unwrap_err(),
            format!(
                "TREETOP_TEST_KEEL_KEY is not set, in the environment or in {}; \
                 it should hold a Linear API key \
                 (linear.key from keel config /k/repos/me.toml)",
                root.join("config/treetop/env").display()
            )
        );

        // A team no table has is a source of its own, listed with the rest,
        // with no [repos] entry needed.
        let new = checkout("/x/new");
        assert_eq!(own_team(new), Some(owning("keel", "NEW")));
        let (listed, at) = backends(new).unwrap();
        let names: Vec<&str> = listed.iter().map(|b| b.name()).collect();
        assert_eq!(names, ["keel", "personal", "work"]);
        let keels = &listed[at.unwrap()];
        assert_eq!(keels.name(), "keel");
        assert!(!keels.finishes());
        assert_eq!(named_source(Some("keel"), new).name(), "keel");

        // A keel config with no team leaves treetop's own, and says nothing.
        assert_eq!(own_team(checkout("/x/plain")), Some(owning("work", "END")));
        assert_eq!(keel_trouble(checkout("/x/plain")), None);

        // One keel cannot read leaves treetop's own too, and says why.
        let broken = checkout("/x/broken");
        assert_eq!(own_team(broken), Some(owning("work", "END")));
        let (listed, at) = backends(broken).unwrap();
        assert_eq!(listed.len(), 2, "no source of keel's");
        assert_eq!(listed[at.unwrap()].name(), "work");
        assert_eq!(
            keel_trouble(broken).as_deref(),
            Some("keel config /k/repos/me.toml: linar: unknown key; using treetop's [issues]")
        );
    }

    fn named_source(name: Option<&str>, checkout: &Path) -> Arc<dyn Backend> {
        named(name, checkout).unwrap()
    }

    #[test]
    fn a_source_on_a_plugin_nobody_has_says_which_table() {
        let nobody = source("plugin = \"nobody\"");
        let why = build("work", &nobody, Err(String::new())).err().unwrap();
        assert_eq!(why, "[issues.work]: no ticket plugin nobody");
    }

    #[test]
    fn a_source_on_a_plugin_lists_and_reads_but_its_edits_say_they_cannot() {
        let source = linked_source("plugged");
        let listed = source.list(&Filters::default()).unwrap();
        assert_eq!(listed[0].id, "END-1");
        assert_eq!(listed[0].state, "Todo");
        assert_eq!(source.detail("END-2").unwrap().links[0].kind, "blocked by");
        let change = linear::Change::default();
        assert_eq!(
            source.update(&Issue::default(), &change),
            Err(issues::READ_ONLY.to_string())
        );
        assert_eq!(
            source.comment(&Issue::default(), "hello"),
            Err(issues::READ_ONLY.to_string())
        );
        assert_eq!(
            source.create(&linear::NewIssue::default()),
            Err(issues::READ_ONLY.to_string())
        );
    }

    #[test]
    fn a_merge_readies_what_it_alone_blocked() {
        let source = linked_source("ready");
        assert_eq!(source.ready_after("END-1").unwrap(), ["END-2"]);
        assert!(source.finishes());
    }
}
