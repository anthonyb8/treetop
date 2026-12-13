//! `treetop keys` lists the keys a person's `[keys]` gives, and treetop
//! refuses to start on a `[keys]` it cannot use, naming the entry at fault.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A config directory of its own holding `keys` as its `[keys]` table.
fn config_home(name: &str, keys: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("treetop-keys-{name}-{}", std::process::id()));
    std::fs::create_dir_all(home.join("treetop")).unwrap();
    std::fs::write(
        home.join("treetop/config.toml"),
        format!("[keys]\n{keys}\n"),
    )
    .unwrap();
    home
}

fn treetop(config_home: &Path, arg: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_treetop"));
    command
        .args(arg)
        .current_dir(std::env::temp_dir())
        .env("XDG_CONFIG_HOME", config_home)
        // Its own home and cache, so no workspace this machine used last
        // is opened: as on CI, it runs in no repository.
        .env("HOME", config_home)
        .env("XDG_CACHE_HOME", config_home.join("cache"))
        .env("XDG_STATE_HOME", config_home.join("state"))
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir());
    command.output().unwrap()
}

/// The keys `treetop keys` shows for `action` on `context`.
fn keys_of(listing: &str, context: &str, action: &str) -> Option<String> {
    listing.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(context) && words.next() == Some(action))
            .then(|| words.next().unwrap_or_default().to_string())
    })
}

#[test]
fn a_rebound_action_shows_on_its_new_key() {
    let out = treetop(&config_home("rebound", "park = \"Z\""), Some("keys"));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(keys_of(&stdout, "trees", "park").as_deref(), Some("Z"));
    // Z was fold_parked's, which the binding takes it from.
    assert_eq!(
        keys_of(&stdout, "trees", "fold_parked").as_deref(),
        Some("none")
    );
    assert_eq!(keys_of(&stdout, "trees", "new_agent").as_deref(), Some("n"));
}

#[test]
fn a_misspelt_action_stops_treetop_before_it_opens() {
    let home = config_home("misspelt", "prak = \"Z\"");
    for arg in [None, Some("keys")] {
        let out = treetop(&home, arg);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{arg:?} started");
        assert!(
            stderr.contains("keys.prak: no such action"),
            "{arg:?}: {stderr}"
        );
        assert!(stderr.contains("config.toml"), "{arg:?}: {stderr}");
    }
}

/// ANB-166: a `[keys]` written for the Plan screen still lists, saying on
/// stderr what it ignores, rather than stopping as a misspelt action does.
#[test]
fn a_retired_action_is_named_on_stderr_and_the_keys_still_list() {
    let out = treetop(&config_home("retired", "plan_new = \"n\""), Some("keys"));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("treetop: keys.plan_new: treetop no longer has this action"),
        "{stderr}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(keys_of(&stdout, "trees", "new_agent").as_deref(), Some("n"));
}

#[test]
fn init_adds_every_action_commented_out_and_once_only() {
    let home = config_home("init", "");
    let config = home.join("treetop/config.toml");
    std::fs::write(&config, "layout = \"table\"\n").unwrap();
    let out = treetop(&home, Some("keys")).stdout;
    let before = String::from_utf8_lossy(&out).into_owned();
    let init = || {
        Command::new(env!("CARGO_BIN_EXE_treetop"))
            .args(["keys", "--init"])
            .env("XDG_CONFIG_HOME", &home)
            .env("HOME", &home)
            .output()
            .unwrap()
    };
    let out = init();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let written = std::fs::read_to_string(&config).unwrap();
    assert!(written.starts_with("layout = \"table\"\n"), "{written}");
    assert!(written.contains("\n# park = \"z\"\n"), "{written}");
    // Commented out, it changes no key.
    let out = treetop(&home, Some("keys")).stdout;
    assert_eq!(String::from_utf8_lossy(&out), before);
    // A second time it would write over nothing: it says so and leaves it.
    let out = init();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already has a [keys] table"));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), written);
}
