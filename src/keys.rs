//! The keys treetop's actions are on: each rebindable action by name, the
//! context it is read in, and its keys, today's unless `[keys]` in the
//! config moves them (see `config`). Movement, the numbers, Ctrl+C, and
//! Enter, Tab and Esc where they open, switch screen or go back are fixed,
//! so every screen keeps a way round and a way out whatever is rebound.
//!
//! A context is where a key is read. One key does one thing in a context,
//! and a global key, read before any context, is on no other action, so it
//! works everywhere. Contexts layer on purpose: [3] Linear's `s` sets the
//! issue's status where the table's `s` moves the keys down.

use std::collections::BTreeMap;
use std::fmt;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{self, Binding};

/// Where a key is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// Before anything else, on every screen and from a chat.
    Global,
    /// The trees: the table, or [2] in the panels.
    Trees,
    /// [3] Linear in the panels, and the window's issue tab.
    Linear,
    /// The window in Normal.
    Window,
    /// The window's diff tab.
    Diff,
    /// The window's PR tab.
    Pr,
    /// The Usage column.
    Usage,
    /// The Issues screen.
    Issues,
}

impl Context {
    /// Every context, in the order `treetop keys` lists them.
    pub const ALL: [Context; 8] = [
        Context::Global,
        Context::Trees,
        Context::Linear,
        Context::Window,
        Context::Diff,
        Context::Pr,
        Context::Usage,
        Context::Issues,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Context::Global => "global",
            Context::Trees => "trees",
            Context::Linear => "linear",
            Context::Window => "window",
            Context::Diff => "diff",
            Context::Pr => "pr",
            Context::Usage => "usage",
            Context::Issues => "issues",
        }
    }

    /// Where a key in it is read, for a message.
    fn place(self) -> String {
        match self {
            Context::Global => "everywhere".into(),
            other => format!("on {}", other.name()),
        }
    }
}

/// Declares `Action` from one table, so an action's name, contexts, keys
/// and description cannot drift apart or be left out of `Action::ALL`.
macro_rules! actions {
    ($($action:ident $name:literal [$($context:ident),+] [$($key:literal),*] $about:literal;)+) => {
        /// What a key does. Each has one name, the same on every screen it
        /// is on, so it is rebound once for all of them.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Action {
            $($action),+
        }

        impl Action {
            /// Every action, in the order `treetop keys` lists them.
            pub const ALL: &[Action] = &[$(Action::$action),+];

            /// Its name in `[keys]`.
            pub fn name(self) -> &'static str {
                match self {
                    $(Action::$action => $name),+
                }
            }

            /// Where its keys are read.
            pub fn contexts(self) -> &'static [Context] {
                match self {
                    $(Action::$action => &[$(Context::$context),+]),+
                }
            }

            /// Its keys as treetop ships, the ones the handlers match today.
            fn defaults(self) -> &'static [&'static str] {
                match self {
                    $(Action::$action => &[$($key),*]),+
                }
            }

            /// What it does, in a few words.
            pub fn about(self) -> &'static str {
                match self {
                    $(Action::$action => $about),+
                }
            }
        }
    };
}

impl Action {
    /// Whether a key of this action and one of `other` would be read in
    /// one place: a context they share, or anywhere for a global one, which
    /// every screen reads first.
    fn is_read_with(self, other: Action) -> bool {
        let (a, b) = (self.contexts(), other.contexts());
        a.iter().any(|c| *c == Context::Global || b.contains(c)) || b.contains(&Context::Global)
    }
}

actions! {
    ToWindow "to_window" [Global] ["ctrl+q", "f13", "f14", "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24"] "Give the window the keys, go to Normal, or back to the table";
    Palette "palette" [Global] ["ctrl+p"] "Open the menu";
    Zoom "zoom" [Global] ["ctrl+f"] "Zoom the table or the windows";
    Double "double" [Global] ["ctrl+\\", "ctrl+4"] "Two windows, or one; from a chat, the next agent's";
    KeysLeft "keys_left" [Global] ["alt+h"] "Move the keys to the left window";
    KeysDown "keys_down" [Global] ["alt+j"] "Move the keys down to the window";
    KeysUp "keys_up" [Global] ["alt+k"] "Move the keys up to the table";
    KeysRight "keys_right" [Global] ["alt+l"] "Move the keys to the right window";

    NewAgent "new_agent" [Trees] ["n"] "New agent in the tree";
    NewTree "new_tree" [Trees] ["N"] "New agent in a fresh tree";
    Insert "insert" [Trees, Window] ["i"] "Type to the agent: its chat in Insert";
    Message "message" [Trees] ["m"] "Write to the agents of the marked trees, or this one's";
    Ask "ask" [Trees, Issues] [":"] "Ask the assistant";
    Assistant "assistant" [Trees] ["A"] "Open the assistant's chat";
    Resume "resume" [Trees] ["R"] "Resume the tree's agent";
    HandOff "hand_off" [Trees] ["H"] "Hand the tree's work to a new agent";
    GoToTree "go_to_tree" [Trees] ["t"] "Go to the tree itself";
    Diff "diff" [Trees] ["D"] "Show the diff of the tree";
    Pr "pr" [Trees] ["v"] "Show the PR of the tree";
    OpenPr "open_pr" [Trees, Pr] ["O"] "Open the tree's PR on GitHub";
    SendFailure "send_failure" [Trees] ["F"] "Send the tree's failure to its agent";
    Ship "ship" [Trees] ["S"] "Start a ship run of the tree";
    Merge "merge" [Trees] ["M"] "Ask the tree's agent to merge its approved PR";
    Return "return" [Trees] ["r"] "Return the tree to the pool";
    Rename "rename" [Trees] [] "Rename the branch of the tree";
    Base "base" [Trees] ["b"] "The next base branch's board of trees";
    Mark "mark" [Trees] ["space"] "Mark the tree";
    Park "park" [Trees] ["x"] "Park the tree, or unpark it";
    Issue "issue" [Trees, Window] ["I"] "Open the tree's issue";
    OpenPort "open_port" [Trees] ["o"] "Open the tree's port in the browser";
    SharePort "share_port" [Trees] ["p"] "Share the tree's port with the phone";
    PublishPort "publish_port" [Trees] ["P"] "Put the tree's port on the internet";
    ShareCode "share_code" [Trees] ["Q"] "Show the shared port's QR code";
    Filter "filter" [Trees, Issues] ["/"] "Filter the trees, or search the issues";
    FocusLeft "focus_left" [Trees, Window, Diff, Pr, Usage] ["a"] "Move the keys left, as keys_left does";
    FocusDown "focus_down" [Trees, Usage] ["s"] "Move the keys down, as keys_down does";
    FocusUp "focus_up" [Trees] ["d"] "Move the keys up, as keys_up does";
    FocusRight "focus_right" [Trees, Window, Diff] ["f"] "Move the keys right, as keys_right does";
    NextTab "next_tab" [Trees, Window, Diff, Pr, Issues] ["]"] "The window's next tab; on Issues, the next source";
    PrevTab "prev_tab" [Trees, Window, Diff, Pr, Issues] ["["] "The window's last tab; on Issues, the last source";
    Workspaces "workspaces" [Trees, Window, Diff, Pr, Usage] ["w"] "Switch workspace";
    Scratches "scratches" [Trees] ["C"] "Scratch chats";
    Update "update" [Trees] ["U"] "Restart on the newer treetop";
    Help "help" [Trees, Window, Usage, Issues] ["?"] "Every key";
    Quit "quit" [Trees, Issues] ["q"] "Quit";

    IssueStatus "issue_status" [Linear, Issues] ["s"] "Set the issue's status";
    IssueComment "issue_comment" [Linear, Issues] ["c"] "Comment on the issue";
    OpenIssue "open_issue" [Linear] ["O"] "Open the issue in the browser";

    Leave "leave" [Window, Diff, Pr, Usage] ["q"] "Give the keys back";

    NextFile "next_file" [Diff] ["n"] "The diff's next file";
    PrevFile "prev_file" [Diff] ["p"] "The diff's last file";
    Reload "reload" [Diff, Pr] ["ctrl+r"] "Read the diff or the PR again";

    PrSend "pr_send" [Pr] ["f"] "Send the check, comment or finding to the tree's agent";
    PrSendAll "pr_send_all" [Pr] ["F"] "Send every open CodeRabbit comment to the tree's agent";
    Nitpicks "nitpicks" [Pr] ["z"] "Show CodeRabbit's nitpicks, or hide them";

    IssueLabels "issue_labels" [Issues] ["l"] "Set the issue's labels";
    IssueAssignee "issue_assignee" [Issues] ["a"] "Set who the issue is assigned to";
    IssueProject "issue_project" [Issues] ["P"] "Set the issue's project";
    IssueEdit "issue_edit" [Issues] ["e"] "Edit the issue";
    IssueNew "issue_new" [Issues] ["n"] "New issue";
    IssueBrowser "issue_browser" [Issues] ["o"] "Open the issue in the browser";
    IssueMark "issue_mark" [Issues] ["x"] "Mark the issue";
    IssueMarkAll "issue_mark_all" [Issues] ["X"] "Mark every issue, or none";
    IssueFold "issue_fold" [Issues] ["z"] "Fold the group, or open it";
    IssueFoldAll "issue_fold_all" [Issues] ["Z"] "Fold every group, or open them";
    IssueFilters "issue_filters" [Issues] ["f"] "The filters";
    IssueMine "issue_mine" [Issues] ["m"] "Mine, or everyone's";
    IssueReload "issue_reload" [Issues] ["r"] "Read the issues again";
    IssueSource "issue_source" [Issues] ["w"] "The next issue source";
    PickUp "pick_up" [Issues] ["p"] "Pick the issue up: an agent on it in a fresh tree";
}

/// Keys no action can take, with what they do and where. Every screen
/// moves and gets out with them, so a binding can never strand you.
const FIXED: [(&[&str], &[Context], &str); 12] = [
    (&["ctrl+c"], &Context::ALL, "quit"),
    (
        &["enter", "tab", "shift+tab", "esc"],
        &Context::ALL,
        "open, screen or back",
    ),
    (
        &["1", "2", "3", "4", "5", "6", "7", "8", "9"],
        &Context::ALL,
        "panel or answer",
    ),
    (
        &[
            "j", "k", "g", "G", "up", "down", "home", "end", "pageup", "pagedown",
        ],
        &Context::ALL,
        "movement",
    ),
    // Enter's other key, where it opens.
    (
        &["l"],
        &[
            Context::Trees,
            Context::Linear,
            Context::Window,
            Context::Diff,
            Context::Pr,
        ],
        "movement",
    ),
    // The issue tab's, the diff's sideways scroll, the PR's own tabs, and
    // back out of an issue.
    (
        &["h"],
        &[Context::Window, Context::Diff, Context::Pr, Context::Issues],
        "movement",
    ),
    (
        &["left", "right"],
        &[Context::Window, Context::Diff, Context::Pr, Context::Issues],
        "movement",
    ),
    (
        &["d", "u"],
        &[Context::Window, Context::Diff, Context::Pr],
        "half-page",
    ),
    (&["space", "b"], &[Context::Diff], "page"),
    (&["space"], &[Context::Issues], "page"),
    // [1] scrolled from [2].
    (&["J", "K"], &[Context::Issues], "movement"),
    (&["backspace"], &[Context::Issues], "back"),
];

/// A key as `[keys]` writes it: `z`, `Z` for Shift+z, a name such as
/// `space` or `f5`, with `ctrl+`, `alt+` or `shift+` before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    code: KeyCode,
    /// Ctrl and Alt, and Shift on a named key only: a character carries its
    /// Shift in its case.
    modifiers: KeyModifiers,
}

/// The named keys, as `[keys]` writes them.
const NAMED: [(&str, KeyCode); 13] = [
    ("space", KeyCode::Char(' ')),
    ("enter", KeyCode::Enter),
    ("tab", KeyCode::Tab),
    ("esc", KeyCode::Esc),
    ("left", KeyCode::Left),
    ("right", KeyCode::Right),
    ("up", KeyCode::Up),
    ("down", KeyCode::Down),
    ("home", KeyCode::Home),
    ("end", KeyCode::End),
    ("pageup", KeyCode::PageUp),
    ("pagedown", KeyCode::PageDown),
    ("backspace", KeyCode::Backspace),
];

impl Key {
    /// `text` as a key, or why it is none.
    pub fn parse(text: &str) -> Result<Key, String> {
        let bad = |why: &str| format!("\"{text}\" is not a key: {why}");
        // `+` itself is a key, alone or last.
        let (words, name) = if text == "+" {
            ("", "+")
        } else if let Some(words) = text.strip_suffix("++") {
            (words, "+")
        } else {
            text.rsplit_once('+').unwrap_or(("", text))
        };
        let mut modifiers = KeyModifiers::NONE;
        if !words.is_empty() {
            for word in words.split('+') {
                modifiers |= match word.to_ascii_lowercase().as_str() {
                    "ctrl" => KeyModifiers::CONTROL,
                    "alt" => KeyModifiers::ALT,
                    "shift" => KeyModifiers::SHIFT,
                    _ => return Err(bad(&format!("{word} is not ctrl, alt or shift"))),
                };
            }
        }
        let lower = name.to_ascii_lowercase();
        let mut chars = name.chars();
        let code = match (chars.next(), chars.next()) {
            (Some(c), None) => KeyCode::Char(c),
            _ => match NAMED.iter().find(|(n, _)| *n == lower) {
                Some((_, code)) => *code,
                None => match lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                    Some(n @ 1..=24) => KeyCode::F(n),
                    _ => return Err(bad(&format!("no key is called {name}"))),
                },
            },
        };
        let shift = modifiers.contains(KeyModifiers::SHIFT);
        let modifiers = modifiers - KeyModifiers::SHIFT;
        let code = match code {
            // Shift+Tab is its own key to a terminal.
            KeyCode::Tab if shift => {
                return Ok(Key {
                    code: KeyCode::BackTab,
                    modifiers,
                });
            }
            // A terminal sends Ctrl and a letter alike whatever its case.
            KeyCode::Char(c) if modifiers.contains(KeyModifiers::CONTROL) => {
                KeyCode::Char(c.to_ascii_lowercase())
            }
            KeyCode::Char(c) if shift && c.is_ascii_lowercase() => {
                KeyCode::Char(c.to_ascii_uppercase())
            }
            KeyCode::Char(c) if shift && !c.is_ascii_uppercase() => {
                return Err(bad("shift goes with a letter or a named key"));
            }
            KeyCode::Char(_) => code,
            _ if shift => {
                return Ok(Key {
                    code,
                    modifiers: modifiers | KeyModifiers::SHIFT,
                });
            }
            _ => code,
        };
        Ok(Key { code, modifiers })
    }
}

impl Key {
    /// `event` is this key, as the handlers have matched keys: Shift is in
    /// a character's case, and Ctrl and a letter are the same key in
    /// either case.
    pub fn matches(&self, event: &KeyEvent) -> bool {
        let held =
            event.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        match (self.code, event.code) {
            (KeyCode::Char(want), KeyCode::Char(got)) => {
                let got = if held.contains(KeyModifiers::SHIFT) {
                    got.to_ascii_uppercase()
                } else {
                    got
                };
                let is_same = if self.modifiers.contains(KeyModifiers::CONTROL) {
                    want.eq_ignore_ascii_case(&got)
                } else {
                    want == got
                };
                is_same && held - KeyModifiers::SHIFT == self.modifiers
            }
            // Some terminals send Shift with Shift+Tab, some do not.
            (KeyCode::BackTab, KeyCode::BackTab) => held - KeyModifiers::SHIFT == self.modifiers,
            (want, got) => want == got && held == self.modifiers,
        }
    }

    /// The key as the bars and the `?` overlay write keys: `^Q`, `M-h`,
    /// `Space`.
    pub fn label(&self) -> String {
        self.written(["^", "M-", "S-"])
    }

    /// The key spelled out, as a bar over a chat writes it, where `^Q`
    /// could be read as typing: `Ctrl+Q`, `Alt+h`, `F18`.
    pub fn spelled(&self) -> String {
        self.written(["Ctrl+", "Alt+", "Shift+"])
    }

    /// The key's name after `held`, the words for Ctrl, Alt and Shift.
    fn written(&self, held: [&str; 3]) -> String {
        let mut label = String::new();
        let modifiers = [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SHIFT,
        ];
        for (modifier, word) in modifiers.into_iter().zip(held) {
            if self.modifiers.contains(modifier) {
                label.push_str(word);
            }
        }
        let name = match self.code {
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c) if self.modifiers.contains(KeyModifiers::CONTROL) => {
                c.to_ascii_uppercase().to_string()
            }
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::BackTab => "S-Tab".into(),
            KeyCode::Esc => "Esc".into(),
            KeyCode::Left => "←".into(),
            KeyCode::Right => "→".into(),
            KeyCode::Up => "↑".into(),
            KeyCode::Down => "↓".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            KeyCode::PageUp => "PgUp".into(),
            KeyCode::PageDown => "PgDn".into(),
            KeyCode::Backspace => "Bksp".into(),
            KeyCode::F(n) => format!("F{n}"),
            other => format!("{other:?}"),
        };
        label + &name
    }
}

/// The key as `[keys]` writes it, which reads back as the same key.
impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (modifier, word) in [
            (KeyModifiers::CONTROL, "ctrl+"),
            (KeyModifiers::ALT, "alt+"),
            (KeyModifiers::SHIFT, "shift+"),
        ] {
            if self.modifiers.contains(modifier) {
                f.write_str(word)?;
            }
        }
        match self.code {
            KeyCode::BackTab => f.write_str("shift+tab"),
            KeyCode::F(n) => write!(f, "f{n}"),
            code => match NAMED.iter().find(|(_, c)| *c == code) {
                Some((name, _)) => f.write_str(name),
                None => match code {
                    KeyCode::Char(c) => write!(f, "{c}"),
                    other => write!(f, "{other:?}"),
                },
            },
        }
    }
}

/// The names of actions treetop no longer has. A `[keys]` entry naming one
/// is ignored with a warning rather than stopping treetop, so a config
/// written for an older treetop still opens.
const RETIRED: [&str; 6] = [
    "plan_new",
    "plan_draft",
    "plan_create",
    "backburner",
    "fold_backburner",
    "fold_parked",
];

/// Every action's keys: treetop's own, with each action `[keys]` names on
/// the keys it gives instead.
#[derive(Debug, Clone)]
pub struct Keymap {
    /// In `Action::ALL`'s order.
    keys: Vec<(Action, Vec<Key>)>,
    /// What `[keys]` named that was ignored, and why, to say at startup.
    warnings: Vec<String>,
}

impl Keymap {
    /// The keymap of the config's `[keys]`, or what is wrong with it, with
    /// the config file it is in. Without a config, treetop's own.
    pub fn load() -> Result<Keymap, String> {
        let config = config::load()?;
        Keymap::new(&config.keys).map_err(|err| match config::path() {
            Some(path) => format!("{}: {err}", path.display()),
            None => err,
        })
    }

    /// The keymap with `bindings` over treetop's own keys: an action named
    /// there is on only the keys it gives. Refused, naming the entry at
    /// fault, for an action or a key there is no such thing as, a key on two
    /// actions where both are read, a fixed key, and `to_window` on none,
    /// which would leave a chat with no way back to Normal. An entry naming
    /// a retired action is ignored, with a warning.
    pub fn new(bindings: &BTreeMap<String, Binding>) -> Result<Keymap, String> {
        let mut keys = Vec::new();
        for action in Action::ALL {
            let parsed = action.defaults().iter().map(|text| Key::parse(text));
            keys.push((*action, parsed.collect::<Result<Vec<Key>, String>>()?));
        }
        let mut warnings = Vec::new();
        for (name, binding) in bindings {
            let entry = |why: String| format!("keys.{name}: {why}");
            if RETIRED.contains(&name.as_str()) {
                warnings.push(entry(
                    "treetop no longer has this action, so it is ignored; delete it".into(),
                ));
                continue;
            }
            let Some(at) = keys.iter().position(|(action, _)| action.name() == name) else {
                return Err(entry("no such action; treetop keys lists every one".into()));
            };
            let parsed = binding.keys().iter().map(|text| Key::parse(text));
            keys[at].1 = parsed
                .collect::<Result<Vec<Key>, String>>()
                .map_err(entry)?;
        }
        // A key `[keys]` gives one action is taken from treetop's own action
        // on it where both are read, so `park = "Q"` needs no second entry
        // moving `share_code` off Q; that action is left on its other keys,
        // or none. Two entries of `[keys]` on one key are still refused.
        let given: Vec<(Action, Key)> = keys
            .iter()
            .filter(|(action, _)| bindings.contains_key(action.name()))
            .flat_map(|(action, keys)| keys.iter().map(|key| (*action, *key)))
            .collect();
        for (action, own) in keys.iter_mut() {
            if bindings.contains_key(action.name()) {
                continue;
            }
            own.retain(|key| {
                !given
                    .iter()
                    .any(|(by, k)| k == key && by.is_read_with(*action))
            });
        }
        let keymap = Keymap { keys, warnings };
        // The entries `[keys]` names are checked last, so a clash names
        // them rather than the treetop key they landed on.
        let mut order: Vec<Action> = Action::ALL.to_vec();
        order.sort_by_key(|action| bindings.contains_key(action.name()));
        keymap.check(&order)?;
        Ok(keymap)
    }

    /// What `[keys]` named that was ignored, and why, a line each.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The keys of `action`.
    pub fn keys(&self, action: Action) -> &[Key] {
        self.keys
            .iter()
            .find(|(a, _)| *a == action)
            .map_or(&[], |(_, keys)| keys.as_slice())
    }

    /// Every action's checks, `order` giving which of a clashing pair is
    /// named.
    fn check(&self, order: &[Action]) -> Result<(), String> {
        let fixed: Vec<(Key, &[Context], &str)> = FIXED
            .iter()
            .flat_map(|(keys, contexts, what)| {
                keys.iter()
                    .filter_map(|text| Key::parse(text).ok())
                    .map(|key| (key, *contexts, *what))
            })
            .collect();
        let mut taken: Vec<(Context, Key, Action)> = Vec::new();
        for &action in order {
            let entry = |why: String| format!("keys.{}: {why}", action.name());
            let keys = self.keys(action);
            if action == Action::ToWindow && keys.is_empty() {
                return Err(entry(
                    "it needs a key, as the way from a chat back to Normal".into(),
                ));
            }
            for key in keys {
                // A global key is read in a chat in Insert too, so one a
                // person types, a letter or Shift and a letter, would never
                // reach the agent again.
                let is_typed = matches!(key.code, KeyCode::Char(_))
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
                if action.contexts() == [Context::Global] && is_typed {
                    return Err(entry(format!(
                        "{key} is typed into a chat; a key on every screen needs ctrl or alt, or an f key"
                    )));
                }
                for &context in action.contexts() {
                    // A global key is read on every screen, so it is
                    // fixed wherever any key is.
                    let held = fixed.iter().find(|(k, contexts, _)| {
                        k == key && (context == Context::Global || contexts.contains(&context))
                    });
                    if let Some((_, contexts, what)) = held {
                        let place = match context {
                            Context::Global => contexts[0].place(),
                            _ => context.place(),
                        };
                        return Err(entry(format!("{key} is a fixed {what} key {place}")));
                    }
                    let clash = taken.iter().find(|(c, k, a)| {
                        k == key
                            && *a != action
                            && (*c == context
                                || *c == Context::Global
                                || context == Context::Global)
                    });
                    if let Some((c, _, a)) = clash {
                        return Err(entry(format!(
                            "{key} is already {} {}",
                            a.name(),
                            c.place()
                        )));
                    }
                    taken.push((context, *key, action));
                }
            }
        }
        Ok(())
    }

    /// Every action, a line each of where it is read, its name, its keys
    /// and what it does, in columns: `treetop keys`.
    pub fn table(&self) -> String {
        let mut rows: Vec<[String; 4]> = Vec::new();
        for context in Context::ALL {
            for (action, keys) in &self.keys {
                if action.contexts().contains(&context) {
                    let shown: Vec<String> = keys.iter().map(Key::to_string).collect();
                    let shown = if shown.is_empty() {
                        "none".to_string()
                    } else {
                        shown.join(" ")
                    };
                    rows.push([
                        context.name().into(),
                        action.name().into(),
                        shown,
                        action.about().into(),
                    ]);
                }
            }
        }
        let width = |column: usize| rows.iter().map(|row| row[column].chars().count()).max();
        let widths = [width(0), width(1), width(2)].map(Option::unwrap_or_default);
        rows.iter()
            .map(|[context, action, keys, about]| {
                format!(
                    "{context:<w0$}  {action:<w1$}  {keys:<w2$}  {about}",
                    w0 = widths[0],
                    w1 = widths[1],
                    w2 = widths[2]
                )
            })
            .collect::<Vec<String>>()
            .join("\n")
    }
}

impl Keymap {
    /// The action `event` is in `context`, with the global keys read first
    /// as treetop reads them; None for a key on none.
    pub fn action(&self, context: Context, event: &KeyEvent) -> Option<Action> {
        [Context::Global, context].into_iter().find_map(|context| {
            self.keys.iter().find_map(|(action, keys)| {
                (action.contexts().contains(&context) && keys.iter().any(|k| k.matches(event)))
                    .then_some(*action)
            })
        })
    }

    /// The first key of `action` as a bar writes it, empty when it has none.
    pub fn label(&self, action: Action) -> String {
        self.keys(action)
            .first()
            .map(Key::label)
            .unwrap_or_default()
    }

    /// The first key of `action` spelled out, as `Key::spelled` has it,
    /// empty when it has none.
    pub fn spelled(&self, action: Action) -> String {
        self.keys(action)
            .first()
            .map(Key::spelled)
            .unwrap_or_default()
    }

    /// `event` is a key some action is on, wherever it is read.
    pub fn binds(&self, event: &KeyEvent) -> bool {
        self.keys
            .iter()
            .any(|(_, keys)| keys.iter().any(|k| k.matches(event)))
    }

    /// `does` after the key of `action`, as a message says how to do it,
    /// as "A opens its chat"; None when it is on no key, so the message
    /// says nothing of it.
    pub fn says(&self, action: Action, does: &str) -> Option<String> {
        self.keys(action)
            .first()
            .map(|key| format!("{} {does}", key.label()))
    }

    /// `hint` as a bar writes it, empty for an action on no key.
    pub fn hint(&self, hint: Hint) -> String {
        match hint {
            Hint::Fixed(key) => key.to_string(),
            Hint::Bound(action) => self.label(action),
        }
    }
}

impl Keymap {
    /// The Issues screen's keys, where this keymap has its actions.
    pub fn issues(&self) -> issues::Keys {
        let keymap = self.clone();
        issues::Keys::new(
            move |key| {
                let action = keymap.action(Context::Issues, key)?;
                issues::Command::ALL
                    .into_iter()
                    .find(|command| of_issues(*command) == action)
            },
            |command| self.label(of_issues(command)),
        )
    }
}

/// The action an Issues screen's command is.
fn of_issues(command: issues::Command) -> Action {
    use issues::Command;
    match command {
        Command::Ask => Action::Ask,
        Command::Filter => Action::Filter,
        Command::NextTab => Action::NextTab,
        Command::PrevTab => Action::PrevTab,
        Command::Help => Action::Help,
        Command::Quit => Action::Quit,
        Command::Status => Action::IssueStatus,
        Command::Comment => Action::IssueComment,
        Command::Labels => Action::IssueLabels,
        Command::Assignee => Action::IssueAssignee,
        Command::Project => Action::IssueProject,
        Command::Edit => Action::IssueEdit,
        Command::New => Action::IssueNew,
        Command::Browser => Action::IssueBrowser,
        Command::Mark => Action::IssueMark,
        Command::MarkAll => Action::IssueMarkAll,
        Command::Fold => Action::IssueFold,
        Command::FoldAll => Action::IssueFoldAll,
        Command::Filters => Action::IssueFilters,
        Command::Mine => Action::IssueMine,
        Command::Reload => Action::IssueReload,
        Command::Source => Action::IssueSource,
        Command::PickUp => Action::PickUp,
    }
}

/// Treetop's own keys, which its tests and a screen opened without a
/// config read.
impl Default for Keymap {
    fn default() -> Keymap {
        Keymap::new(&BTreeMap::new()).expect("treetop's own keys pass its checks")
    }
}

/// A key as the bars, the `?` overlay and the palette name it: a fixed one,
/// as written, or an action's, wherever the keymap has put it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    Fixed(&'static str),
    Bound(Action),
}

/// Every action as a line of `[keys]` on treetop's own keys, commented
/// out, with where it is read and what it does: what `treetop keys --init`
/// adds to the config, so a key is changed by uncommenting its line. Until
/// one is, the table is empty and every key is treetop's.
pub fn starter() -> String {
    let keymap = Keymap::default();
    let mut text = String::from(
        "\n# Keys of your own, by action: uncomment an action's line and change its key.\n\
         # An action left out keeps treetop's key; `treetop keys` lists them as they are.\n\
         [keys]\n",
    );
    for action in Action::ALL {
        // Quoted as JSON quotes, which is TOML's own basic string for
        // these: `ctrl+\` comes out `"ctrl+\\"`.
        let keys: Vec<String> = keymap
            .keys(*action)
            .iter()
            .map(|key| serde_json::Value::String(key.to_string()).to_string())
            .collect();
        let keys = match keys.as_slice() {
            [key] => key.clone(),
            _ => format!("[{}]", keys.join(", ")),
        };
        let contexts: Vec<&str> = action.contexts().iter().map(|c| c.name()).collect();
        text.push_str(&format!(
            "\n# {} ({})\n# {} = {keys}\n",
            action.about(),
            contexts.join(", "),
            action.name()
        ));
    }
    text
}

/// Adds `starter` to the end of the config, making the file where there is
/// none, and says where. A config that already has `[keys]` is left alone,
/// so nothing of the person's own is written over.
pub fn init() -> Result<std::path::PathBuf, String> {
    let path = config::path().ok_or("no config directory: set HOME or XDG_CONFIG_HOME")?;
    let shown = path.display();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("{shown}: {err}")),
    };
    let table: toml::Table = text.parse().map_err(|err| format!("{shown}: {err}"))?;
    if table.contains_key("keys") {
        return Err(format!(
            "{shown} already has a [keys] table; treetop keys lists what it gives"
        ));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    let mut written = text;
    if !written.is_empty() && !written.ends_with('\n') {
        written.push('\n');
    }
    written.push_str(&starter());
    std::fs::write(&path, written).map_err(|err| format!("{shown}: {err}"))?;
    Ok(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn key(text: &str) -> Key {
        Key::parse(text).unwrap()
    }

    fn event(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    /// The keymap of `toml`, a `[keys]` table's lines.
    fn keymap(toml: &str) -> Result<Keymap, String> {
        let config: config::Config = toml::from_str(&format!("[keys]\n{toml}")).unwrap();
        Keymap::new(&config.keys)
    }

    #[test]
    fn keys_read_as_written_and_write_back_the_same() {
        assert_eq!(
            key("z"),
            Key {
                code: KeyCode::Char('z'),
                modifiers: KeyModifiers::NONE
            }
        );
        assert_eq!(key("Z"), key("shift+z"), "Shift is in the case");
        assert_eq!(key("Shift+Z"), key("Z"));
        assert_eq!(
            key("ctrl+P"),
            key("ctrl+p"),
            "Ctrl is the same in either case"
        );
        assert_eq!(
            key("shift+tab"),
            Key {
                code: KeyCode::BackTab,
                modifiers: KeyModifiers::NONE
            }
        );
        assert_eq!(key("space"), key(" "));
        assert_eq!(
            key("+"),
            Key {
                code: KeyCode::Char('+'),
                modifiers: KeyModifiers::NONE
            }
        );
        assert_eq!(
            key("ctrl++"),
            Key {
                code: KeyCode::Char('+'),
                modifiers: KeyModifiers::CONTROL
            }
        );
        for text in [
            "z",
            "Z",
            "space",
            "enter",
            "tab",
            "shift+tab",
            "esc",
            "left",
            "right",
            "up",
            "down",
            "home",
            "end",
            "pageup",
            "pagedown",
            "backspace",
            "f1",
            "f24",
            "ctrl+q",
            "ctrl+\\",
            "alt+h",
            "alt+H",
            "ctrl+alt+x",
            "shift+f1",
            "]",
            "+",
        ] {
            assert_eq!(key(text).to_string(), text, "{text}");
        }
        for bad in [
            "",
            "ctrl+",
            "hyper+x",
            "f25",
            "f0",
            "spcae",
            "shift+1",
            "ctrl+shift+",
        ] {
            assert!(Key::parse(bad).is_err(), "{bad:?} is no key");
        }
    }

    #[test]
    fn a_key_matches_the_events_its_handler_took() {
        let none = KeyModifiers::NONE;
        let shift = KeyModifiers::SHIFT;
        let ctrl = KeyModifiers::CONTROL;
        assert!(key("z").matches(&event(KeyCode::Char('z'), none)));
        assert!(!key("z").matches(&event(KeyCode::Char('Z'), shift)));
        assert!(!key("z").matches(&event(KeyCode::Char('z'), KeyModifiers::ALT)));
        assert!(key("Z").matches(&event(KeyCode::Char('Z'), shift)));
        assert!(
            key("Z").matches(&event(KeyCode::Char('Z'), none)),
            "Caps Lock"
        );
        assert!(
            key("Z").matches(&event(KeyCode::Char('z'), shift)),
            "a kitty-style Shift"
        );
        assert!(key("ctrl+p").matches(&event(KeyCode::Char('p'), ctrl)));
        assert!(key("ctrl+p").matches(&event(KeyCode::Char('P'), ctrl | shift)));
        assert!(!key("ctrl+p").matches(&event(KeyCode::Char('p'), none)));
        assert!(key("shift+tab").matches(&event(KeyCode::BackTab, shift)));
        assert!(key("shift+tab").matches(&event(KeyCode::BackTab, none)));
        assert!(key("f13").matches(&event(KeyCode::F(13), none)));
        assert!(!key("f1").matches(&event(KeyCode::F(1), shift)));
    }

    #[test]
    fn treetops_own_keys_pass_its_own_checks() {
        let keymap = Keymap::new(&BTreeMap::new()).unwrap();
        // rename gave its key to base and is on the palette alone.
        for action in Action::ALL.iter().filter(|a| **a != Action::Rename) {
            assert!(
                !keymap.keys(*action).is_empty(),
                "{} has a key",
                action.name()
            );
        }
        let mut names: Vec<&str> = Action::ALL.iter().map(|a| a.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Action::ALL.len(), "every name is one action's");
    }

    #[test]
    fn a_binding_replaces_that_actions_keys_and_no_others() {
        let keymap =
            keymap_ok("park = \"Z\"\nshare_code = \"z\"\nnext_tab = [\"]\", \"ctrl+n\"]\n");
        assert_eq!(keymap.keys(Action::Park), [key("Z")]);
        assert_eq!(keymap.keys(Action::ShareCode), [key("z")]);
        assert_eq!(keymap.keys(Action::NextTab), [key("]"), key("ctrl+n")]);
        assert_eq!(keymap.keys(Action::Diff), [key("D")], "unnamed, as shipped");
        let z = event(KeyCode::Char('Z'), KeyModifiers::SHIFT);
        assert_eq!(keymap.action(Context::Trees, &z), Some(Action::Park));
        // No key at all is allowed, but for the way back to Normal.
        assert_eq!(keymap_ok("park = []").keys(Action::Park), []);
    }

    /// The keymap of `toml`, which treetop takes.
    pub(crate) fn keymap_ok(toml: &str) -> Keymap {
        keymap(toml).unwrap()
    }

    #[test]
    fn a_retired_action_in_keys_is_ignored_with_a_warning_rather_than_refused() {
        let keymap = keymap_ok("plan_new = \"n\"\npark = \"Y\"");
        assert_eq!(keymap.keys(Action::Park), [key("Y")], "the rest still read");
        assert_eq!(keymap.keys(Action::NewAgent), [key("n")], "n is not taken");
        assert_eq!(keymap.warnings().len(), 1);
        assert!(
            keymap.warnings()[0].starts_with("keys.plan_new: "),
            "{:?}",
            keymap.warnings()
        );
        assert!(keymap_ok("park = \"Y\"").warnings().is_empty());
        // ANB-168's: a config from before Parked took the Backburner's key.
        let keymap = keymap_ok("backburner = \"x\"\nfold_parked = \"Z\"");
        assert_eq!(keymap.keys(Action::Park), [key("x")], "x is not taken");
        assert_eq!(keymap.warnings().len(), 2, "{:?}", keymap.warnings());
    }

    #[test]
    fn a_binding_takes_its_key_from_treetops_own_action_where_both_are_read() {
        let keymap = keymap_ok("park = \"s\"");
        assert_eq!(keymap.keys(Action::FocusDown), [], "s was the table's");
        assert_eq!(keymap.keys(Action::IssueStatus), [key("s")], "not on trees");
        // A global key is read everywhere, so it is taken on every screen.
        let keymap = keymap_ok("zoom = \"ctrl+r\"");
        assert_eq!(keymap.keys(Action::Reload), []);
    }

    #[test]
    fn every_line_of_the_starter_uncommented_is_treetops_own_keys() {
        let starter = starter();
        let uncommented: String = starter
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(entry) if entry.contains(" = ") => entry,
                _ => line,
            })
            .collect::<Vec<&str>>()
            .join("\n");
        let config: config::Config = toml::from_str(&uncommented).unwrap();
        assert_eq!(config.keys.len(), Action::ALL.len(), "a line per action");
        let keymap = Keymap::new(&config.keys).unwrap();
        let shipped = Keymap::default();
        for action in Action::ALL {
            assert_eq!(
                keymap.keys(*action),
                shipped.keys(*action),
                "{}",
                action.name()
            );
        }
        // As written, every line commented out, it changes no key.
        let config: config::Config = toml::from_str(&starter).unwrap();
        assert!(config.keys.is_empty());
    }

    #[test]
    fn a_context_reads_its_own_keys_after_the_global_ones() {
        let keymap = Keymap::new(&BTreeMap::new()).unwrap();
        let s = event(KeyCode::Char('s'), KeyModifiers::NONE);
        assert_eq!(keymap.action(Context::Trees, &s), Some(Action::FocusDown));
        assert_eq!(
            keymap.action(Context::Linear, &s),
            Some(Action::IssueStatus)
        );
        let ctrl_q = event(KeyCode::Char('q'), KeyModifiers::CONTROL);
        assert_eq!(
            keymap.action(Context::Diff, &ctrl_q),
            Some(Action::ToWindow)
        );
        let j = event(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(
            keymap.action(Context::Trees, &j),
            None,
            "movement is no action"
        );
        assert_eq!(keymap.label(Action::ToWindow), "^Q");
        assert_eq!(keymap.label(Action::Mark), "Space");
    }

    /// A chat's keys go to it but for the global ones, so each is read
    /// however a terminal with no extended keys reports it, and Claude
    /// Code's Ctrl+] is left to the chat.
    #[test]
    fn a_chats_global_keys_are_read_however_the_terminal_reports_them() {
        let keymap = Keymap::default();
        let global = |code, modifiers| keymap.action(Context::Global, &event(code, modifiers));
        let (ctrl, none) = (KeyModifiers::CONTROL, KeyModifiers::NONE);
        assert_eq!(global(KeyCode::Char('\\'), ctrl), Some(Action::Double));
        assert_eq!(
            global(KeyCode::Char('4'), ctrl),
            Some(Action::Double),
            "Ctrl+\\ as 0x1c"
        );
        assert_eq!(global(KeyCode::Char('\\'), none), None);
        assert_eq!(global(KeyCode::Char('q'), ctrl), Some(Action::ToWindow));
        assert_eq!(global(KeyCode::Char(']'), ctrl), None, "Claude Code's");
        assert_eq!(global(KeyCode::Char('5'), ctrl), None, "Ctrl+] as 0x1d");
        for f in [13, 16, 19, 24] {
            assert_eq!(
                global(KeyCode::F(f), none),
                Some(Action::ToWindow),
                "a remapped Caps Lock: F{f}"
            );
        }
    }

    #[test]
    fn a_bad_entry_is_refused_by_name() {
        for (toml, why) in [
            ("prak = \"Z\"", "keys.prak: no such action"),
            ("park = \"hyper+z\"", "keys.park: \"hyper+z\" is not a key"),
            (
                "park = \"n\"\nnew_agent = \"n\"",
                "keys.park: n is already new_agent on trees",
            ),
            (
                "park = \"j\"",
                "keys.park: j is a fixed movement key on trees",
            ),
            (
                "park = \"ctrl+q\"\nto_window = \"ctrl+q\"",
                "keys.park: ctrl+q is already to_window everywhere",
            ),
            (
                "to_window = \"left\"",
                "keys.to_window: left is a fixed movement key on window",
            ),
            (
                "park = \"ctrl+c\"",
                "keys.park: ctrl+c is a fixed quit key on trees",
            ),
            ("to_window = []", "keys.to_window: it needs a key"),
            (
                "zoom = \"Z\"",
                "keys.zoom: Z is typed into a chat; a key on every screen needs ctrl or alt",
            ),
        ] {
            let err = keymap(toml).unwrap_err();
            assert!(err.starts_with(why), "{toml}: {err}");
        }
        let err = toml::from_str::<config::Config>("[keys]\npark = 3").unwrap_err();
        assert!(err.to_string().contains("a key"), "{err}");
    }

    #[test]
    fn a_fixed_key_is_fixed_only_where_it_is_read() {
        // u is the window's half-page key, and free on the table.
        assert_eq!(keymap_ok("park = \"u\"").keys(Action::Park), [key("u")]);
        let err = keymap("leave = \"u\"").unwrap_err();
        assert!(
            err.starts_with("keys.leave: u is a fixed half-page key on window"),
            "{err}"
        );
    }

    /// The issues crate's tests press its own keys, so they describe
    /// treetop only while treetop's own put every Issues command there too.
    #[test]
    fn treetops_own_issues_keys_are_the_issues_screens_own() {
        let help = |keys: Option<issues::Keys>| {
            let mut screen = issues::Screen::without_source(Vec::new(), "none".into(), Vec::new());
            if let Some(keys) = keys {
                screen = screen.with_keys(keys);
            }
            screen.handle_key(event(KeyCode::Char('?'), KeyModifiers::NONE));
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    screen.draw_over(frame, area, area, &issues::Palette::default());
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..40)
                .map(|y| {
                    (0..120)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<String>>()
                .join("\n")
        };
        let own = help(None);
        assert!(own.contains("z Z"), "the ? overlay is open:\n{own}");
        assert_eq!(help(Some(Keymap::default().issues())), own);
    }
}
