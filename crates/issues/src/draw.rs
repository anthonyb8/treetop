//! Drawing the Issues screen: the list on top, the issue under the cursor
//! below with its description and comments, and the bar at the bottom. An
//! open issue takes the whole screen. On the program's panels the list and
//! the issue are drawn into the boxes it lays out, from the same pieces.

use std::time::{SystemTime, UNIX_EPOCH};

use linear::{Detail, Issue, Link};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Padding, Paragraph, Row, Table, TableState, Wrap};

use crate::Palette;
use crate::compose::Compose;
use crate::form::{FIELDS, Field, Form};
use crate::host::{Host, Work};
use crate::keys::Hint::{self, Bound, Fixed};
use crate::keys::{Command, Keys};
use crate::markdown::{self, Piece};
use crate::panel::{self, ROWS};
use crate::picker::{Kind, Picker};
use crate::picture::Picture;
use crate::roadmap::days_from_civil;
use crate::screen::{Focus, Screen, issues_said};
use crate::targets::Target;
use crate::views::Group;

/// The bar's keys, most used first; `?` lists them all.
const KEYS: [(Hint, &str); 6] = [
    (Fixed("Enter"), "read"),
    (Bound(Command::PickUp), "pick up"),
    (Bound(Command::Fold), "fold"),
    (Bound(Command::Filter), "search"),
    (Fixed("Tab"), "trees"),
    (Bound(Command::Help), "help"),
];

/// The bar's keys on the list while issues are marked.
const MARKED_KEYS: [(Hint, &str); 7] = [
    (Bound(Command::Status), "status"),
    (Bound(Command::Assignee), "assignee"),
    (Bound(Command::Project), "project"),
    (Bound(Command::Priority), "priority"),
    (Fixed("Esc"), "unmark"),
    (Bound(Command::Mark), "mark"),
    (Bound(Command::MarkAll), "all"),
];

/// The bar's keys on the panels, with [1] the list's.
const PANEL_LIST_KEYS: [(Hint, &str); 12] = [
    (Bound(Command::Status), "status"),
    (Bound(Command::Assignee), "assignee"),
    (Bound(Command::Project), "project"),
    (Bound(Command::Priority), "priority"),
    (Fixed("Enter"), "read it"),
    (Bound(Command::PickUp), "pick up"),
    (Bound(Command::Filter), "find"),
    (Fixed("Esc"), "projects"),
    (Bound(Command::Filters), "filters"),
    (Bound(Command::Mark), "mark"),
    (Fixed("Tab"), "Trees"),
    (Bound(Command::Help), "help"),
];

/// The bar's keys on the panels, with [2] whose issues to list.
const PANEL_SIDE_KEYS: [(Hint, &str); 5] = [
    (Fixed("j/k"), "move"),
    (Fixed("Enter"), "list its issues"),
    (Fixed("1"), "issues"),
    (Fixed("Tab"), "Trees"),
    (Bound(Command::Help), "help"),
];

/// The bar's keys on the roadmap: the three to start with, the rest being
/// in the help.
const ROADMAP_KEYS: [(Hint, &str); 3] = [
    (Fixed("Enter"), "shows its issues"),
    (Bound(Command::Filter), "finds an issue"),
    (Bound(Command::Help), "all keys"),
];

/// The bar's keys on the panels, with an issue in [1].
const PANEL_ISSUE_KEYS: [(Hint, &str); 12] = [
    (Fixed("j/k"), "scroll"),
    (Fixed("Esc"), "back"),
    (Bound(Command::Status), "status"),
    (Bound(Command::Assignee), "assignee"),
    (Bound(Command::Project), "project"),
    (Bound(Command::Priority), "priority"),
    (Bound(Command::PickUp), "pick up"),
    (Bound(Command::Comment), "comment"),
    (Bound(Command::Edit), "edit"),
    (Bound(Command::Browser), "browser"),
    (Fixed("Tab"), "links"),
    (Bound(Command::Help), "help"),
];

/// The bar's keys inside an open issue.
const ISSUE_KEYS: [(Hint, &str); 5] = [
    (Fixed("Esc"), "back"),
    (Fixed("Tab"), "links"),
    (Bound(Command::PickUp), "pick up"),
    (Bound(Command::Browser), "open"),
    (Bound(Command::Help), "help"),
];

/// The bar's keys over an image on the whole screen.
const VIEWER_KEYS: [(Hint, &str); 3] = [
    (Fixed("Esc"), "back"),
    (Fixed("← →"), "other images"),
    (Bound(Command::Browser), "open it in the browser"),
];

/// The bar's keys in the comment box.
const COMPOSE_KEYS: [(Hint, &str); 3] = [
    (Fixed("Enter"), "send"),
    (Fixed(new_line!()), "new line"),
    (Fixed("Esc"), "cancel"),
];

/// The bar's keys in the form, by the field the cursor is in.
fn form_keys(field: Field) -> &'static [(&'static str, &'static str)] {
    match field {
        Field::Title => &[("Tab", "next field"), ("Ctrl+S", "save"), ("Esc", "cancel")],
        Field::Description => &[
            ("Enter", "new line"),
            ("Ctrl+E", "$EDITOR"),
            ("Shift+Tab", "back"),
            ("Ctrl+S", "save"),
            ("Esc", "cancel"),
        ],
        _ => &[
            ("Enter", "change"),
            ("Tab", "next field"),
            ("Ctrl+S", "save"),
            ("Esc", "cancel"),
        ],
    }
}

/// Every key, for the `?` overlay.
const HELP: [(&[Hint], &str); 31] = [
    (
        &[Fixed("Enter →")],
        "read it: the whole issue, its description and comments",
    ),
    (
        &[Fixed("← h Esc")],
        "back to the list, and from there to the roadmap",
    ),
    (
        &[Fixed("1 2")],
        "on the roadmap: the projects, or the sprint and its people",
    ),
    (
        &[Fixed("J K PgDn PgUp")],
        "scroll the preview below the list, a line or a page",
    ),
    (
        &[Bound(Command::PickUp)],
        "pick it up: an agent on it in a new tree",
    ),
    (
        &[Bound(Command::Status)],
        "status: its number picks one, typing narrows them; marked, every one's",
    ),
    (
        &[Bound(Command::Priority)],
        "priority: urgent to none; marked, every one's",
    ),
    (
        &[Bound(Command::Labels)],
        "labels: Tab marks or unmarks each, Enter applies them",
    ),
    (
        &[Bound(Command::Assignee)],
        "assignee: you, nobody, or a teammate; marked, every one's",
    ),
    (
        &[Bound(Command::Project)],
        "project: one of the team's, or none; marked, every one's",
    ),
    (
        &[Bound(Command::Mark), Bound(Command::MarkAll)],
        "mark the issue and move down, or every one shown; Esc unmarks",
    ),
    (
        &[Bound(Command::Comment)],
        concat!(
            "comment: Markdown, ",
            new_line!(),
            " for a new line, Enter sends"
        ),
    ),
    (
        &[Bound(Command::Edit)],
        "edit: title, fields and description in one form, Ctrl+S saves",
    ),
    (
        &[Bound(Command::New)],
        "new issue: the same form, every field in one go",
    ),
    (
        &[Bound(Command::Filter)],
        "search: narrows the list as you type, ids and titles; Esc clears it",
    ),
    (
        &[Fixed("Tab")],
        "in the search: AI finds the issues about it, done ones too",
    ),
    (
        &[Bound(Command::Filters)],
        "filters: assignee, creator, status, priority, label, project, cycle, grouping",
    ),
    (
        &[Bound(Command::Fold), Bound(Command::FoldAll)],
        "fold the status or project group under the cursor, or every group",
    ),
    (
        &[Fixed("1 to 5")],
        "views: mine, all, by project, by status, this cycle",
    ),
    (
        &[Fixed("6 to 9")],
        "your own views, from [views] in the config",
    ),
    (&[Bound(Command::Mine)], "only yours, or everyone's"),
    (
        &[
            Bound(Command::PrevTab),
            Bound(Command::NextTab),
            Bound(Command::Source),
        ],
        "the issue source before or after, work and personal, or the next",
    ),
    (&[Bound(Command::Browser)], "open it in the browser"),
    (
        &[Bound(Command::Reload)],
        "read the list and the team again",
    ),
    (
        &[Fixed("Tab Enter")],
        "in an issue: move to a link or image, and open it; Esc back",
    ),
    (
        &[Fixed("j k ↑ ↓")],
        "move, or scroll the issue you are reading",
    ),
    (&[Fixed("Space PgUp")], "a page down or up in the issue"),
    (&[Fixed("g G")], "top, bottom"),
    (
        &[Bound(Command::Ask)],
        "ask the assistant about this issue; it answers in its chat",
    ),
    (&[Fixed("Tab")], "back to the trees"),
    (&[Bound(Command::Quit)], "quit"),
];

/// What the bar says on the left: the keys for what is on screen, or a
/// message or error in their place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bar<'a> {
    Keys(Vec<(&'a str, &'static str)>),
    Message(&'a str),
    Error(&'a str),
}

pub(crate) fn fg(color: ratatui::style::Color) -> Style {
    Style::new().fg(color)
}

/// How long ago `iso`, an RFC 3339 time, was, as short as it can be said:
/// `now`, `4m`, `3h`, `2d`, `5w`.
pub(crate) fn age(iso: &str) -> String {
    let Some(at) = seconds(iso) else {
        return String::new();
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let secs = now.saturating_sub(at);
    match secs {
        0..60 => "now".into(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        86_400..1_209_600 => format!("{}d", secs / 86_400),
        _ => format!("{}w", secs / 604_800),
    }
}

/// Seconds since the epoch of `iso`, `2026-10-17T10:00:00.000Z`, read in UTC.
fn seconds(iso: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (h, min, s) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let days = days_from_civil(y, m, d);
    u64::try_from(days * 86_400 + h * 3_600 + min * 60 + s).ok()
}

/// The issue's priority, in a word, or cut to four letters in the panels'
/// narrow column.
fn priority(issue: &Issue, p: &Palette, is_short: bool) -> Cell<'static> {
    let text = match issue.priority {
        1 if is_short => "urg",
        3 if is_short => "med",
        1..=4 => issue.priority_label(),
        _ => "",
    };
    Cell::from(text).style(priority_style(issue, p))
}

/// An urgent issue loud, a high one in the warning colour, the rest quieter.
fn priority_style(issue: &Issue, p: &Palette) -> Style {
    match issue.priority {
        1 => fg(p.danger).add_modifier(Modifier::BOLD),
        2 => fg(p.warning),
        3 => fg(p.text),
        _ => fg(p.muted),
    }
}

/// Which tree is working on the issue, and its agent's state, as
/// `work_span` says it.
fn work_cell(host: &dyn Host, id: &str, p: &Palette) -> Cell<'static> {
    host.work_on(id)
        .map_or_else(|| Cell::from(""), |work| Cell::from(work_span(&work, p)))
}

/// The work on an issue as the WORK column says it, for the program's own
/// panels to say it the same: `4 · waiting` loud, a busy one green, the
/// rest muted, or `ready`.
pub fn work_span(work: &Work, p: &Palette) -> Span<'static> {
    let text = if work.is_ready {
        "ready".to_string()
    } else {
        let agent = work.agent.as_deref().unwrap_or("no agent");
        format!("{} · {agent}", work.tree)
    };
    Span::styled(text, work_style(work, p))
}

/// The work on an issue in words, for [1] on the panels: its tree and
/// agent, whether it is ready, or that nobody has it yet, and the key of
/// `keys` that picks it up.
fn work_said(host: &dyn Host, id: &str, keys: &Keys, p: &Palette) -> Span<'static> {
    let Some(work) = host.work_on(id) else {
        let said = match keys.says(Command::PickUp, "picks it up") {
            Some(says) => format!("nobody yet: {says}"),
            None => "nobody yet".to_string(),
        };
        return Span::styled(said, fg(p.muted));
    };
    let text = if work.is_ready {
        "ready to pick up: nothing blocks it".to_string()
    } else {
        let agent = work.agent.as_deref().unwrap_or("none");
        format!("tree {}, agent {agent}", work.tree)
    };
    Span::styled(text, work_style(&work, p))
}

/// What needs you loud, a busy agent or a ready issue green, the rest
/// muted.
fn work_style(work: &Work, p: &Palette) -> Style {
    if work.is_ready {
        fg(p.success).add_modifier(Modifier::BOLD)
    } else if work.needs_you {
        fg(p.warning).add_modifier(Modifier::BOLD)
    } else if work.agent.as_deref() == Some("busy") {
        fg(p.success)
    } else {
        fg(p.muted)
    }
}

/// `text`, cut with an ellipsis when it is wider than `room`.
fn cut_to(text: &str, room: usize) -> String {
    if Span::raw(text).width() <= room {
        return text.to_string();
    }
    let mut cut = String::new();
    for c in text.chars() {
        if Span::raw(format!("{cut}{c}")).width() + 1 > room {
            break;
        }
        cut.push(c);
    }
    format!("{}…", cut.trim_end())
}

fn key_bar(keys: &[(&str, &str)], width: u16, p: &Palette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut used = 0;
    for (key, label) in keys {
        let pair = [
            Span::styled(format!(" {key} "), p.badge),
            Span::raw(format!(" {label} ")),
        ];
        let pair_width: usize = pair.iter().map(Span::width).sum();
        if used + pair_width > usize::from(width) {
            break;
        }
        used += pair_width;
        spans.extend(pair);
    }
    spans
}

impl Screen {
    /// Draws the screen in `area`, the WORK column from what `host` knows.
    pub fn draw(&self, frame: &mut Frame, area: Rect, p: &Palette, host: &dyn Host) {
        if let Some(form) = &self.form {
            let [body, footer] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
            let block = Block::bordered()
                .border_style(fg(p.accent))
                .padding(Padding::new(2, 2, 1, 0))
                .title(Span::styled(
                    format!(" {} ", self.form_title().unwrap_or_default()),
                    fg(p.accent).add_modifier(Modifier::BOLD),
                ));
            draw_form(frame, block.inner(body), form, p, self.picker.is_none());
            frame.render_widget(block, body);
            self.draw_footer(frame, footer, p);
        } else if self.focus == Focus::Issue {
            let [issue, footer] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
            match self.viewer {
                Some(at) => self.draw_viewer(frame, issue, at, p),
                None => self.draw_reading(frame, issue, p),
            }
            self.draw_footer(frame, footer, p);
        } else if self.is_roadmap() {
            let [body, footer] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
            self.draw_roadmap(frame, body, p);
            self.draw_footer(frame, footer, p);
        } else {
            let [list, detail, footer] = Layout::vertical([
                Constraint::Percentage(50),
                Constraint::Fill(1),
                Constraint::Length(1),
            ])
            .areas(area);
            self.draw_list(frame, list, p, host, false);
            self.draw_detail(frame, detail, p);
            self.draw_footer(frame, footer, p);
        }
        self.draw_over(frame, area, area, p);
        if let Some(compose) = &self.compose {
            draw_compose(frame, area, compose, p);
        }
    }

    /// What is open over the screen: the help and the filters over the
    /// whole of `area`, and a picker, with the filters' own over them too,
    /// in the middle of `window`, [1] on the panels.
    pub fn draw_over(&self, frame: &mut Frame, area: Rect, window: Rect, p: &Palette) {
        if self.is_help {
            draw_help(frame, area, p, &self.keys);
        } else if let (Some(at), None) = (self.panel, &self.picker) {
            self.draw_panel(frame, area, at, p);
        } else if let Some(picker) = &self.picker {
            let on = if self.panel.is_some() { area } else { window };
            draw_picker(frame, on, picker, p);
        }
    }

    /// The screen takes the whole of its area even on the panels: an image
    /// filling it.
    pub fn is_full_screen(&self) -> bool {
        self.viewer.is_some()
    }

    /// The form or the comment box is open, so what is typed goes there.
    pub fn is_writing(&self) -> bool {
        self.form.is_some() || self.compose.is_some()
    }

    /// The open form's title: the issue it edits, or the team a new one
    /// goes to.
    pub fn form_title(&self) -> Option<String> {
        let form = self.form.as_ref()?;
        let team = self.teams.get(&self.source).map(|t| t.key.as_str());
        Some(match (form.id(), team) {
            (Some(id), _) => format!("Edit {id}"),
            (None, Some(team)) if !team.is_empty() => format!("New issue in {team}"),
            (None, _) => "New issue".to_string(),
        })
    }

    /// [1]'s body on the panels: the filter line, and the list in the
    /// columns that fit beside [2].
    pub fn draw_list_panel(&self, frame: &mut Frame, area: Rect, p: &Palette, host: &dyn Host) {
        if self.is_grouped_beside() {
            self.draw_grouped(frame, area, p, host);
        } else {
            self.draw_list(frame, area, p, host, true);
        }
    }

    /// [2]'s title beside the roadmap: the project listed, or how many
    /// issues are.
    pub fn beside_title(&self, p: &Palette) -> Vec<Span<'static>> {
        let Some(name) = self.listed_project().map(|project| project.name.clone()) else {
            let mut spans = vec![Span::raw(" [2] Issues ")];
            spans.extend(self.list_title(p));
            return spans;
        };
        let mut spans = vec![Span::raw(format!(" [2] {name} "))];
        // The count is in the panel, by group.
        spans.extend(self.list_title(p).into_iter().skip(1));
        spans.retain(|span| !span.content.contains("loading"));
        spans
    }

    /// [1]'s title after its tabs of sources: how many issues it lists,
    /// how many are marked, and whether it is reading them, each its own
    /// span so a narrow title can give up the last.
    pub fn list_title(&self, p: &Palette) -> Vec<Span<'static>> {
        // Without a source of its own the filter line says so, and lists
        // nothing to count.
        if self.is_without_source {
            return Vec::new();
        }
        let mut spans = vec![Span::styled(
            format!("· {} ", issues_said(self.issues.len())),
            fg(p.muted),
        )];
        if !self.marked.is_empty() {
            spans.push(Span::styled(
                format!("· {} marked ", self.marked.len()),
                fg(p.success).add_modifier(Modifier::BOLD),
            ));
        }
        if self.is_loading {
            spans.push(Span::styled("· loading... ", fg(p.info)));
        }
        spans
    }

    /// [1]'s title after its number: the issues opened to get here, the one
    /// shown marked, and its title.
    pub fn issue_title(&self, p: &Palette) -> Vec<Span<'static>> {
        let mut spans = self.trail_spans(p);
        if let Some(issue) = self.current() {
            spans.push(Span::raw(format!(" {} ", issue.title)));
        } else if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans
    }

    /// How far down the issue shown is, for the bottom of its box, once it
    /// is longer than the box.
    pub fn issue_scrolled(&self, p: &Palette) -> Option<Line<'static>> {
        let max = self.max_scroll.get();
        (max > 0 && self.current().is_some()).then(|| {
            Line::styled(
                format!(
                    " {}% ",
                    u32::from(self.scroll.min(max)) * 100 / u32::from(max)
                ),
                fg(p.muted),
            )
        })
    }

    /// The bar's left, by what is on screen: the keys, or the message or
    /// error there is in their place.
    pub fn bar(&self) -> Bar<'_> {
        if self.search.is_some() {
            let mut keys = vec![("Enter", "keep it"), ("Esc", "clear it"), ("↑ ↓", "move")];
            if self.has_finder() {
                keys.insert(1, ("Tab", "AI finds what is about it"));
            }
            return Bar::Keys(keys);
        }
        // A picker on the panels takes every key, so the bar says its own;
        // the screen of its own keeps them on the picker's border alone.
        if let Some(picker) = self.picker.as_ref().filter(|_| self.is_panels) {
            return Bar::Keys(match picker.kind {
                crate::picker::Kind::Labels => vec![
                    ("type", "narrow"),
                    ("Tab", "mark"),
                    ("Enter", "apply"),
                    ("Esc", "cancel"),
                ],
                _ if picker.has_numbers() => vec![
                    ("1-9", "pick"),
                    ("type", "narrow"),
                    ("Enter", "pick"),
                    ("Esc", "cancel"),
                ],
                _ => vec![("type", "narrow"), ("Enter", "pick"), ("Esc", "cancel")],
            });
        }
        if self.panel.is_some() && self.picker.is_none() {
            return Bar::Keys(vec![
                ("Enter", "change"),
                ("x", "clear"),
                ("c", "clear all"),
                ("Esc", "close"),
            ]);
        }
        if self.choosing.is_some() && self.message.is_none() {
            return Bar::Keys(self.bar_keys(&[
                (Fixed("Enter"), "choose"),
                (Bound(Command::Filter), "search"),
                (Bound(Command::Filters), "filters"),
                (Fixed("→"), "read"),
                (Fixed("Esc"), "cancel"),
            ]));
        }
        if let Some(message) = &self.message {
            return Bar::Message(message);
        }
        if self.is_roadmap() {
            return Bar::Keys(self.bar_keys(&ROADMAP_KEYS));
        }
        if let (Some(err), false) = (&self.error, self.issues.is_empty()) {
            return Bar::Error(err);
        }
        Bar::Keys(match &self.form {
            Some(form) => form_keys(form.field).to_vec(),
            // Off the panels the comment popup lists its keys on its own border.
            None if self.compose.is_some() && self.is_panels => self.bar_keys(&COMPOSE_KEYS),
            None if self.focus == Focus::Issue && self.viewer.is_some() => {
                self.bar_keys(&VIEWER_KEYS)
            }
            None if self.focus == Focus::Issue && self.is_panels => {
                self.bar_keys(&PANEL_ISSUE_KEYS)
            }
            None if self.focus == Focus::Issue => self.bar_keys(&ISSUE_KEYS),
            None if self.focus == Focus::Side => self.bar_keys(&PANEL_SIDE_KEYS),
            None if !self.marked.is_empty() => self.bar_keys(&MARKED_KEYS),
            None if self.is_panels => self.bar_keys(&PANEL_LIST_KEYS),
            None => self.bar_keys(&KEYS),
        })
    }

    /// `keys` as the bar writes them, a command on no key left out.
    fn bar_keys(&self, keys: &[(Hint, &'static str)]) -> Vec<(&str, &'static str)> {
        keys.iter()
            .map(|(hint, does)| (self.keys.hint(*hint), *does))
            .filter(|(key, _)| !key.is_empty())
            .collect()
    }

    /// The list, the filter line above it: every column on the screen of
    /// its own, or, `is_compact`, those that fit beside [2] on the panels.
    fn draw_list(
        &self,
        frame: &mut Frame,
        area: Rect,
        p: &Palette,
        host: &dyn Host,
        is_compact: bool,
    ) {
        let [bar, area] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        self.draw_bar(frame, bar, p);
        // Without a source of the repository's own, the error says the key
        // that shows one anyway.
        let anyway = (self.is_without_source && self.source_count() > 0)
            .then(|| {
                let does = format!("shows {} anyway", self.source_name());
                self.keys.says(Command::Source, &does)
            })
            .flatten();
        let note = match (&self.error, self.issues.is_empty(), self.is_loading) {
            (Some(err), true, _) => Some(match anyway {
                Some(says) => (format!(" {err}; {says}"), fg(p.danger)),
                None => (format!(" {err}"), fg(p.danger)),
            }),
            (None, true, true) => Some((" reading issues...".to_string(), fg(p.muted))),
            (None, true, false) => {
                let changes = [
                    self.keys.says(Command::Filters, "changes the filters"),
                    self.keys.says(Command::Filter, "the search"),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<String>>()
                .join(", ");
                let said = if changes.is_empty() {
                    " no issues match".to_string()
                } else {
                    format!(" no issues match; {changes}")
                };
                Some((said, fg(p.muted)))
            }
            _ => None,
        };
        if let Some((text, style)) = note {
            frame.render_widget(
                Paragraph::new(text).style(style).wrap(Wrap { trim: false }),
                area,
            );
            return;
        }
        // Grouped by status, each heading already says it, so the column
        // would only repeat it. The compact list leaves the labels out and
        // puts what can be changed with a key after the title.
        let has_status = self.group != Group::Status;
        // With a status column too, a screen under 110 has no room for the
        // title beside every other column at its widest.
        let is_compact = is_compact || (has_status && area.width < 110);
        let order: Vec<usize> = if is_compact {
            vec![0, 2, 3, 1, 5, 6]
        } else {
            (0..7).collect()
        };
        let order: Vec<usize> = order
            .into_iter()
            .filter(|c| *c != 1 || has_status)
            .collect();
        let columns = |cells: Vec<Cell<'static>>| -> Vec<Cell<'static>> {
            order
                .iter()
                .map(|at| cells.get(*at).cloned().unwrap_or_default())
                .collect()
        };
        let priority_heading = if is_compact { "PRI" } else { "PRIORITY" };
        let header = Row::new(columns(
            [
                "ID",
                "STATUS",
                priority_heading,
                "TITLE",
                "LABELS",
                "ASSIGNEE",
                "WORK",
            ]
            .map(Cell::from)
            .to_vec(),
        ))
        .style(p.header);
        // The compact list gives the title what it can: an id of eight,
        // `urg`, and `12 · waiting` are as wide as its columns go.
        let id_width = match (is_compact, self.marked.is_empty()) {
            (true, true) => 9,
            (true, false) => 11,
            (false, true) => 10,
            (false, false) => 12,
        };
        // The compact list cuts a long title with an ellipsis, as [1]'s
        // title is, rather than mid-word at the next column: its room is what
        // the box leaves after a column of air each side, the other columns
        // and the spaces between them.
        let status_width = if has_status { 14 + 1 } else { 0 };
        let title_room = usize::from(area.width)
            .saturating_sub(2 + usize::from(id_width) + 4 + status_width + 14 + 14 + 4);
        let title_cell = |title: &str| -> Cell<'static> {
            if is_compact {
                Cell::from(cut_to(title, title_room))
            } else {
                Cell::from(title.to_string())
            }
        };
        // A grouped list puts a heading row above each group, so the cursor's
        // row on screen counts the headings above it.
        let mut rows: Vec<Row> = Vec::new();
        // Each row's issue, none for a heading, and how tall it is.
        let mut places: Vec<(Option<usize>, u16)> = Vec::new();
        let mut cursor_row = 0;
        for (at, issue) in self.issues.iter().enumerate() {
            let is_folded = self.is_folded(at);
            if let Some(heading) = self.heading(at) {
                let count = self.issues[at..]
                    .iter()
                    .enumerate()
                    .take_while(|(n, _)| *n == 0 || self.heading(at + n).is_none())
                    .count();
                // A folded group's heading is its only row, so the cursor
                // anywhere in it sits on the heading.
                if is_folded && self.group_of(self.selected).as_ref() == Some(&heading) {
                    cursor_row = rows.len();
                }
                places.push((None, 1));
                let glyph = if is_folded { "▸" } else { "▾" };
                rows.push(Row::new(columns(vec![
                    Cell::from(glyph).style(fg(p.accent)),
                    Cell::from(""),
                    Cell::from(""),
                    Cell::from(Line::from(vec![
                        Span::styled(heading, fg(p.title).add_modifier(Modifier::BOLD)),
                        Span::styled(format!("  {count}"), fg(p.muted)),
                    ])),
                ])));
            }
            if is_folded {
                continue;
            }
            if at == self.selected {
                cursor_row = rows.len();
            }
            // While any are marked, each row says whether it is.
            let id = match (self.marked.is_empty(), self.marked.contains(&issue.id)) {
                (true, _) => Cell::from(issue.id.clone()).style(fg(p.accent)),
                (false, true) => Cell::from(Line::from(vec![
                    Span::styled("✓ ", fg(p.success).add_modifier(Modifier::BOLD)),
                    Span::styled(issue.id.clone(), fg(p.accent).add_modifier(Modifier::BOLD)),
                ])),
                (false, false) => Cell::from(format!("  {}", issue.id)).style(fg(p.accent)),
            };
            // An issue found about a subject says why under its title.
            let why = self.related.as_ref().and_then(|r| r.why.get(&issue.id));
            let title = match why {
                None => title_cell(&issue.title),
                Some(why) => Cell::from(vec![
                    Line::raw(cut_to(&issue.title, title_room)),
                    Line::styled(cut_to(why, title_room), fg(p.muted)),
                ]),
            };
            let height = if why.is_some() { 2 } else { 1 };
            places.push((Some(at), height));
            rows.push(
                Row::new(columns(vec![
                    id,
                    Cell::from(issue.state.clone()).style(fg(p.info)),
                    priority(issue, p, is_compact),
                    title,
                    Cell::from(issue.labels.join(", ")).style(fg(p.special)),
                    Cell::from(issue.assignee.clone().unwrap_or_default()).style(fg(p.muted)),
                    work_cell(host, &issue.id, p),
                ]))
                .height(height),
            );
        }
        let widths = [
            Constraint::Length(id_width),
            Constraint::Length(14),
            Constraint::Length(if is_compact { 4 } else { 8 }),
            Constraint::Fill(1),
            Constraint::Length(18),
            Constraint::Length(14),
            Constraint::Length(14),
        ];
        let widths = order.iter().map(|at| widths[*at]);
        let table = Table::new(rows, widths)
            .header(header)
            .row_highlight_style(p.cursor);
        let mut state = TableState::default().with_selected(Some(cursor_row));
        // In [1]'s box the table keeps a column of air each side, as the
        // filter line above it and the other panels' text do.
        let area = if is_compact {
            Block::new().padding(Padding::horizontal(1)).inner(area)
        } else {
            area
        };
        frame.render_stateful_widget(table, area, &mut state);
        // Only the panels take a click on the list, and clear these first.
        if !self.is_panels {
            return;
        }
        let mut hits = self.road_hits.borrow_mut();
        // Under the header.
        let mut y = area.y + 1;
        for (at, height) in places.into_iter().skip(state.offset()) {
            if y >= area.bottom() {
                break;
            }
            if let Some(at) = at {
                let row = Rect::new(area.x, y, area.width, height.min(area.bottom() - y));
                hits.push((row, crate::roadmap::Hit::Listed(at)));
            }
            y += height;
        }
    }

    /// The line above the list, saying what it shows: whose issues, which,
    /// whatever else narrows them, and the search, or the search box while
    /// it is typed in.
    pub(crate) fn draw_bar(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        if let Some(text) = &self.search {
            let line = Line::from(vec![
                Span::styled(" Search › ", fg(p.accent).add_modifier(Modifier::BOLD)),
                Span::raw(text.clone()),
            ]);
            let x = u16::try_from(line.width())
                .unwrap_or(0)
                .min(area.width.saturating_sub(1));
            frame.render_widget(Paragraph::new(line), area);
            let hint = Line::styled("Tab asks AI ", fg(p.muted));
            let hint_width = u16::try_from(hint.width()).unwrap_or(0);
            if self.has_finder() && x + hint_width + 2 < area.width {
                let at = Rect::new(area.right() - hint_width, area.y, hint_width, 1);
                frame.render_widget(Paragraph::new(hint), at);
            }
            frame.set_cursor_position((area.x + x, area.y));
            return;
        }
        if let Some(what) = &self.choosing {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(" Choose ", fg(p.accent).add_modifier(Modifier::BOLD)),
                    Span::styled(what.clone(), fg(p.title).add_modifier(Modifier::BOLD)),
                    Span::styled("  ·  Enter chooses it, Esc cancels", fg(p.muted)),
                ])),
                area,
            );
            return;
        }
        if self.is_without_source {
            frame.render_widget(
                Paragraph::new(" no issue source for this repository").style(fg(p.muted)),
                area,
            );
            return;
        }
        if let Some(related) = &self.related {
            let said = if related.is_reading {
                " Looking for what is about "
            } else {
                " About "
            };
            let mut spans = vec![
                Span::styled(said, fg(p.title).add_modifier(Modifier::BOLD)),
                Span::styled(format!("“{}”", related.subject), fg(p.special)),
            ];
            spans.push(Span::styled(
                if related.is_reading {
                    "  ·  those with its words meanwhile, Esc stops"
                } else {
                    "  ·  closest first, done ones too, Esc goes back"
                },
                fg(p.muted),
            ));
            frame.render_widget(Paragraph::new(Line::from(spans)), area);
            return;
        }
        let mut hint = Line::default();
        for (command, does) in [
            (Command::Filters, " filters  "),
            (Command::Filter, " search "),
        ] {
            let key = self.keys.label(command);
            if !key.is_empty() {
                hint.push_span(Span::styled(key.to_string(), fg(p.accent)));
                hint.push_span(Span::styled(does, fg(p.muted)));
            }
        }
        let hint_width = u16::try_from(hint.width()).unwrap_or(0);
        let pieces: Vec<(String, Style)> = panel::describe(&self.filters, self.group)
            .into_iter()
            .enumerate()
            .map(|(at, piece)| {
                let style = if at == 0 {
                    fg(p.title).add_modifier(Modifier::BOLD)
                } else {
                    fg(p.info)
                };
                (piece, style)
            })
            .collect();
        let sep = "  ·  ";
        let width = |text: &str| Span::raw(text).width();
        let search = self.search_text().map(|search| format!("“{search}”"));
        // A narrow list drops the filters that do not fit whole, so none is
        // cut mid-word and two spaces always part them from the hints. The
        // search narrows the list most, so it is kept over the filters
        // before it, and cut itself only when nothing else is left to drop.
        let room = usize::from(area.width.saturating_sub(hint_width)).saturating_sub(2);
        let search_width = search.as_deref().map_or(0, |s| width(sep) + width(s));
        let filter_room = room.saturating_sub(search_width);
        let mut spans = vec![Span::raw(" ")];
        let mut used = 1;
        let last = pieces.len().saturating_sub(1);
        for (at, (piece, style)) in pieces.into_iter().enumerate() {
            let piece_width = if at > 0 { width(sep) } else { 0 } + width(&piece);
            // Any piece but the last keeps room for the ellipsis after it.
            let ellipsis = if at == last { 0 } else { 2 };
            if at > 0 && used + piece_width + ellipsis > filter_room {
                if used + 2 <= filter_room {
                    spans.push(Span::styled(" …", fg(p.muted)));
                    used += 2;
                }
                break;
            }
            if at > 0 {
                spans.push(Span::styled(sep, fg(p.border)));
            }
            spans.push(Span::styled(piece, style));
            used += piece_width;
        }
        if let Some(search) = search {
            let left = room.saturating_sub(used + width(sep));
            let search = if width(&search) <= left {
                search
            } else {
                let mut cut: String = String::new();
                for c in search.chars() {
                    if width(&cut) + width(c.encode_utf8(&mut [0; 4])) + 1 > left {
                        break;
                    }
                    cut.push(c);
                }
                format!("{cut}…")
            };
            spans.push(Span::styled(sep, fg(p.border)));
            spans.push(Span::styled(search, fg(p.special)));
        }
        let [left, right] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(hint_width)]).areas(area);
        frame.render_widget(Paragraph::new(Line::from(spans)), left);
        frame.render_widget(Paragraph::new(hint), right);
    }

    /// The filter panel over the list: a row per filter, its value, the
    /// cursor's row marked.
    fn draw_panel(&self, frame: &mut Frame, area: Rect, at: usize, p: &Palette) {
        let rows: Vec<Line> = ROWS
            .iter()
            .enumerate()
            .map(|(n, row)| {
                let value = panel::value(*row, &self.filters, self.group);
                let is_set = panel::current(*row, &self.filters, self.group).is_some();
                let mark = if n == at { "› " } else { "  " };
                let line = Line::from(vec![
                    Span::styled(format!("{mark}{:<10}", row.label()), fg(p.muted)),
                    Span::styled(
                        value,
                        if is_set {
                            fg(p.info).add_modifier(Modifier::BOLD)
                        } else {
                            fg(p.text)
                        },
                    ),
                ]);
                if n == at { line.style(p.cursor) } else { line }
            })
            .collect();
        let width = 52.min(area.width);
        let height = u16::try_from(rows.len() + 2).unwrap_or(8).min(area.height);
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 3,
            width,
            height,
        );
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(rows).block(Block::bordered().border_style(fg(p.accent)).title(
                Span::styled(" Filters ", fg(p.title).add_modifier(Modifier::BOLD)),
            )),
            popup,
        );
    }

    /// The issue under the cursor, below the list: as much as fits.
    fn draw_detail(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        let block = Block::bordered()
            .border_style(fg(p.border))
            .padding(Padding::horizontal(1));
        let Some(issue) = self.current() else {
            match self.folded_note() {
                Some(text) => frame.render_widget(
                    Paragraph::new(Line::styled(text, fg(p.muted))).block(block),
                    area,
                ),
                None => frame.render_widget(block, area),
            }
            return;
        };
        let block = block.title(Span::styled(
            format!(" {} ", issue.id),
            fg(p.accent).add_modifier(Modifier::BOLD),
        ));
        let detail = self.detail();
        // The row is what the list read and what edits update; the detail
        // adds the text and the comments.
        let mut lines = vec![
            Line::styled(
                issue.title.clone(),
                Style::new().add_modifier(Modifier::BOLD),
            ),
            fields(issue, p),
            Line::default(),
        ];
        match detail {
            None => lines.push(Line::styled("reading...", fg(p.muted))),
            Some(detail) => {
                match detail
                    .issue
                    .description
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                {
                    Some(text) => lines.extend(markdown::render(text, p)),
                    None => lines.push(Line::styled(
                        "no description",
                        fg(p.muted).add_modifier(Modifier::ITALIC),
                    )),
                }
                if !detail.comments.is_empty() {
                    lines.push(Line::default());
                    lines.push(Line::styled(
                        format!("── {} comment(s) ", detail.comments.len()),
                        fg(p.border),
                    ));
                }
                for comment in &detail.comments {
                    lines.push(Line::default());
                    lines.push(Line::from(vec![
                        Span::styled(
                            comment.author.clone(),
                            fg(p.title).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!("  {}", age(&comment.created_at)), fg(p.muted)),
                    ]));
                    lines.extend(markdown::render(&comment.body, p));
                }
            }
        }
        let inner = block.inner(area);
        let text = Paragraph::new(lines).wrap(Wrap { trim: false });
        let height = u16::try_from(text.line_count(inner.width)).unwrap_or(u16::MAX);
        let max = height.saturating_sub(inner.height);
        self.preview_max.set(max);
        self.preview_height.set(inner.height);
        self.preview_area.set(area);
        let scroll = self.preview_scroll(&issue.id);
        let block = if max > 0 {
            block.title_bottom(Line::styled(
                format!(
                    " {}%  J K or PgDn PgUp scroll it, Enter reads it whole ",
                    u32::from(scroll) * 100 / u32::from(max)
                ),
                fg(p.muted),
            ))
        } else {
            block
        };
        frame.render_widget(block, area);
        frame.render_widget(text.scroll((scroll, 0)), inner);
    }

    /// The heading of a folded group under the cursor, which stands for
    /// its issues: how many it has, and how to open it.
    fn folded_note(&self) -> Option<String> {
        let group = self
            .group_of(self.selected)
            .filter(|_| self.is_folded(self.selected))?;
        let count = (0..self.issues.len())
            .filter(|at| self.group_of(*at).as_ref() == Some(&group))
            .count();
        let opens = match self.keys.label(Command::Fold) {
            "" => "Enter opens it".to_string(),
            key => format!("{key} or Enter opens it"),
        };
        Some(format!("{group}: {count} issue(s), folded; {opens}"))
    }

    /// The issues read to get to the one shown: where it was opened from,
    /// then each issue opened from a link, the one shown last and marked;
    /// one opened from the trees starts the trail itself.
    fn trail_spans(&self, p: &Palette) -> Vec<Span<'static>> {
        let mut trail: Vec<&str> = self
            .issues
            .get(self.selected)
            .filter(|_| !self.is_from_outside && !self.is_folded(self.selected))
            .map(|i| i.id.as_str())
            .into_iter()
            .collect();
        trail.extend(self.trail.iter().map(String::as_str));
        let last = trail.len().saturating_sub(1);
        trail
            .iter()
            .enumerate()
            .map(|(at, id)| {
                if at == last {
                    Span::styled(id.to_string(), fg(p.accent).add_modifier(Modifier::BOLD))
                } else {
                    Span::styled(format!("{id} › "), fg(p.muted))
                }
            })
            .collect()
    }

    /// The open issue over the whole of `area`, in its own box.
    fn draw_reading(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        let mut title = vec![Span::raw(" ")];
        title.extend(self.trail_spans(p));
        title.push(Span::raw(" "));
        let block = Block::bordered()
            .border_style(fg(p.accent))
            .padding(Padding::horizontal(1))
            .title(Line::from(title));
        self.draw_text(frame, block.inner(area), p, None);
        // Its bottom says how far down the text, once it is drawn, is.
        let block = match self.issue_scrolled(p) {
            Some(line) => block.title_bottom(line),
            None => block,
        };
        frame.render_widget(block, area);
    }

    /// [1]'s body on the panels: the issue under the cursor, or one opened
    /// from its links, whole, its fields a row each with its work from
    /// `host`, the comment box under it while one is written; or the form,
    /// while it is open.
    pub fn draw_issue(&self, frame: &mut Frame, inner: Rect, p: &Palette, host: &dyn Host) {
        if let Some(form) = &self.form {
            // A row of air under [1]'s title, as the form has on a screen
            // of its own, and over [1]'s bottom, so the description's box
            // does not sit on it.
            let body = Block::new().padding(Padding::vertical(1)).inner(inner);
            return draw_form(frame, body, form, p, self.picker.is_none());
        }
        let Some(compose) = &self.compose else {
            return self.draw_text(frame, inner, p, Some(host));
        };
        // The comment box docks under the issue it is on, which scrolls in
        // what is left above it.
        let height = compose_height(compose, inner.width).min(inner.height);
        let [text, docked] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(height)]).areas(inner);
        self.draw_text(frame, text, p, Some(host));
        draw_compose_box(frame, docked, compose, p, false);
    }

    /// The issue shown, in `inner`: its title and fields, its links, its
    /// description with its images, and its comments, scrolled. With a
    /// `host` it is headed as [1] on the panels, whose box has its title.
    fn draw_text(&self, frame: &mut Frame, inner: Rect, p: &Palette, host: Option<&dyn Host>) {
        self.hits.borrow_mut().clear();
        self.placed.borrow_mut().clear();
        let Some(issue) = self.current() else {
            self.max_scroll.set(0);
            let text = if self.trail.is_empty()
                && let Some(note) = self.folded_note()
            {
                note
            } else if let Some(id) = self.viewed_id() {
                format!("reading {id}...")
            } else if self.is_loading {
                // Until the list is read, [2] says it is being read.
                String::new()
            } else {
                "no issue under the cursor".to_string()
            };
            frame.render_widget(Paragraph::new(text).style(fg(p.muted)), inner);
            return;
        };
        let parts = self.reading_parts(issue, p, host);
        let heights: Vec<u16> = parts
            .iter()
            .map(|part| self.part_height(part, inner))
            .collect();
        let total: u16 = heights.iter().fold(0, |sum, h| sum.saturating_add(*h));
        let max = total.saturating_sub(inner.height);
        self.max_scroll.set(max);
        self.view_height.set(inner.height);
        let scroll = self.scroll.min(max);
        let mut offset: u16 = 0;
        for (part, height) in parts.iter().zip(heights) {
            if let Some(target) = part.target() {
                self.placed.borrow_mut().push((target, offset, height));
            }
            // The part's rows on screen: those between the scroll and the
            // bottom, and how many of its own rows the top cuts off.
            let top = offset.max(scroll);
            let bottom = offset
                .saturating_add(height)
                .min(scroll.saturating_add(inner.height));
            if top < bottom {
                let shown = Rect::new(inner.x, inner.y + (top - scroll), inner.width, bottom - top);
                self.draw_part(frame, part, shown, top - offset, height, p);
            }
            offset = offset.saturating_add(height);
        }
    }

    /// The open issue as parts to lay out one under another, headed by its
    /// title and fields, or with a `host` by a row for each field.
    fn reading_parts(&self, issue: &Issue, p: &Palette, host: Option<&dyn Host>) -> Vec<Part> {
        let mut parts = match host {
            None => vec![Part::Text(vec![
                Line::styled(
                    issue.title.clone(),
                    fg(p.title).add_modifier(Modifier::BOLD),
                ),
                fields(issue, p),
                Line::default(),
            ])],
            Some(host) => head_parts(issue, host, &self.keys, p),
        };
        match self.detail() {
            Some(detail) => parts.extend(body_parts(detail, &self.targets(), self.target, p)),
            None => parts.push(Part::Text(vec![Line::styled("reading...", fg(p.muted))])),
        }
        parts
    }

    /// The rows `part` takes in `inner`.
    fn part_height(&self, part: &Part, inner: Rect) -> u16 {
        match part {
            Part::Text(lines) => {
                let text = Paragraph::new(lines.clone()).wrap(Wrap { trim: false });
                u16::try_from(text.line_count(inner.width)).unwrap_or(u16::MAX)
            }
            Part::Row(..) | Part::Rule => 1,
            // The picture, then a line naming it.
            Part::Image { url, .. } => self.gallery.rows(url, inner.width, inner.height),
        }
    }

    /// Draws the rows of `part` from `skip` on in `shown`; it is `height`
    /// rows in all.
    fn draw_part(
        &self,
        frame: &mut Frame,
        part: &Part,
        shown: Rect,
        skip: u16,
        height: u16,
        p: &Palette,
    ) {
        match part {
            Part::Text(lines) => frame.render_widget(
                Paragraph::new(lines.clone())
                    .wrap(Wrap { trim: false })
                    .scroll((skip, 0)),
                shown,
            ),
            Part::Row(line, target) => {
                frame.render_widget(Paragraph::new(line.clone()), shown);
                self.hits.borrow_mut().push((shown, *target));
            }
            Part::Rule => frame.render_widget(
                Paragraph::new("─".repeat(usize::from(shown.width))).style(fg(p.border)),
                shown,
            ),
            Part::Image { target, url, alt } => {
                self.hits.borrow_mut().push((shown, *target));
                let is_here = self.target == Some(*target);
                let caption = self.caption(url, alt, is_here, p);
                self.gallery.draw(frame, url, caption, shown, skip, height);
            }
        }
    }

    /// The line under a picture: its name, how it is coming along, and on
    /// the one Tab is on, how to see it whole.
    fn caption(&self, url: &str, alt: &str, is_here: bool, p: &Palette) -> Line<'static> {
        let mut line = self.gallery.caption(url, alt, p);
        if is_here && matches!(self.gallery.get(url), Some(Picture::Ready { .. })) {
            line.spans.push(Span::styled(
                "  Enter shows it on the whole screen",
                fg(p.muted),
            ));
        }
        if is_here { line.style(p.cursor) } else { line }
    }

    /// Image `at` of the open issue over the whole of `area`.
    fn draw_viewer(&self, frame: &mut Frame, area: Rect, at: usize, p: &Palette) {
        let targets = self.targets();
        let images: Vec<usize> = targets
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(t, Target::Image { .. }))
            .map(|(i, _)| i)
            .collect();
        let Some(Target::Image { url, alt }) = targets.get(at) else {
            return;
        };
        let name = if alt.trim().is_empty() {
            "image"
        } else {
            alt.trim()
        };
        let place = images.iter().position(|i| *i == at).map_or(1, |n| n + 1);
        let block = Block::bordered()
            .border_style(fg(p.accent))
            .title(Span::styled(
                format!(" {name} · {place} of {} ", images.len()),
                fg(p.accent).add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.gallery.draw_whole(frame, url, inner, p);
    }

    fn draw_footer(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        let count = match self.issues.len() {
            1 => "1 issue".to_string(),
            n => format!("{n} issues"),
        };
        let mut right = vec![Span::raw(format!("  {count}"))];
        if !self.marked.is_empty() {
            right.push(Span::styled(
                format!("  {} marked", self.marked.len()),
                fg(p.success).add_modifier(Modifier::BOLD),
            ));
        }
        let source = if self.source_count() > 1 {
            format!(
                "  {} ({}/{})",
                self.source_name(),
                self.source + 1,
                self.source_count()
            )
        } else {
            format!("  {}", self.source_name())
        };
        right.push(Span::raw(source));
        // The bar above the list says what it shows; this, which view.
        right.push(Span::styled(
            format!("  {}", self.view_name()),
            fg(p.accent),
        ));
        if self.is_loading {
            right.push(Span::styled("  loading...", fg(p.info)));
        }
        // The list's count and view say nothing about the issue in the
        // form, and the roadmap's titles say them; the keys need the room.
        if self.form.is_some() || self.is_roadmap() {
            right.clear();
        }
        right.push(Span::raw(" "));
        right.push(Span::styled(" treetop · issues ", p.badge));
        let right = Line::from(right);
        let right_width = u16::try_from(right.width())
            .unwrap_or(u16::MAX)
            .min(area.width);
        let [left_area, right_area] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_width)]).areas(area);
        let left = match self.bar() {
            Bar::Keys(keys) => Line::from(key_bar(&keys, left_area.width, p)),
            Bar::Message(message) => Line::styled(format!(" {message}"), fg(p.warning)),
            Bar::Error(err) => Line::styled(format!(" {err}"), fg(p.danger)),
        };
        frame.render_widget(Paragraph::new(left).style(p.bar), left_area);
        frame.render_widget(Paragraph::new(right).style(p.bar), right_area);
    }
}

/// A piece of the open issue, laid out one under another.
enum Part {
    /// Lines, wrapped to the width.
    Text(Vec<Line<'static>>),
    /// One line, not wrapped, that leads to target `.1`.
    Row(Line<'static>, usize),
    /// A line across, under the fields.
    Rule,
    Image {
        target: usize,
        url: String,
        alt: String,
    },
}

impl Part {
    fn target(&self) -> Option<usize> {
        match self {
            Part::Text(_) | Part::Rule => None,
            Part::Row(_, target) | Part::Image { target, .. } => Some(*target),
        }
    }
}

/// [1]'s head on the panels: a row for each field, then a rule.
fn head_parts(issue: &Issue, host: &dyn Host, keys: &Keys, p: &Palette) -> Vec<Part> {
    vec![
        Part::Text(field_rows(issue, host, keys, p)),
        Part::Rule,
        Part::Text(vec![Line::default()]),
    ]
}

/// What `detail` says under the head: the issues it leads to, `target` the
/// one Tab is on, its description with its images, and its comments.
fn body_parts(
    detail: &Detail,
    targets: &[Target],
    target: Option<usize>,
    p: &Palette,
) -> Vec<Part> {
    let mut parts = Vec::new();
    let links: Vec<(usize, &Link)> = targets
        .iter()
        .enumerate()
        .filter_map(|(at, t)| match t {
            Target::Issue(link) => Some((at, link)),
            Target::Image { .. } => None,
        })
        .collect();
    if !links.is_empty() {
        parts.push(Part::Text(vec![Line::styled(
            "Linked issues",
            fg(p.muted).add_modifier(Modifier::BOLD),
        )]));
        for (at, link) in links {
            parts.push(Part::Row(link_line(link, target == Some(at), p), at));
        }
        parts.push(Part::Text(vec![Line::default()]));
    }
    // An image is found among the targets by its URL, so Tab and a click
    // reach it.
    let image_at = |url: &str| {
        targets
            .iter()
            .position(|t| matches!(t, Target::Image { url: u, .. } if u == url))
    };
    let markdown_parts = |text: &str, parts: &mut Vec<Part>| {
        for piece in markdown::pieces(text, p) {
            match piece {
                Piece::Lines(lines) => parts.push(Part::Text(lines)),
                Piece::Image { url, alt } => match image_at(&url) {
                    Some(at) => parts.push(Part::Image {
                        target: at,
                        url,
                        alt,
                    }),
                    None => parts.push(Part::Text(vec![markdown::image_line(&alt, p)])),
                },
            }
            parts.push(Part::Text(vec![Line::default()]));
        }
    };
    match detail
        .issue
        .description
        .as_deref()
        .filter(|d| !d.trim().is_empty())
    {
        Some(text) => markdown_parts(text, &mut parts),
        None => parts.push(Part::Text(vec![
            Line::styled("no description", fg(p.muted).add_modifier(Modifier::ITALIC)),
            Line::default(),
        ])),
    }
    if !detail.comments.is_empty() {
        parts.push(Part::Text(vec![Line::styled(
            format!("── {} comment(s) ", detail.comments.len()),
            fg(p.border),
        )]));
    }
    for comment in &detail.comments {
        parts.push(Part::Text(vec![
            Line::default(),
            Line::from(vec![
                Span::styled(
                    comment.author.clone(),
                    fg(p.title).add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  {}", age(&comment.created_at)), fg(p.muted)),
            ]),
        ]));
        markdown_parts(&comment.body, &mut parts);
    }
    while matches!(parts.last(), Some(Part::Text(lines)) if lines.iter().all(|l| l.width() == 0)) {
        parts.pop();
    }
    parts
}

/// `parts` as lines `width` wide, for a program that draws them itself:
/// the rule across, each image a line naming it.
fn part_lines(parts: Vec<Part>, width: u16, p: &Palette) -> Vec<Line<'static>> {
    parts
        .into_iter()
        .flat_map(|part| match part {
            Part::Text(lines) => lines,
            Part::Row(line, _) => vec![line],
            Part::Rule => vec![Line::styled("─".repeat(usize::from(width)), fg(p.border))],
            Part::Image { alt, .. } => vec![markdown::image_line(&alt, p)],
        })
        .collect()
}

/// The head of an issue as [1] on the panels has it, `width` wide, for the
/// program to show an issue the same elsewhere: a row for each field, with
/// `keys`' key that picks it up, then a rule.
pub fn issue_head(
    issue: &Issue,
    host: &dyn Host,
    keys: &Keys,
    width: u16,
    p: &Palette,
) -> Vec<Line<'static>> {
    part_lines(head_parts(issue, host, keys, p), width, p)
}

/// A piece of an issue as the program shows it: lines `width` wide, or
/// an image, to draw with a [`Gallery`](crate::Gallery).
pub enum Body {
    Lines(Vec<Line<'static>>),
    Image { url: String, alt: String },
}

/// What `detail` says under [1]'s head on the panels, `width` wide, for the
/// program to show an issue the same elsewhere: the issues it leads to,
/// its description and its comments, with their images.
pub fn issue_body(detail: &Detail, width: u16, p: &Palette) -> Vec<Body> {
    let targets = crate::targets::targets(detail);
    let mut body: Vec<Body> = Vec::new();
    for part in body_parts(detail, &targets, None, p) {
        match part {
            Part::Image { url, alt, .. } => body.push(Body::Image { url, alt }),
            text => {
                let lines = part_lines(vec![text], width, p);
                match body.last_mut() {
                    Some(Body::Lines(last)) => last.extend(lines),
                    _ => body.push(Body::Lines(lines)),
                }
            }
        }
    }
    body
}

/// A linked issue's row: how it is linked, its id, title and status, the
/// one Tab is on marked.
fn link_line(link: &Link, is_here: bool, p: &Palette) -> Line<'static> {
    let mark = if is_here { "› " } else { "  " };
    let line = Line::from(vec![
        Span::styled(format!("{mark}{:<14}", link.kind), fg(p.muted)),
        Span::styled(format!("{:<10}", link.id), fg(p.accent)),
        Span::raw(link.title.clone()),
        Span::styled(
            if link.state.is_empty() {
                String::new()
            } else {
                format!("  {}", link.state)
            },
            fg(p.info),
        ),
    ]);
    if is_here { line.style(p.cursor) } else { line }
}

/// The form in `inner`, inside the border its caller draws, its own on a
/// screen of its own or [1]'s on the panels: the title, the fields the
/// pickers set, and the description below, the field the cursor is in
/// marked. `has_cursor` puts the terminal's cursor in it, unless a picker
/// is over it.
fn draw_form(frame: &mut Frame, inner: Rect, form: &Form, p: &Palette, has_cursor: bool) {
    // The title, a gap, a row per picked field, a gap, the description's
    // heading, and its box below.
    let picked = FIELDS.len() - 2;
    let [title_area, _, fields_area, _, heading_area, text_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(u16::try_from(picked).unwrap_or(5)),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(inner);
    const LABEL: u16 = 12;
    let label = |field: Field| {
        let is_here = form.field == field;
        let style = if is_here {
            fg(p.accent).add_modifier(Modifier::BOLD)
        } else {
            fg(p.muted)
        };
        let mark = if is_here { "› " } else { "  " };
        Span::styled(format!("{mark}{}", field.label()), style)
    };
    // Each picked value is padded a column each side, so the title starts a
    // column in too, to line up.
    let [title_label, title_value] =
        Layout::horizontal([Constraint::Length(LABEL + 1), Constraint::Fill(1)]).areas(title_area);
    frame.render_widget(Paragraph::new(Line::from(label(Field::Title))), title_label);
    let title = form.title.text();
    if title.is_empty() && form.field != Field::Title {
        frame.render_widget(
            Paragraph::new("untitled").style(fg(p.muted).add_modifier(Modifier::ITALIC)),
            title_value,
        );
    } else {
        // A title longer than the row shows its end, where the cursor is.
        let (_, col) = form.title.cursor(usize::MAX);
        let room = usize::from(title_value.width.saturating_sub(1)).max(1);
        let skip = col.saturating_sub(room);
        let shown: String = title.chars().skip(skip).collect();
        frame.render_widget(
            Paragraph::new(shown).style(Style::new().add_modifier(Modifier::BOLD)),
            title_value,
        );
        if form.field == Field::Title && has_cursor {
            let x = u16::try_from(col - skip).unwrap_or(0);
            frame.set_cursor_position((title_value.x + x, title_value.y));
        }
    }
    let issue = &form.issue;
    let values: Vec<(Field, Option<String>, Style)> = vec![
        (
            Field::Status,
            Some(issue.state.clone()).filter(|s| !s.is_empty()),
            fg(p.info),
        ),
        (
            Field::Priority,
            (issue.priority > 0).then(|| issue.priority_label().to_string()),
            fg(p.warning),
        ),
        (
            Field::Labels,
            Some(issue.labels.join(", ")).filter(|l| !l.is_empty()),
            fg(p.special),
        ),
        (Field::Assignee, issue.assignee.clone(), fg(p.text)),
        (Field::Project, issue.project.clone(), fg(p.text)),
    ];
    let rows: Vec<Line> = values
        .into_iter()
        .map(|(field, value, style)| {
            let empty = match field {
                Field::Assignee => "unassigned",
                Field::Project => "no project",
                Field::Labels => "no labels",
                Field::Priority => "no priority",
                _ => "none",
            };
            let (text, style) = match value {
                Some(text) => (text, style),
                None => (empty.to_string(), fg(p.muted)),
            };
            let mut spans = vec![
                label(field),
                Span::raw(" ".repeat(usize::from(LABEL).saturating_sub(field.label().len() + 2))),
            ];
            if form.field == field {
                spans.push(Span::styled(format!(" {text} "), p.cursor));
                spans.push(Span::styled("  Enter changes it", fg(p.muted)));
            } else {
                spans.push(Span::styled(format!(" {text} "), style));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(rows), fields_area);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            label(Field::Description),
            Span::styled("   Markdown; Ctrl+E writes it in $EDITOR", fg(p.muted)),
        ])),
        heading_area,
    );
    let is_here = form.field == Field::Description;
    let text_block = Block::bordered()
        .border_style(fg(if is_here { p.accent } else { p.border }))
        .padding(Padding::horizontal(1));
    let text_inner = text_block.inner(text_area);
    frame.render_widget(text_block, text_area);
    // One column is kept for the cursor at the end of a full row.
    let width = text_inner.width.saturating_sub(1).max(1);
    form.width.set(width);
    let height = usize::from(text_inner.height).max(1);
    if form.description.is_empty() && !is_here {
        frame.render_widget(
            Paragraph::new("no description").style(fg(p.muted).add_modifier(Modifier::ITALIC)),
            text_inner,
        );
        return;
    }
    let rows = form.description.rows(usize::from(width));
    let (row, col) = form.description.cursor(usize::from(width));
    // The rows shown follow the cursor, moving no more than they must.
    let mut top = form.top.get().min(rows.len().saturating_sub(1));
    if row < top {
        top = row;
    } else if row >= top + height {
        top = row + 1 - height;
    }
    form.top.set(top);
    let lines: Vec<Line> = rows
        .iter()
        .skip(top)
        .take(height)
        .map(|(line, start, end)| {
            let text: String = form.description.lines()[*line]
                .chars()
                .skip(*start)
                .take(end - start)
                .collect();
            Line::raw(text)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), text_inner);
    if is_here && has_cursor {
        let y = u16::try_from(row - top).unwrap_or(0);
        let x = u16::try_from(col).unwrap_or(0);
        frame.set_cursor_position((text_inner.x + x, text_inner.y + y));
    }
}

/// The issue's fields a row each, for [1] on the panels, each said even
/// when it is not set: status, priority and assignee, labels, project and
/// cycle, and who works on it, or the key of `keys` that picks it up.
fn field_rows(issue: &Issue, host: &dyn Host, keys: &Keys, p: &Palette) -> Vec<Line<'static>> {
    let label = |text: &str| Span::styled(format!("{text:<10}"), fg(p.muted));
    let dot = || Span::styled("  ·  ", fg(p.border));
    let or_none = |value: String, style: Style, none: &str| {
        if value.is_empty() {
            Span::styled(none.to_string(), fg(p.muted))
        } else {
            Span::styled(value, style)
        }
    };
    let priority = Span::styled(
        match issue.priority {
            1..=4 => issue.priority_label(),
            _ => "no priority",
        },
        priority_style(issue, p),
    );
    vec![
        Line::from(vec![
            label("status"),
            Span::styled(issue.state.clone(), fg(p.info)),
            dot(),
            priority,
            dot(),
            or_none(
                issue.assignee.clone().unwrap_or_default(),
                fg(p.text),
                "unassigned",
            ),
        ]),
        Line::from(vec![
            label("labels"),
            or_none(issue.labels.join(", "), fg(p.special), "none"),
        ]),
        Line::from(vec![
            label("project"),
            or_none(
                issue.project.clone().unwrap_or_default(),
                fg(p.text),
                "none",
            ),
            dot(),
            or_none(
                issue.cycle.clone().unwrap_or_default(),
                fg(p.muted),
                "no cycle",
            ),
        ]),
        Line::from(vec![label("work"), work_said(host, &issue.id, keys, p)]),
    ]
}

/// The issue's fields on one line: status, priority, labels, assignee,
/// project and cycle, each only when set.
fn fields(issue: &Issue, p: &Palette) -> Line<'static> {
    let mut spans = vec![Span::styled(issue.state.clone(), fg(p.info))];
    let mut add = |text: String, style: Style| {
        spans.push(Span::styled("  ·  ", fg(p.border)));
        spans.push(Span::styled(text, style));
    };
    if issue.priority > 0 {
        add(issue.priority_label().to_string(), fg(p.warning));
    }
    if !issue.labels.is_empty() {
        add(issue.labels.join(", "), fg(p.special));
    }
    add(
        issue
            .assignee
            .clone()
            .unwrap_or_else(|| "unassigned".into()),
        fg(p.muted),
    );
    if let Some(project) = &issue.project {
        add(project.clone(), fg(p.text));
    }
    if let Some(cycle) = &issue.cycle {
        add(cycle.clone(), fg(p.muted));
    }
    Line::from(spans)
}

/// The picker in the middle of the screen: what is picked for which issue,
/// the query, and the choices it keeps, the issue's own marked.
pub fn draw_picker(frame: &mut Frame, area: Rect, picker: &Picker, p: &Palette) {
    let shown = picker.shown();
    let width = picker
        .choices
        .iter()
        .map(|c| c.name.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(24, 60)
        + 10;
    let rows = shown.len().clamp(1, 16);
    let height = u16::try_from(rows + 4).unwrap_or(u16::MAX).min(area.height);
    let width = u16::try_from(width).unwrap_or(u16::MAX).min(area.width);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let hint = match picker.kind {
        Kind::Labels => " Tab marks  Enter applies  Esc cancels ",
        _ => " Enter picks  Esc cancels ",
    };
    let block = Block::bordered()
        .border_style(fg(p.accent))
        .title(Span::styled(
            match picker.kind {
                Kind::Choice => format!(" {} ", picker.issue),
                kind => format!(" {} of {} ", kind.noun(), picker.issue),
            },
            fg(p.title).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(Line::styled(hint, fg(p.muted)));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);
    let mut lines = vec![
        Line::from(vec![
            Span::styled("› ", fg(p.accent)),
            Span::raw(picker.query.clone()),
            Span::styled("_", fg(p.muted)),
        ]),
        Line::default(),
    ];
    // The cursor stays in view in a long list.
    let first = picker.cursor.saturating_sub(rows.saturating_sub(1));
    for (at, choice) in shown.iter().enumerate().skip(first).take(rows) {
        let is_marked = match picker.kind {
            Kind::Labels => choice
                .id
                .as_ref()
                .is_some_and(|id| picker.marked.contains(id)),
            _ => !picker.is_mixed && choice.id == picker.current,
        };
        let mark = match (picker.kind, is_marked) {
            (Kind::Labels, true) => "[x] ",
            (Kind::Labels, false) => "[ ] ",
            (_, true) => "● ",
            (_, false) => "  ",
        };
        let number = match at {
            _ if !picker.has_numbers() => String::new(),
            0..9 => format!("{} ", at + 1),
            _ => "  ".to_string(),
        };
        let style = if at == picker.cursor {
            p.cursor
        } else {
            Style::new()
        };
        lines.push(
            Line::from(vec![
                Span::styled(mark, fg(p.accent)),
                Span::styled(number, fg(p.warning)),
                Span::raw(choice.name.clone()),
            ])
            .style(style),
        );
    }
    if shown.is_empty() {
        lines.push(Line::styled("nothing matches", fg(p.muted)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// The comment box in the middle of `area`, on a screen of its own.
fn draw_compose(frame: &mut Frame, area: Rect, compose: &Compose, p: &Palette) {
    let width = area.width.saturating_sub(8).min(100);
    let height = compose_height(compose, width).min(area.height);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    draw_compose_box(frame, popup, compose, p, true);
}

/// The comment's rows wrapped inside a box `width` wide, between its
/// borders and a column of air each side, an empty line kept as a row.
fn compose_rows(compose: &Compose, width: u16) -> Vec<String> {
    let inner_width = usize::from(width.saturating_sub(4)).max(1);
    let mut rows: Vec<String> = Vec::new();
    for line in compose.text.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            rows.push(String::new());
        }
        rows.extend(chars.chunks(inner_width).map(|c| c.iter().collect()));
    }
    rows
}

/// How tall the comment box `width` wide is: as tall as the comment, from
/// six rows to fourteen, and its border.
fn compose_height(compose: &Compose, width: u16) -> u16 {
    let shown = compose_rows(compose, width).len().clamp(6, 14);
    u16::try_from(shown + 2).unwrap_or(u16::MAX)
}

/// The comment box in `area`: the text, wrapped, the end of a long one kept
/// in view. `has_keys` says its keys along its bottom, where no bar under
/// it says them.
fn draw_compose_box(frame: &mut Frame, area: Rect, compose: &Compose, p: &Palette, has_keys: bool) {
    let rows = compose_rows(compose, area.width);
    let mut block = Block::bordered()
        .border_style(fg(p.accent))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            format!(" Comment on {} ", compose.issue),
            fg(p.title).add_modifier(Modifier::BOLD),
        ));
    if has_keys {
        block = block.title_bottom(Line::styled(
            concat!(" Enter sends  ", new_line!(), " new line  Esc cancels "),
            fg(p.muted),
        ));
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if compose.text.is_empty() {
        frame.render_widget(
            Paragraph::new("Markdown; mention people with @name")
                .style(fg(p.muted).add_modifier(Modifier::ITALIC)),
            inner,
        );
        frame.set_cursor_position((inner.x, inner.y));
        return;
    }
    let first = rows.len().saturating_sub(usize::from(inner.height));
    let lines: Vec<Line> = rows[first..].iter().map(|r| Line::raw(r.clone())).collect();
    let last = rows.last().map_or(0, |r| r.chars().count());
    let cursor_row = u16::try_from(rows.len() - 1 - first).unwrap_or(0);
    frame.render_widget(Paragraph::new(lines), inner);
    frame.set_cursor_position((
        inner.x
            + u16::try_from(last)
                .unwrap_or(0)
                .min(inner.width.saturating_sub(1)),
        inner.y + cursor_row,
    ));
}

/// The keys, over the middle of `area`, on a screen of its own: on the
/// panels the program lists them with its own.
/// A row whose commands are on no key is left out.
fn draw_help(frame: &mut Frame, area: Rect, p: &Palette, keys: &Keys) {
    let rows: Vec<(String, &str)> = HELP
        .iter()
        .map(|(hints, does)| {
            let keys: Vec<&str> = hints.iter().map(|hint| keys.hint(*hint)).collect();
            if keys.iter().all(|key| key.is_empty()) {
                return (String::new(), *does);
            }
            // One of a pair on no key keeps its place as `-`, so the
            // other's key stays beside what it does.
            let keys: Vec<&str> = keys
                .iter()
                .map(|key| if key.is_empty() { "-" } else { key })
                .collect();
            (keys.join(" "), *does)
        })
        .filter(|(key, _)| !key.is_empty())
        .collect();
    let width = rows
        .iter()
        .map(|(_, does)| does.chars().count())
        .max()
        .unwrap_or(0)
        + 14;
    let lines: Vec<Line> = rows
        .iter()
        .map(|(key, does)| {
            Line::from(vec![
                Span::styled(
                    format!(" {key:<10} "),
                    fg(p.accent).add_modifier(Modifier::BOLD),
                ),
                Span::raw(does.to_string()),
            ])
        })
        .collect();
    let height = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let width = u16::try_from(width).unwrap_or(u16::MAX).min(area.width);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_style(fg(p.accent))
                .title(Span::styled(
                    " Keys ",
                    fg(p.title).add_modifier(Modifier::BOLD),
                ))
                .title_bottom(Line::styled(" any key closes ", fg(p.muted))),
        ),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_rfc_3339_time_in_utc() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2026-10-17T10:00:00.000Z"), Some(1_792_231_200));
        assert_eq!(seconds("garbage"), None);
        assert_eq!(age("garbage"), "");
    }
}
