//! The keys of what the screen does, given by the program it runs in so
//! they follow its own keymap, or the screen's own without one. Movement,
//! the digits, Enter, Tab, Esc, the filter panel's and a picker's keys, and
//! typing are the screen's and fixed.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What a key on the list or an issue does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Ask the program's assistant about the issue.
    Ask,
    /// Search the issues.
    Filter,
    /// The next issue source.
    NextTab,
    /// The last issue source.
    PrevTab,
    Help,
    Quit,
    Status,
    Priority,
    Comment,
    Labels,
    Assignee,
    Project,
    Edit,
    New,
    /// Open the issue, or the image on screen, in the browser.
    Browser,
    Mark,
    MarkAll,
    Fold,
    FoldAll,
    /// The filter panel.
    Filters,
    /// Mine, or everyone's.
    Mine,
    Reload,
    /// The next issue source, saying so when there is no other.
    Source,
    /// Put an agent on the issue.
    PickUp,
}

impl Command {
    /// Every command.
    pub const ALL: [Command; 24] = [
        Command::Ask,
        Command::Filter,
        Command::NextTab,
        Command::PrevTab,
        Command::Help,
        Command::Quit,
        Command::Status,
        Command::Priority,
        Command::Comment,
        Command::Labels,
        Command::Assignee,
        Command::Project,
        Command::Edit,
        Command::New,
        Command::Browser,
        Command::Mark,
        Command::MarkAll,
        Command::Fold,
        Command::FoldAll,
        Command::Filters,
        Command::Mine,
        Command::Reload,
        Command::Source,
        Command::PickUp,
    ];

    /// Its key on the screen of its own.
    fn own(self) -> char {
        match self {
            Command::Ask => ':',
            Command::Filter => '/',
            Command::NextTab => ']',
            Command::PrevTab => '[',
            Command::Help => '?',
            Command::Quit => 'q',
            Command::Status => 's',
            Command::Priority => 'p',
            Command::Comment => 'c',
            Command::Labels => 'l',
            Command::Assignee => 'a',
            Command::Project => 'v',
            Command::Edit => 'e',
            Command::New => 'n',
            Command::Browser => 'o',
            Command::Mark => 'x',
            Command::MarkAll => 'X',
            Command::Fold => 'z',
            Command::FoldAll => 'Z',
            Command::Filters => 'f',
            Command::Mine => 'm',
            Command::Reload => 'r',
            Command::Source => 'w',
            Command::PickUp => 'P',
        }
    }
}

/// The command a key is on.
type Read = Box<dyn Fn(&KeyEvent) -> Option<Command>>;

/// Where the screen's commands are: which a key is, and each one's key as
/// the bar writes it.
pub struct Keys {
    read: Read,
    /// In `Command::ALL`'s order; empty for a command on no key.
    labels: Vec<String>,
}

impl Keys {
    /// The keys `read` puts each command on, `label` writing a command's
    /// key for the bar, or nothing for one on none.
    pub fn new(
        read: impl Fn(&KeyEvent) -> Option<Command> + 'static,
        label: impl Fn(Command) -> String,
    ) -> Keys {
        Keys {
            read: Box::new(read),
            labels: Command::ALL.into_iter().map(label).collect(),
        }
    }

    /// The command `key` is on, None for a key on none.
    pub(crate) fn command(&self, key: &KeyEvent) -> Option<Command> {
        (self.read)(key)
    }

    /// The key of `command` as the bar writes it, empty for none.
    pub(crate) fn label(&self, command: Command) -> &str {
        Command::ALL
            .iter()
            .position(|c| *c == command)
            .and_then(|at| self.labels.get(at))
            .map_or("", String::as_str)
    }

    /// `hint` as the bar writes it, empty for a command on no key.
    pub(crate) fn hint(&self, hint: Hint) -> &str {
        match hint {
            Hint::Fixed(key) => key,
            Hint::Bound(command) => self.label(command),
        }
    }

    /// `does` after the key of `command`, as a message says how to do it,
    /// as "n opens it again"; None when it is on no key.
    pub(crate) fn says(&self, command: Command, does: &str) -> Option<String> {
        let key = self.label(command);
        (!key.is_empty()).then(|| format!("{key} {does}"))
    }
}

/// The screen's own keys, which a program with no keymap of its own, and
/// the screen's tests, read.
impl Default for Keys {
    fn default() -> Keys {
        Keys::new(
            |key| match key.code {
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    Command::ALL.into_iter().find(|command| command.own() == c)
                }
                _ => None,
            },
            |command| command.own().to_string(),
        )
    }
}

/// A key as the bar and the `?` overlay name it: a fixed one, as written,
/// or a command's, wherever the program has put it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hint {
    Fixed(&'static str),
    Bound(Command),
}
