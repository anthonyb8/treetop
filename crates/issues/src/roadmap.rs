//! What the screen opens on for a source with projects: [1] the projects,
//! under their status with who leads each, beside the open issues of the one
//! under the cursor, [2]; and [3] the sprint, how it goes and what each
//! person is on. One cursor goes through [1] and [3], Enter lists the issues
//! of what it is on, on the panels in [2], beside the two, which stay, and
//! `s` gives the project under it another status. A source with no projects
//! has a panel of whose issues to list in their place.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use linear::{ANY_STATE, RoadIssue, RoadProject, Roadmap, Sprint, UNASSIGNED};

use linear::ProjectChange;

use crate::picker::{Choice, Picker};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, HighlightSpacing, List, ListItem, ListState, Padding, Paragraph, Wrap,
};

use crate::draw::{fg, work_span};
use crate::keys::Command;
use crate::screen::{Action, Focus, STALE, Screen};
use crate::views::{Group, progress, urgency_order};
use crate::worker::Request;
use crate::{Filters, Host, Palette, Work};

/// The most columns the issue a person is on takes in the sprint.
const ON_WIDTH: usize = 60;

/// Days an issue in progress may go without a change before its row says so.
const QUIET: i64 = 4;

/// How many days off a due date is near, and counted down in days.
const SOON: i64 = 14;

/// The narrowest the projects and the open issues of one read side by side.
const BESIDE: u16 = 90;

const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A source's roadmap as last read, why its last read failed, and when it
/// was asked for.
#[derive(Default)]
pub(crate) struct Road {
    pub(crate) read: Option<Roadmap>,
    pub(crate) error: Option<String>,
    pub(crate) asked_at: Option<Instant>,
    pub(crate) is_reading: bool,
    /// The source has no projects to show, so its list is all there is.
    pub(crate) is_none: bool,
}

/// The panels of the roadmap's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Panel {
    Projects,
    Sprint,
}

/// What of a project a picker on the roadmap changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edit {
    Status,
    Lead,
}

impl Edit {
    fn noun(self) -> &'static str {
        match self {
            Edit::Status => "Status",
            Edit::Lead => "Lead",
        }
    }
}

/// Something a click on lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hit {
    Project(usize),
    /// An open issue of the project under the cursor.
    Issue(usize),
    /// A row of the sprint, its own first, then each person's.
    Sprint(usize),
    Side(usize),
    /// An issue of the list.
    Listed(usize),
}

/// What the panel beside the list offers for a source with no projects: whose
/// issues, yours or everyone's.
const SIDES: [&str; 2] = ["My issues", "All open"];

/// A person's part of the sprint.
struct Person<'a> {
    /// None for the issues on no one.
    name: Option<&'a str>,
    issues: Vec<&'a RoadIssue>,
}

/// Days since the epoch of the civil date, after Howard Hinnant's
/// days_from_civil.
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date `days` after the epoch: its year, month and day.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The day of `iso`, a date or an RFC 3339 time.
fn day(iso: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    Some(days_from_civil(
        number(0..4)?,
        number(5..7)?,
        number(8..10)?,
    ))
}

/// Today, by UTC as Linear's times are.
pub(crate) fn today() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    i64::try_from(secs / 86_400).unwrap_or(0)
}

/// `days` as `Jan 30`, with its year when it is not `now`'s or the next.
fn said(days: i64, now: i64) -> String {
    let (y, m, d) = civil(days);
    let month = MONTH_NAMES[usize::try_from(m - 1).unwrap_or(0)];
    if (0..=1).contains(&(y - civil(now).0)) {
        format!("{month} {d}")
    } else {
        format!("{month} {d} {y}")
    }
}

fn width(text: &str) -> usize {
    Span::raw(text).width()
}

/// `text` in exactly `room` columns, cut with an ellipsis when longer.
fn cell(text: &str, room: usize) -> String {
    if width(text) <= room {
        return format!("{text}{}", " ".repeat(room - width(text)));
    }
    let mut cut = String::new();
    for c in text.chars() {
        if width(&cut) + width(c.encode_utf8(&mut [0; 4])) + 1 > room {
            break;
        }
        cut.push(c);
    }
    let cut = if room == 0 {
        String::new()
    } else {
        format!("{}…", cut.trim_end())
    };
    format!("{cut}{}", " ".repeat(room.saturating_sub(width(&cut))))
}

/// Every issue of `project` is done, however late.
fn is_finished(project: &RoadProject) -> bool {
    project.total > 0 && project.done == project.total
}

/// The sprint's people, `me` first, then by name, the issues on no one last.
fn people<'a>(sprint: &'a Sprint, me: Option<&str>) -> Vec<Person<'a>> {
    let mut people: Vec<Person<'a>> = Vec::new();
    for issue in &sprint.issues {
        let name = issue.assignee.as_deref();
        match people.iter_mut().find(|p| p.name == name) {
            Some(person) => person.issues.push(issue),
            None => people.push(Person {
                name,
                issues: vec![issue],
            }),
        }
    }
    people.sort_by_key(|p| {
        (
            p.name.is_none(),
            p.name != me,
            p.name.map(str::to_lowercase),
        )
    });
    people
}

/// Whether the sprint's done issues keep up with its days gone by.
fn pace(sprint: &Sprint, now: i64, p: &Palette) -> Option<(String, Color)> {
    let (starts, ends) = (day(&sprint.starts)?, day(&sprint.ends)?);
    let all = i64::try_from(sprint.issues.len()).ok()?;
    let done = i64::try_from(sprint.issues.iter().filter(|i| i.is_done()).count()).ok()?;
    let gone = (now - starts).clamp(0, (ends - starts).max(1));
    // Rounded down, so an issue counts as behind only once its day is over.
    let due = all * gone / (ends - starts).max(1);
    Some(match due - done {
        ..=0 => ("on pace".to_string(), p.success),
        behind => (format!("{behind} behind pace"), p.warning),
    })
}

/// When a project is due, in words and their colour.
fn due_said(project: &RoadProject, now: i64, p: &Palette) -> (String, Color) {
    match project.target.as_deref().and_then(day) {
        _ if is_finished(project) => ("every issue done".into(), p.success),
        Some(due) if due < now => (format!("late, was due {}", said(due, now)), p.danger),
        Some(due) if due == now => ("due today".into(), p.warning),
        Some(due) if due == now + 1 => ("due tomorrow".into(), p.warning),
        Some(due) if due - now <= SOON => (
            format!("due {}, in {} days", said(due, now), due - now),
            p.warning,
        ),
        Some(due) => (format!("due {}", said(due, now)), p.text),
        None => ("no due date".into(), p.muted),
    }
}

/// How many of a project's issues in the sprint are done, and in all.
fn part(project: &RoadProject, sprint: Option<&Sprint>) -> (usize, usize) {
    let issues = sprint.map_or(&[][..], |s| &s.issues);
    let of_it = issues
        .iter()
        .filter(|i| i.project.as_ref() == Some(&project.id));
    let done = of_it.clone().filter(|i| i.is_done()).count();
    (done, of_it.count())
}

/// A project's open issues in the order its list has them.
fn in_order(project: &RoadProject) -> Vec<&RoadIssue> {
    let mut open: Vec<&RoadIssue> = project.open.iter().collect();
    open.sort_by_cached_key(|i| urgency_order(&i.kind, &i.state, i.priority, &i.updated_at));
    open
}

/// A row of the issues on the right of the roadmap: a group's heading, or an
/// issue, by its place, and whether it is marked.
enum Entry {
    Heading {
        name: String,
        count: usize,
        /// The first of its issues, when it is folded to this row.
        folded: Option<usize>,
    },
    Issue {
        at: usize,
        issue: RoadIssue,
        is_marked: bool,
        work: Option<Work>,
    },
}

/// `issues` under their headings.
fn entries(issues: &[&RoadIssue]) -> Vec<Entry> {
    let heading = |i: &RoadIssue| progress(&i.kind, &i.state).1;
    let mut entries = Vec::new();
    for (at, issue) in issues.iter().enumerate() {
        if at == 0 || heading(issues[at - 1]) != heading(issue) {
            entries.push(Entry::Heading {
                name: heading(issue).to_string(),
                count: issues
                    .iter()
                    .filter(|i| heading(i) == heading(issue))
                    .count(),
                folded: None,
            });
        }
        entries.push(Entry::Issue {
            at,
            issue: (*issue).clone(),
            is_marked: false,
            work: None,
        });
    }
    entries
}

/// What a person of the sprint is on: the issue they changed last of those in
/// progress, and what is to say of the rest.
fn on_now<'a>(
    person: &Person<'a>,
    now: i64,
    p: &Palette,
) -> (Option<&'a RoadIssue>, String, Color) {
    let begun = person.issues.iter().copied().filter(|i| i.is_started());
    let others = begun.clone().count().saturating_sub(1);
    let Some(on) = begun.max_by(|a, b| a.updated_at.cmp(&b.updated_at)) else {
        return match person.issues.iter().filter(|i| !i.is_done()).count() {
            0 => (None, "all done".into(), p.success),
            left if person.name.is_none() => (None, format!("{left} to give out"), p.warning),
            left => (None, format!("nothing begun, {left} to do"), p.warning),
        };
    };
    let quiet = day(&on.updated_at).map_or(0, |at| now - at);
    let (note, color) = if quiet >= QUIET {
        (format!("no change in {quiet} days"), p.danger)
    } else if others > 0 {
        (format!("+ {others} more in progress"), p.muted)
    } else {
        (String::new(), p.muted)
    };
    (Some(on), note, color)
}

/// The priority of an issue that cannot wait, in a word.
fn urgency(issue: &RoadIssue) -> &'static str {
    match issue.priority {
        1 => "urgent",
        2 => "high",
        _ => "",
    }
}

/// The day a project is due, or nothing for one with none.
fn due_date(project: &RoadProject, now: i64) -> String {
    let due = project.target.as_deref().and_then(day);
    due.map_or(String::new(), |due| said(due, now))
}

/// How much of a project is left.
fn left(project: &RoadProject) -> String {
    match project.total - project.done {
        _ if project.total == 0 => "no issues".into(),
        0 => format!("{} done", project.done),
        left => format!("{left} left"),
    }
}

/// How wide the names, due dates and what is left of `projects` are.
fn columns(projects: &[&RoadProject], now: i64) -> [usize; 3] {
    let widest = |text: &dyn Fn(&RoadProject) -> String| {
        let widths = projects.iter().map(|project| width(&text(project)));
        widths.max().unwrap_or(0)
    };
    [
        widest(&|project| project.name.clone()),
        widest(&|project| due_date(project, now)),
        widest(&left),
    ]
}

fn block(title: Line<'static>, has_keys: bool, p: &Palette) -> Block<'static> {
    Block::bordered()
        .border_style(fg(if has_keys { p.success } else { p.border }))
        .title_style(Style::new().add_modifier(Modifier::BOLD))
        .title(title)
        .padding(Padding::horizontal(1))
}

fn say(frame: &mut Frame, area: Rect, said: String, color: Color) {
    let said = Paragraph::new(Line::styled(said, fg(color))).wrap(Wrap { trim: false });
    frame.render_widget(said, area);
}

impl Screen {
    pub(crate) fn road(&self) -> Option<&Road> {
        self.roads.get(&self.source)
    }

    fn roadmap(&self) -> Option<&Roadmap> {
        self.road()?.read.as_ref()
    }

    /// The source on screen may have projects to show: it has not said it
    /// has none.
    pub(crate) fn has_roadmap(&self) -> bool {
        !self.is_without_source
            && !self.backends.is_empty()
            && self.road().is_none_or(|road| !road.is_none)
    }

    /// Opens on the roadmap, wherever the source has one.
    pub fn show_roadmap(&mut self) {
        self.is_at_roadmap = true;
    }

    /// The roadmap is on screen: asked for, the source has one, and neither
    /// an issue opened from outside nor a choice from the list covers it.
    pub fn is_roadmap(&self) -> bool {
        self.is_at_roadmap
            && self.has_roadmap()
            && self.focus == Focus::List
            && self.choosing.is_none()
            && self.search.is_none()
            && self.panel.is_none()
            && self.form.is_none()
            && self.compose.is_none()
    }

    /// Reads the roadmap once it is wanted, and again when it grows old.
    /// Returns whether it was asked for.
    pub(crate) fn want_roadmap(&mut self) -> bool {
        if !self.is_at_roadmap && !self.is_panels || !self.has_roadmap() {
            return false;
        }
        let source = self.source;
        let road = self.roads.entry(source).or_default();
        if road.is_reading || road.asked_at.is_some_and(|at| at.elapsed() < STALE) {
            return false;
        }
        road.is_reading = true;
        road.asked_at = Some(Instant::now());
        self.worker.send(Request::Roadmap { source });
        true
    }

    /// What a read of a source's roadmap found; a failed one keeps what was
    /// read before, with why it is old.
    pub(crate) fn take_roadmap(&mut self, source: usize, result: Result<Option<Roadmap>, String>) {
        let on = self.project_on().map(|project| project.id.clone());
        let road = self.roads.entry(source).or_default();
        road.is_reading = false;
        match result {
            Ok(Some(read)) => {
                road.read = Some(read);
                road.error = None;
                // The projects take that panel's place.
                if source == self.source && self.focus == Focus::Side {
                    self.focus = Focus::List;
                }
            }
            Ok(None) => road.is_none = true,
            Err(why) => road.error = Some(why),
        }
        // The cursor stays on its project, wherever that is now.
        let projects = self.road_projects();
        self.road_at = on
            .and_then(|id| projects.iter().position(|p| p.id == id))
            .unwrap_or(self.road_at.min(projects.len().saturating_sub(1)));
        self.person_at = self
            .person_at
            .min(self.rows(Panel::Sprint).saturating_sub(1));
    }

    /// Has the roadmap of `source` read again, after a change to its issues.
    pub(crate) fn outdate_roadmap(&mut self, source: usize) {
        if let Some(road) = self.roads.get_mut(&source) {
            road.asked_at = None;
        }
    }

    fn me(&self) -> Option<&str> {
        let team = self.teams.get(&self.source)?;
        team.me.as_ref().map(|me| me.name.as_str())
    }

    /// The projects as [1] lists them: by their status, those with every
    /// issue done last, then those due first, those with the most of the
    /// sprint, and by name.
    fn road_projects(&self) -> Vec<&RoadProject> {
        let Some(read) = self.roadmap() else {
            return Vec::new();
        };
        let sprint = read.sprint.as_ref();
        let shown = read.projects.iter().filter(|p| self.is_shown(p));
        let mut projects: Vec<&RoadProject> = shown.collect();
        projects.sort_by_cached_key(|project| {
            let due = project.target.as_deref().and_then(day);
            (
                project.status_at,
                is_finished(project),
                due.unwrap_or(i64::MAX),
                std::cmp::Reverse(part(project, sprint).1),
                project.name.to_lowercase(),
            )
        });
        projects
    }

    /// The project under the cursor of [1].
    fn project_on(&self) -> Option<&RoadProject> {
        self.road_projects().get(self.road_at).copied()
    }

    fn rows(&self, panel: Panel) -> usize {
        match panel {
            Panel::Projects => self.road_projects().len(),
            Panel::Sprint => self
                .roadmap()
                .and_then(|r| r.sprint.as_ref())
                .map_or(0, |sprint| 1 + people(sprint, self.me()).len()),
        }
    }

    fn cursor_of(&mut self, panel: Panel) -> &mut usize {
        match panel {
            Panel::Projects => &mut self.road_at,
            Panel::Sprint => &mut self.person_at,
        }
    }

    /// Moves the cursor `by` rows: a row at a time it goes on into the other
    /// panel, further it stays within its own.
    pub(crate) fn move_on_roadmap(&mut self, by: isize) {
        let last = self.rows(self.road_panel).saturating_sub(1);
        let at = *self.cursor_of(self.road_panel);
        let to = at.saturating_add_signed(by).min(last);
        *self.cursor_of(self.road_panel) = to;
        if to != at {
            return;
        }
        match (self.road_panel, by) {
            (Panel::Projects, 1) if self.rows(Panel::Sprint) > 0 => {
                self.road_panel = Panel::Sprint;
                self.person_at = 0;
            }
            (Panel::Sprint, -1) => {
                self.road_panel = Panel::Projects;
                self.road_at = self.rows(Panel::Projects).saturating_sub(1);
            }
            _ => {}
        }
    }

    /// Lists the issues `filters` asks for, nothing of the last list left
    /// under its name.
    fn list_only(&mut self, filters: Filters, group: Group) {
        self.is_at_roadmap = false;
        self.filters = filters;
        self.group = group;
        self.view = None;
        self.marked.clear();
        self.all.clear();
        self.issues.clear();
        self.selected = 0;
        self.scroll = 0;
        self.focus = Focus::List;
        self.load();
    }

    fn list_project(&mut self, project: &RoadProject) {
        let filters = Filters {
            project: Some(project.name.clone()),
            project_id: Some(project.id.clone()),
            ..Filters::default()
        };
        // Back on the list it left, as it left it.
        if self.filters == filters && !self.issues.is_empty() {
            self.is_at_roadmap = false;
            return self.open();
        }
        self.list_only(filters, Group::Progress);
    }

    /// Lists the sprint's issues, done ones too, or only those of a person.
    fn list_sprint(&mut self, assignee: Option<String>) {
        let filters = Filters {
            assignee,
            state: Some(ANY_STATE.to_string()),
            cycle: Some("current".into()),
            ..Filters::default()
        };
        self.list_only(filters, Group::Progress);
    }

    /// Enter on the roadmap: a project's issues, the sprint's, or a person's
    /// part of it.
    fn open_on_roadmap(&mut self) {
        match self.road_panel {
            Panel::Projects => {
                if let Some(project) = self.project_on().cloned() {
                    self.list_project(&project);
                }
            }
            Panel::Sprint => {
                let Some(sprint) = self.roadmap().and_then(|r| r.sprint.as_ref()) else {
                    return;
                };
                let name = self.person_at.checked_sub(1).and_then(|at| {
                    let person = people(sprint, self.me()).into_iter().nth(at)?;
                    Some(person.name.unwrap_or(UNASSIGNED).to_string())
                });
                self.list_sprint(name);
            }
        }
    }

    /// Opens the search over every open issue.
    fn find(&mut self) {
        self.list_only(Filters::default(), Group::Progress);
        self.search = Some(String::new());
    }

    /// The keys on the roadmap.
    pub(crate) fn on_roadmap(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Esc | KeyCode::Tab => return Action::Back,
            KeyCode::Down | KeyCode::Char('j') => self.move_on_roadmap(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_on_roadmap(-1),
            KeyCode::Home | KeyCode::Char('g') => self.move_on_roadmap(isize::MIN),
            KeyCode::End | KeyCode::Char('G') => self.move_on_roadmap(isize::MAX),
            KeyCode::Char('1') => self.road_panel = Panel::Projects,
            KeyCode::Char('3') if self.rows(Panel::Sprint) > 0 => {
                self.road_panel = Panel::Sprint;
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('2') => self.open_on_roadmap(),
            _ => match self.keys.command(&key) {
                Some(Command::Status) if self.road_panel == Panel::Projects => {
                    self.open_project_picker(Edit::Status);
                }
                Some(Command::Assignee) if self.road_panel == Panel::Projects => {
                    self.open_project_picker(Edit::Lead);
                }
                Some(Command::Mine) if self.road_panel == Panel::Projects => {
                    self.toggle_all_projects();
                }
                Some(Command::Mine) => self.show_side(0),
                Some(Command::Filter) => {
                    self.find();
                }
                Some(Command::Reload) => self.reload(),
                Some(Command::Source) => self.next_source(),
                Some(Command::NextTab) => {
                    self.step_source(1);
                }
                Some(Command::PrevTab) => {
                    self.step_source(-1);
                }
                Some(Command::Ask) => return Action::Ask("the roadmap".into()),
                command @ Some(Command::Quit | Command::Help | Command::New) => {
                    return self.on_issue(command);
                }
                _ => {}
            },
        }
        Action::None
    }

    /// Opens a picker of what `edit` can give the project under the cursor,
    /// on what it has now: its status, or who leads it.
    fn open_project_picker(&mut self, edit: Edit) {
        let Some(project) = self.project_on() else {
            return;
        };
        let (id, name) = (project.id.clone(), project.name.clone());
        let (choices, current) = match edit {
            Edit::Status => {
                let statuses = self.roadmap().map_or(&[][..], |r| &r.statuses);
                let choices = statuses
                    .iter()
                    .map(|status| Choice {
                        id: Some(status.id.clone()),
                        name: status.name.clone(),
                    })
                    .collect::<Vec<_>>();
                (choices, project.status_id.clone())
            }
            Edit::Lead => {
                let current = project.lead_id.clone();
                let Some(team) = self.teams.get(&self.source).cloned() else {
                    self.message = Some(format!(
                        "reading {}'s members; try again in a moment",
                        self.source_name()
                    ));
                    self.worker.send(Request::Team {
                        source: self.source,
                    });
                    return;
                };
                // You first, then no one, then everyone else by name.
                let me = team.me.as_ref();
                let mut choices: Vec<Choice> = me
                    .map(|me| Choice {
                        id: Some(me.id.clone()),
                        name: format!("{} (you)", me.name),
                    })
                    .into_iter()
                    .collect();
                choices.push(Choice {
                    id: None,
                    name: "no lead".into(),
                });
                let others = team
                    .members
                    .iter()
                    .filter(|m| me.is_none_or(|me| m.id != me.id));
                choices.extend(others.map(|m| Choice {
                    id: Some(m.id.clone()),
                    name: m.name.clone(),
                }));
                (choices, current)
            }
        };
        if choices.is_empty() {
            self.message = Some("this source cannot change a project's status".into());
            return;
        }
        let title = format!("{} of {name}", edit.noun());
        self.picker = Some(Picker::of(&title, choices, current));
        self.editing = Some((edit, id));
    }

    /// Gives project `id` what `chosen` is for `edit`: on screen at once,
    /// the cursor staying on it wherever it goes, and in Linear, which is
    /// read again once it answers.
    pub(crate) fn change_project(&mut self, edit: Edit, id: &str, chosen: Choice) {
        let source = self.source;
        let Some(read) = self.roads.get_mut(&source).and_then(|r| r.read.as_mut()) else {
            return;
        };
        let status = match edit {
            Edit::Status => {
                let found = read
                    .statuses
                    .iter()
                    .find(|s| Some(&s.id) == chosen.id.as_ref());
                let Some(status) = found.cloned() else {
                    return;
                };
                Some(status)
            }
            Edit::Lead => None,
        };
        let Some(project) = read.projects.iter_mut().find(|p| p.id == id) else {
            return;
        };
        let change = match status {
            Some(to) if project.status_id.as_ref() != Some(&to.id) => {
                project.status = to.name.clone();
                project.status_id = Some(to.id.clone());
                project.status_at = to.at;
                self.message = Some(format!("{} moved to {}", project.name, to.name));
                ProjectChange {
                    status_id: Some(to.id),
                    ..ProjectChange::default()
                }
            }
            None if project.lead_id != chosen.id => {
                let lead = chosen
                    .id
                    .as_ref()
                    .map(|_| chosen.name.trim_end_matches(" (you)").to_string());
                self.message = Some(match &lead {
                    Some(lead) => format!("{} is now led by {lead}", project.name),
                    None => format!("{} has no lead now", project.name),
                });
                project.lead = lead;
                project.lead_id = chosen.id.clone();
                ProjectChange {
                    lead_id: Some(chosen.id),
                    ..ProjectChange::default()
                }
            }
            _ => return,
        };
        let projects = self.road_projects();
        self.road_at = projects
            .iter()
            .position(|p| p.id == id)
            .unwrap_or(self.road_at.min(projects.len().saturating_sub(1)));
        self.worker.send(Request::UpdateProject {
            source,
            project: id.to_string(),
            change,
        });
    }

    /// Your id in the source, once its team is read.
    fn my_id(&self) -> Option<&str> {
        let team = self.teams.get(&self.source)?;
        team.me.as_ref().map(|me| me.id.as_str())
    }

    /// `project` shows in [1] as it is now: every one does, or it is yours
    /// or has no lead. Until you are known, every one does.
    fn is_shown(&self, project: &RoadProject) -> bool {
        let Some(me) = self.my_id().filter(|_| !self.is_all_projects) else {
            return true;
        };
        project.lead_id.as_deref().is_none_or(|lead| lead == me)
    }

    /// Lists every project in [1], or yours and those with no lead again,
    /// the cursor staying on its project when it still shows.
    fn toggle_all_projects(&mut self) {
        let on = self.project_on().map(|project| project.id.clone());
        self.is_all_projects = !self.is_all_projects;
        let projects = self.road_projects();
        self.road_at = on
            .and_then(|id| projects.iter().position(|p| p.id == id))
            .unwrap_or(0);
    }

    /// The projects and the sprint stay beside what is listed or read.
    pub fn is_beside_roadmap(&self) -> bool {
        self.is_panels && self.roadmap().is_some()
    }

    /// Gives the keys back to [1] or [3] of the roadmap, from the list or an
    /// issue beside them.
    pub(crate) fn return_to(&mut self, panel: Panel) {
        self.trail.clear();
        self.is_from_outside = false;
        self.is_from_roadmap = false;
        self.target = None;
        self.scroll = 0;
        self.focus = Focus::List;
        self.is_at_roadmap = true;
        self.road_panel = panel;
    }

    /// The project whose issues are listed.
    pub(crate) fn listed_project(&self) -> Option<&RoadProject> {
        let id = self.filters.project_id.as_ref()?;
        self.roadmap()?.projects.iter().find(|p| p.id == *id)
    }

    /// The list shows on the right of the roadmap as a project's issues do,
    /// rather than in columns: grouped some other way, or found by subject,
    /// it says more than they have room for.
    pub(crate) fn is_grouped_beside(&self) -> bool {
        self.is_beside_roadmap()
            && self.group == Group::Progress
            && self.related.is_none()
            && self.choosing.is_none()
    }

    /// The type of the status of issue `id`, as the roadmap read it.
    pub(crate) fn road_kind(&self, id: &str) -> Option<String> {
        let read = self.roadmap()?;
        let of_projects = read.projects.iter().flat_map(|p| &p.open);
        let of_sprint = read.sprint.iter().flat_map(|s| &s.issues);
        let issue = of_projects.chain(of_sprint).find(|i| i.id == id)?;
        Some(issue.kind.clone())
    }

    /// The project marked in [1]: the one under the cursor, or listed.
    fn marked_project(&self) -> Option<usize> {
        if self.is_at_roadmap {
            return Some(self.road_at);
        }
        let id = self.filters.project_id.as_ref()?;
        self.road_projects().iter().position(|p| p.id == *id)
    }

    /// The row of the panel beside the list whose issues are listed, None
    /// for a list it has no row for.
    fn listed_side(&self) -> Option<usize> {
        let f = &self.filters;
        let is_narrower = f.project_id.is_some() || f.project.is_some();
        if is_narrower || f.cycle.is_some() || f.assignee.is_some() {
            return None;
        }
        Some(usize::from(!f.mine))
    }

    /// Puts the cursor of the panel beside the list on what is listed.
    pub(crate) fn point_side(&mut self) {
        if let Some(at) = self.listed_side() {
            self.side_at = at;
        }
    }

    /// Lists your open issues, row 0 of the panel beside the list, or
    /// everyone's, row 1.
    fn show_side(&mut self, at: usize) {
        self.side_at = at;
        let filters = Filters {
            mine: at == 0,
            ..Filters::default()
        };
        self.list_only(filters, Group::Status);
    }

    /// The keys of the panel beside the list: j and k move its cursor,
    /// Enter lists what it is on, and Esc goes back to the roadmap.
    pub(crate) fn on_side(&mut self, key: KeyEvent) -> Action {
        let last = SIDES.len() - 1;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.side_at = (self.side_at + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.side_at = self.side_at.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.side_at = 0,
            KeyCode::End | KeyCode::Char('G') => self.side_at = last,
            KeyCode::Enter | KeyCode::Right => self.show_side(self.side_at),
            KeyCode::Char('1') => self.focus = Focus::List,
            KeyCode::Esc => {
                self.focus = Focus::List;
                return self.leave_list();
            }
            KeyCode::Tab => return Action::Back,
            _ => {
                if let command @ Some(Command::Quit | Command::Help | Command::Ask) =
                    self.keys.command(&key)
                {
                    return self.on_issue(command);
                }
            }
        }
        Action::None
    }

    /// Esc on the list: back to the roadmap, or the program's own screen for
    /// a source with none.
    pub(crate) fn leave_list(&mut self) -> Action {
        // One never asked for is a screen that opens on its list.
        if !self.has_roadmap() || self.road().is_none() {
            return Action::Back;
        }
        self.is_at_roadmap = true;
        Action::None
    }

    /// A click on the roadmap or the panel beside the list opens what it is
    /// on, and one on a listed issue puts the cursor there first; whether it
    /// was on anything.
    pub(crate) fn click(&mut self, at: ratatui::layout::Position) -> bool {
        let hit = self
            .road_hits
            .borrow()
            .iter()
            .find(|(area, _)| area.contains(at))
            .map(|(_, hit)| *hit);
        match hit {
            None => return false,
            Some(Hit::Side(at)) => self.show_side(at),
            // The one under the cursor already is opened.
            Some(Hit::Listed(at)) if self.is_folded(at) => {
                self.selected = at;
                self.toggle_fold();
            }
            Some(Hit::Listed(at)) if at == self.selected && self.focus == Focus::List => {
                self.read();
            }
            Some(Hit::Listed(at)) => {
                self.focus = Focus::List;
                self.selected = at;
            }
            Some(Hit::Project(at)) => self.open_at(Panel::Projects, at),
            Some(Hit::Issue(at)) => {
                let issues = self.project_on().map(in_order).unwrap_or_default();
                let issue = issues.get(at).map(|issue| issue.id.clone());
                if let Some(id) = issue {
                    self.show_issue(&id);
                    self.is_from_outside = false;
                    self.is_from_roadmap = true;
                }
            }
            Some(Hit::Sprint(at)) => self.open_at(Panel::Sprint, at),
        }
        true
    }

    fn open_at(&mut self, panel: Panel, at: usize) {
        self.return_to(panel);
        *self.cursor_of(panel) = at;
        self.open_on_roadmap();
    }

    /// Draws `rows` in `area`, scrolled to keep `cursor` in view, and notes
    /// where each landed for a click.
    fn draw_rows(
        &self,
        frame: &mut Frame,
        area: Rect,
        rows: Vec<Line<'static>>,
        cursor: Option<usize>,
        p: &Palette,
        hit: impl Fn(usize) -> Hit,
    ) {
        let count = rows.len();
        let mut state = ListState::default().with_selected(cursor);
        let list = List::new(rows.into_iter().map(ListItem::new))
            .highlight_style(p.cursor)
            .highlight_symbol("› ")
            .highlight_spacing(HighlightSpacing::Always);
        frame.render_stateful_widget(list, area, &mut state);
        let mut hits = self.road_hits.borrow_mut();
        for (y, at) in (area.y..area.bottom()).zip(state.offset()..count) {
            hits.push((Rect::new(area.x, y, area.width, 1), hit(at)));
        }
    }

    /// The projects and the sprint in `area`, with the open issues of the
    /// project under the cursor beside them where there is room.
    pub fn draw_roadmap(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        if area.width >= BESIDE
            && let Some(project) = self.project_on()
        {
            let details = self.draw_beside(frame, area, p);
            let name = width(&project.name).min(usize::from(details.width).saturating_sub(8));
            let title = format!(" [2] {} ", cell(&project.name, name));
            let block = block(Line::from(title), false, p);
            let body = block.inner(details);
            let entries = entries(&in_order(project));
            self.draw_entries(
                frame,
                body,
                p,
                (self.project_head(project, p), entries),
                None,
            );
            frame.render_widget(block, details);
            return;
        }
        self.road_hits.borrow_mut().clear();
        let [projects, sprint] = self.above_sprint(area);
        self.draw_projects(frame, projects, p);
        self.draw_sprint(frame, sprint, p);
    }

    /// `area` over the sprint, and the sprint's part of it: everyone where it
    /// can, in no more than a third of the screen.
    fn above_sprint(&self, area: Rect) -> [Rect; 2] {
        let rows = self.rows(Panel::Sprint).max(1) + 2;
        let height = u16::try_from(rows).unwrap_or(u16::MAX).min(area.height / 3);
        Layout::vertical([Constraint::Fill(1), Constraint::Length(height)]).areas(area)
    }

    /// The projects down the left of `area` and the sprint across its bottom,
    /// and what they leave for the issues. An issue being read or written has
    /// the sprint's rows too.
    pub fn draw_beside(&self, frame: &mut Frame, area: Rect, p: &Palette) -> Rect {
        self.road_hits.borrow_mut().clear();
        let top = if self.is_reading() || self.is_writing() {
            area
        } else {
            let [top, sprint] = self.above_sprint(area);
            self.draw_sprint(frame, sprint, p);
            top
        };
        let width = self.list_width((self.today)()).min(area.width * 2 / 5);
        let [projects, rest] =
            Layout::horizontal([Constraint::Length(width), Constraint::Fill(1)]).areas(top);
        self.draw_projects(frame, projects, p);
        rest
    }

    /// The list on the right of the roadmap, as a project's issues show there,
    /// with the cursor.
    pub(crate) fn draw_grouped(&self, frame: &mut Frame, area: Rect, p: &Palette, host: &dyn Host) {
        self.list_below.set(0);
        let area = Block::new().padding(Padding::horizontal(1)).inner(area);
        let project = self.listed_project();
        // What else narrows a project's issues is said, and what narrows any
        // other list.
        let plain = project.map(|project| Filters {
            project: Some(project.name.clone()),
            project_id: Some(project.id.clone()),
            ..Filters::default()
        });
        let is_plain = plain.is_some_and(|plain| plain == self.filters) && self.search.is_none();
        let (area, head) = match project.filter(|_| is_plain) {
            Some(project) => (area, self.project_head(project, p)),
            None => {
                let [bar, rest] =
                    Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
                self.draw_bar(frame, bar, p);
                (rest, Vec::new())
            }
        };
        if !self.issues.is_empty() {
            let mut listed = Vec::new();
            for (at, issue) in self.issues.iter().enumerate() {
                let is_folded = self.is_folded(at);
                if let Some(name) = self.heading(at) {
                    let of_it = |n: &usize| self.group_of(*n).as_ref() == Some(&name);
                    listed.push(Entry::Heading {
                        count: (at..self.issues.len()).take_while(of_it).count(),
                        folded: is_folded.then_some(at),
                        name,
                    });
                }
                if is_folded {
                    continue;
                }
                listed.push(Entry::Issue {
                    at,
                    issue: RoadIssue {
                        id: issue.id.clone(),
                        title: issue.title.clone(),
                        state: issue.state.clone(),
                        kind: self.kind_of(issue),
                        priority: issue.priority,
                        assignee: issue.assignee.clone(),
                        ..RoadIssue::default()
                    },
                    is_marked: self.marked.contains(&issue.id),
                    work: host.work_on(&issue.id),
                });
            }
            return self.draw_entries(frame, area, p, (head, listed), Some(self.selected));
        }
        let (said, color) = match (&self.error, self.is_loading, project) {
            (Some(why), ..) => (why.clone(), p.danger),
            // Until its list is read, those the roadmap knows of show.
            (None, true, Some(project)) if is_plain => {
                let listed = entries(&in_order(project));
                return self.draw_entries(frame, area, p, (head, listed), Some(self.selected));
            }
            (None, true, _) => ("reading issues...".to_string(), p.muted),
            // The head says there are none.
            (None, false, _) if is_plain => (String::new(), p.muted),
            (None, false, _) => ("no issues match".to_string(), p.muted),
        };
        let count = u16::try_from(head.len()).unwrap_or(0);
        let [top, rest] =
            Layout::vertical([Constraint::Length(count), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        say(frame, rest, said, color);
    }

    /// How many rows of the list beside the roadmap did not fit under it,
    /// for the bottom of its box.
    pub fn list_scrolled(&self, p: &Palette) -> Option<Line<'static>> {
        let below = self.list_below.get();
        (self.is_grouped_beside() && below > 0)
            .then(|| Line::styled(format!(" {below} more below "), fg(p.muted)).right_aligned())
    }

    /// The columns [1] takes to say every project whole.
    fn list_width(&self, now: i64) -> u16 {
        let projects = self.road_projects();
        let [names, dues, lefts] = columns(&projects, now);
        let leads = self.lead_room(&projects);
        // The gaps between them, the cursor's mark, and the border's room.
        u16::try_from(names + dues + lefts + leads + 4 + 2 + 4).unwrap_or(u16::MAX)
    }

    /// Who leads `project`, as a row has room for; empty for none.
    fn lead(&self, project: &RoadProject) -> String {
        self.short(project.lead.as_deref())
    }

    /// The columns the leads of `projects` take, with the gap before them;
    /// none when no project has one.
    fn lead_room(&self, projects: &[&RoadProject]) -> usize {
        let widest = projects.iter().map(|p| width(&self.lead(p))).max();
        match widest.unwrap_or(0) {
            0 => 0,
            room => room + 2,
        }
    }

    fn draw_projects(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        let now = (self.today)();
        let projects = self.road_projects();
        let marked = self.marked_project();
        let has_keys = self.is_roadmap() && self.road_panel == Panel::Projects;
        let road = self.road();
        let mut title = vec![Span::raw(" [1] Projects ")];
        for (at, name) in self.source_names().enumerate() {
            if self.source_count() > 1 {
                let style = if at == self.source {
                    p.cursor.fg(p.text).add_modifier(Modifier::BOLD)
                } else {
                    fg(p.muted)
                };
                title.push(Span::styled(format!(" {name} "), style));
            }
        }
        title.extend(self.view_tabs(p));
        if road.is_some_and(|r| r.is_reading && r.read.is_some()) {
            title.push(Span::styled(" reading... ", fg(p.info)));
        }
        let mut block = block(Line::from(title), has_keys, p);
        let body = block.inner(area);
        let error = road.and_then(|r| r.error.as_deref());
        if projects.is_empty() {
            frame.render_widget(block, area);
            let (said, color) = match error {
                _ if self.roadmap().is_some_and(|r| !r.projects.is_empty()) => {
                    let all = self.keys.says(Command::Mine, "shows every one");
                    let all = all.map_or(String::new(), |says| format!("; {says}"));
                    (format!("none you lead or with no lead{all}"), p.muted)
                }
                _ if self.roadmap().is_some() => (
                    "no projects under way or to come: add one in Linear".into(),
                    p.muted,
                ),
                Some(why) => {
                    let again = self
                        .keys
                        .says(Command::Reload, "reads it again")
                        .map_or(String::new(), |says| format!("; {says}"));
                    (format!("{why}{again}"), p.danger)
                }
                None => ("reading the roadmap...".into(), p.muted),
            };
            return say(frame, body, said, color);
        }
        let old = u16::from(error.is_some());
        let [old_area, body] =
            Layout::vertical([Constraint::Length(old), Constraint::Fill(1)]).areas(body);
        // Each status's heading, then its projects, by their place.
        let [_, due_room, left_room] = columns(&projects, now);
        let lead_room = self.lead_room(&projects);
        let room = usize::from(body.width).saturating_sub(2);
        let name_room = room.saturating_sub(due_room + left_room + lead_room + 4);
        let mut rows: Vec<(Option<usize>, Line)> = Vec::new();
        for (at, project) in projects.iter().enumerate() {
            let is_with = |other: &&&RoadProject| other.status_at == project.status_at;
            if at == 0 || !is_with(&&projects[at - 1]) {
                let count = projects.iter().filter(is_with).count();
                // Those under way stand out.
                let color = if project.status_at.0 == 0 {
                    p.text
                } else {
                    p.muted
                };
                let title = if project.status.is_empty() {
                    "No status".to_string()
                } else {
                    project.status.clone()
                };
                let title = Span::styled(title, fg(color).add_modifier(Modifier::BOLD));
                let count = Span::styled(format!("  {count}"), fg(p.muted));
                rows.push((None, Line::from(vec![title, count])));
            }
            let due_color = match project.target.as_deref().and_then(day) {
                Some(due) if is_finished(project) || due - now > SOON => p.muted,
                Some(due) if due < now => p.danger,
                Some(_) => p.warning,
                None => p.muted,
            };
            let mut spans = vec![
                Span::raw(format!("  {}  ", cell(&project.name, name_room))),
                Span::styled(cell(&due_date(project, now), due_room), fg(due_color)),
                Span::styled(format!("  {:>left_room$}", left(project)), fg(p.muted)),
            ];
            if lead_room > 0 {
                let lead = cell(&self.lead(project), lead_room - 2);
                spans.push(Span::styled(format!("  {lead}"), fg(p.text)));
            }
            let line = Line::from(spans);
            rows.push((Some(at), line));
        }
        let on = rows
            .iter()
            .position(|(at, _)| at.is_some() && *at == marked);
        // Its own offset, so the heading over the first project shows, and
        // what is under the last one drawn is said on the border.
        let height = usize::from(body.height);
        let on = on.unwrap_or(0);
        let top = (on + 1).saturating_sub(height);
        let below = rows[(top + height).min(rows.len())..]
            .iter()
            .filter(|(at, _)| at.is_some())
            .count();
        if below > 0 {
            let said = format!(" {below} more below ");
            block = block.title_bottom(Line::styled(said, fg(p.muted)).right_aligned());
        }
        frame.render_widget(block, area);
        if let Some(why) = error {
            say(frame, old_area, format!("as last read: {why}"), p.danger);
        }
        let mut hits = self.road_hits.borrow_mut();
        for (y, (at, mut line)) in (body.y..body.bottom()).zip(rows.into_iter().skip(top)) {
            let area = Rect::new(body.x, y, body.width, 1);
            if let Some(at) = at {
                hits.push((area, Hit::Project(at)));
            }
            // Its mark stays while another panel has the keys: its issues show.
            if at.is_some() && at == marked {
                line.spans[0] = Span::raw(line.spans[0].content.replacen("  ", "› ", 1));
                line = line.style(if has_keys {
                    p.cursor
                } else {
                    Style::new().add_modifier(Modifier::BOLD)
                });
            }
            frame.render_widget(Paragraph::new(line), area);
        }
    }

    /// [1]'s tabs: yours and those with no lead, and all, each counted, the
    /// one shown in the cursor's grey. None until you are known.
    fn view_tabs(&self, p: &Palette) -> Vec<Span<'static>> {
        let (Some(me), Some(read)) = (self.my_id(), self.roadmap()) else {
            return Vec::new();
        };
        let mine = read
            .projects
            .iter()
            .filter(|p| p.lead_id.as_deref().is_none_or(|lead| lead == me))
            .count();
        let tab = |name: &str, count: usize, is_shown: bool| {
            let style = if is_shown {
                p.cursor.fg(p.text).add_modifier(Modifier::BOLD)
            } else {
                fg(p.muted)
            };
            Span::styled(format!(" {name} {count} "), style)
        };
        vec![
            Span::styled(" │", fg(p.border)),
            tab("Mine", mine, !self.is_all_projects),
            tab("All", read.projects.len(), self.is_all_projects),
        ]
    }

    /// When a project is due, what is left, and who has it.
    fn project_head(&self, project: &RoadProject, p: &Palette) -> Vec<Line<'static>> {
        let now = (self.today)();
        let sprint = self.roadmap().and_then(|r| r.sprint.as_ref());
        let mut head = Vec::new();
        let (due, color) = due_said(project, now, p);
        let mut first = vec![Span::styled(due, fg(color))];
        if project.total == 0 {
            first.push(Span::styled("  no issues yet", fg(p.muted)));
        } else if !project.open.is_empty() {
            let said = format!("  {} of {} left", project.open.len(), project.total);
            first.push(Span::raw(said));
        }
        if let (done, total @ 1..) = part(project, sprint) {
            let said = format!("  {done} of {total} done this sprint");
            first.push(Span::styled(said, fg(p.muted)));
        }
        head.push(Line::from(first));
        let who = self.who_has(project);
        if !who.is_empty() {
            head.push(Line::styled(who, fg(p.muted)));
        }
        head
    }

    /// `head`, then `entries`: from the first, saying how many did not fit,
    /// or with a cursor, on the issue at `selected`, scrolled to keep it in
    /// view.
    fn draw_entries(
        &self,
        frame: &mut Frame,
        body: Rect,
        p: &Palette,
        (head, entries): (Vec<Line<'static>>, Vec<Entry>),
        selected: Option<usize>,
    ) {
        let room = usize::from(body.width);
        let height = usize::from(body.height).saturating_sub(head.len());
        let all = || {
            entries.iter().filter_map(|entry| match entry {
                Entry::Issue { issue, work, .. } => Some((issue, work)),
                Entry::Heading { .. } => None,
            })
        };
        let widest = |text: &dyn Fn(&RoadIssue) -> usize| {
            all().map(|(issue, _)| text(issue)).max().unwrap_or(0)
        };
        let id_room = widest(&|i| width(&i.id));
        let urgency_room = widest(&|i| width(urgency(i)));
        let state_room = widest(&|i| width(&i.state)).min(16);
        let who_room = widest(&|i| width(&self.short(i.assignee.as_deref()))).min(14);
        let work_room = all()
            .filter_map(|(_, work)| Some(work_span(work.as_ref()?, p).width()))
            .max()
            .unwrap_or(0);
        let gap = |room: usize| if room == 0 { 0 } else { room + 2 };
        let fixed =
            2 + id_room + 2 + gap(urgency_room) + state_room + 2 + 2 + who_room + gap(work_room);
        let name_room = room.saturating_sub(fixed);
        let has_marks = !self.marked.is_empty();
        let mut rows: Vec<(Option<usize>, Line)> = Vec::new();
        for entry in entries {
            match entry {
                Entry::Heading {
                    name,
                    count,
                    folded,
                } => {
                    rows.push((None, Line::default()));
                    let mut spans = vec![
                        Span::styled(name, Style::new().add_modifier(Modifier::BOLD)),
                        Span::styled(format!("  {count}"), fg(p.muted)),
                    ];
                    if folded.is_some() {
                        spans.insert(0, Span::styled("▸ ", fg(p.accent)));
                    }
                    rows.push((folded, Line::from(spans)));
                }
                Entry::Issue {
                    at,
                    issue,
                    is_marked,
                    work,
                } => {
                    let mark = if is_marked { "✓ " } else { "  " };
                    let mut spans = vec![
                        Span::styled(mark, fg(p.success).add_modifier(Modifier::BOLD)),
                        Span::styled(format!("{}  ", cell(&issue.id, id_room)), fg(p.info)),
                    ];
                    if urgency_room > 0 {
                        let color = if issue.priority == 1 {
                            p.danger
                        } else {
                            p.warning
                        };
                        let said = format!("{}  ", cell(urgency(&issue), urgency_room));
                        spans.push(Span::styled(said, fg(color)));
                    }
                    spans.push(Span::raw(format!("{}  ", cell(&issue.title, name_room))));
                    let color = match issue.is_started() {
                        true if issue.is_in_review() => p.info,
                        true => p.warning,
                        false => p.muted,
                    };
                    let state = format!("{}  ", cell(&issue.state, state_room));
                    spans.push(Span::styled(state, fg(color)));
                    let who = self.short(issue.assignee.as_deref());
                    spans.push(Span::styled(cell(&who, who_room), fg(p.muted)));
                    if let Some(work) = work {
                        spans.push(Span::raw("  "));
                        spans.push(work_span(&work, p));
                    }
                    rows.push((Some(at), Line::from(spans)));
                }
            }
        }
        let is_issue = |(at, _): &(Option<usize>, Line)| at.is_some();
        // A folded group's row stands for any of its issues.
        let on = selected.and_then(|on| {
            rows.iter()
                .rposition(|(at, _)| at.is_some_and(|at| at <= on))
        });
        let top = on.map_or(0, |on| (on + 1).saturating_sub(height));
        if selected.is_some() {
            let below = rows.iter().skip(top + height).filter(|r| is_issue(r));
            self.list_below.set(below.count());
        } else if rows.len() > height {
            let count = rows.iter().filter(|r| is_issue(r)).count();
            rows.truncate(height.saturating_sub(1));
            // No heading is left with nothing under it.
            while rows.last().is_some_and(|row| !is_issue(row)) {
                rows.pop();
            }
            let shown = rows.iter().filter(|r| is_issue(r)).count();
            let said = format!("  + {} more: Enter goes through them", count - shown);
            rows.push((None, Line::styled(said, fg(p.muted))));
        }
        let mut hits = self.road_hits.borrow_mut();
        let head = head.into_iter().map(|line| (None, line, false));
        let rows = rows
            .into_iter()
            .enumerate()
            .skip(top)
            .map(|(n, (at, line))| (at, line, Some(n) == on));
        for (y, (at, mut line, is_on)) in (body.y..body.bottom()).zip(head.chain(rows)) {
            let area = Rect::new(body.x, y, body.width, 1);
            if let Some(at) = at {
                let is_list = selected.is_some();
                hits.push((
                    area,
                    if is_list {
                        Hit::Listed(at)
                    } else {
                        Hit::Issue(at)
                    },
                ));
            }
            if is_on {
                if !has_marks && line.spans[0].content == "  " {
                    line.spans[0] = Span::raw("› ");
                }
                line = line.style(p.cursor);
            }
            frame.render_widget(Paragraph::new(line), area);
        }
    }

    /// Who has a project's open issues, and how many, the most first, those
    /// on no one last.
    fn who_has(&self, project: &RoadProject) -> String {
        let mut counts: Vec<(Option<&str>, usize)> = Vec::new();
        for issue in &project.open {
            let name = issue.assignee.as_deref();
            match counts.iter_mut().find(|(who, _)| *who == name) {
                Some((_, count)) => *count += 1,
                None => counts.push((name, 1)),
            }
        }
        counts.sort_by_key(|(name, count)| (name.is_none(), std::cmp::Reverse(*count)));
        let said: Vec<String> = counts
            .iter()
            .map(|(name, count)| match name {
                None => format!("{count} on no one"),
                Some(_) => format!("{} {count}", self.short(*name)),
            })
            .collect();
        said.join(", ")
    }

    /// `name` as a row has room for: a first name, or you.
    fn short(&self, name: Option<&str>) -> String {
        match name {
            Some(_) if name == self.me() => "you".into(),
            Some(name) => name.split(' ').next().unwrap_or(name).into(),
            None => String::new(),
        }
    }

    /// How the sprint goes: how many of its issues are done, in review, in
    /// progress and to do, and whether it keeps pace.
    fn sprint_line(&self, sprint: &Sprint, now: i64, p: &Palette) -> Line<'static> {
        let all = sprint.issues.len();
        if all == 0 {
            return Line::styled("no issues in it yet", fg(p.muted));
        }
        let done = sprint.issues.iter().filter(|i| i.is_done()).count();
        let review = sprint.issues.iter().filter(|i| i.is_in_review()).count();
        let going = sprint.issues.iter().filter(|i| i.is_started()).count() - review;
        let mut spans: Vec<Span> = [
            (format!("{done} of {all} done"), p.success),
            (format!("{review} in review"), p.info),
            (format!("{going} in progress"), p.warning),
            (format!("{} to do", all - done - review - going), p.muted),
        ]
        .into_iter()
        .map(|(said, color)| Span::styled(format!("{said}   "), fg(color)))
        .collect();
        if let Some((said, color)) = pace(sprint, now, p) {
            spans.push(Span::styled(said, fg(color).add_modifier(Modifier::BOLD)));
        }
        Line::from(spans)
    }

    fn called(&self, person: &Person) -> String {
        match person.name {
            Some(name) if Some(name) == self.me() => "you".to_string(),
            Some(name) => name.to_string(),
            None => "no one".to_string(),
        }
    }

    /// The sprint: how it goes, then a row for each person.
    fn draw_sprint(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        let now = (self.today)();
        let sprint = self.roadmap().and_then(|r| r.sprint.as_ref());
        let has_keys = self.is_roadmap() && self.road_panel == Panel::Sprint;
        let mut title = vec![Span::raw(" [3] Sprint ")];
        if let Some(sprint) = sprint {
            let name = sprint.name.clone();
            let name = name.unwrap_or_else(|| sprint.number.to_string());
            let mut said = name;
            if let (Some(starts), Some(ends)) = (day(&sprint.starts), day(&sprint.ends)) {
                // Linear ends a sprint at the first moment of the next day.
                let days = (ends - starts).max(1);
                let on = (now - starts + 1).clamp(1, days);
                said = format!(
                    "{said}, day {on} of {days}, ends {}",
                    crate::roadmap::said(ends - 1, now)
                );
            }
            title.push(Span::styled(format!("{said} "), fg(p.muted)));
        }
        let block = block(Line::from(title), has_keys, p);
        let body = block.inner(area);
        frame.render_widget(block, area);
        let Some(sprint) = sprint else {
            if self.roadmap().is_some() {
                say(frame, body, "no sprint under way".into(), p.muted);
            }
            return;
        };
        let room = usize::from(body.width).saturating_sub(2);
        let mut rows = vec![self.sprint_line(sprint, now, p)];
        rows.extend(self.people_rows(&people(sprint, self.me()), now, room, p));
        let cursor = has_keys.then_some(self.person_at);
        self.draw_rows(frame, body, rows, cursor, p, Hit::Sprint);
    }

    /// A row for each person: how much of their part of the sprint is done,
    /// what they are on now, and what stands out.
    fn people_rows(
        &self,
        team: &[Person<'_>],
        now: i64,
        room: usize,
        p: &Palette,
    ) -> Vec<Line<'static>> {
        let widest = |texts: &[String]| texts.iter().map(|t| width(t)).max().unwrap_or(0);
        let names: Vec<String> = team.iter().map(|t| self.called(t)).collect();
        let counts: Vec<String> = team
            .iter()
            .map(|t| {
                let done = t.issues.iter().filter(|i| i.is_done()).count();
                format!("{done} of {} done", t.issues.len())
            })
            .collect();
        let said: Vec<_> = team.iter().map(|t| on_now(t, now, p)).collect();
        let issue =
            |on: &Option<&RoadIssue>| on.map_or(String::new(), |i| format!("{} {}", i.id, i.title));
        let issues: Vec<String> = said.iter().map(|(on, ..)| issue(on)).collect();
        let states: Vec<String> = said
            .iter()
            .map(|(on, ..)| on.map_or(String::new(), |i| i.state.clone()))
            .collect();
        let note_room = said.iter().map(|(_, note, _)| width(note)).max();
        let name_room = widest(&names).min(18);
        let count_room = widest(&counts);
        let state_room = widest(&states).min(16);
        let fixed = name_room + count_room + state_room + note_room.unwrap_or(0) + 12;
        // As wide as the longest, so what follows is beside it.
        let issue_room = widest(&issues)
            .min(ON_WIDTH)
            .min(room.saturating_sub(fixed));
        said.into_iter()
            .enumerate()
            .map(|(at, (on, note, color))| {
                let mut spans = vec![
                    Span::raw(format!("{}   ", cell(&names[at], name_room))),
                    Span::styled(format!("{:>count_room$}   ", counts[at]), fg(p.muted)),
                ];
                // Too narrow for the issue, a row keeps what stands out; with
                // no issue, that comes in its place.
                if let Some(on) = on.filter(|_| issue_room >= 12) {
                    let color = if on.is_in_review() { p.info } else { p.warning };
                    spans.push(Span::raw(format!("{}   ", cell(&issues[at], issue_room))));
                    let state = format!("{}   ", cell(&states[at], state_room));
                    spans.push(Span::styled(state, fg(color)));
                }
                spans.push(Span::styled(note, fg(color)));
                Line::from(spans)
            })
            .collect()
    }

    /// The panel beside the list of a source with no projects: whose issues,
    /// what is listed marked.
    pub fn draw_side(&self, frame: &mut Frame, area: Rect, p: &Palette) {
        self.road_hits.borrow_mut().clear();
        let listed = self.listed_side();
        let rows = SIDES
            .iter()
            .enumerate()
            .map(|(at, name)| {
                if listed == Some(at) {
                    let bold = Style::new().add_modifier(Modifier::BOLD);
                    Line::from(vec![
                        Span::styled("› ", fg(p.accent)),
                        Span::styled(*name, bold),
                    ])
                } else {
                    Line::raw(format!("  {name}"))
                }
            })
            .collect::<Vec<Line>>();
        let area = Block::new().padding(Padding::horizontal(1)).inner(area);
        let has_keys = self.focus == Focus::Side;
        let mut hits = self.road_hits.borrow_mut();
        for (y, (at, mut line)) in (area.y..area.bottom()).zip(rows.into_iter().enumerate()) {
            if has_keys && at == self.side_at {
                line = line.style(p.cursor);
            }
            let area = Rect::new(area.x, y, area.width, 1);
            frame.render_widget(Paragraph::new(line), area);
            hits.push((area, Hit::Side(at)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use linear::{Detail, Issue, ProjectStatus};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::Backend;

    /// The changes made to projects, each with the project's id.
    type Given = Arc<Mutex<Vec<(String, ProjectChange)>>>;

    /// A source with a roadmap, or none; it lists one issue named after what
    /// it was asked for, and keeps each project's status it is given.
    struct Fake(Option<Roadmap>, Given);

    impl Backend for Fake {
        fn name(&self) -> &str {
            "work"
        }

        fn list(&self, filters: &Filters) -> Result<Vec<Issue>, String> {
            Ok(vec![Issue {
                id: "END-1".into(),
                title: crate::line(filters),
                state: "Todo".into(),
                ..Issue::default()
            }])
        }

        fn detail(&self, id: &str) -> Result<Detail, String> {
            Err(format!("no {id}"))
        }

        fn roadmap(&self) -> Result<Option<Roadmap>, String> {
            Ok(self.0.clone())
        }

        fn update_project(&self, project: &str, change: &ProjectChange) -> Result<(), String> {
            self.1
                .lock()
                .unwrap()
                .push((project.to_string(), change.clone()));
            Ok(())
        }
    }

    fn project(name: &str, dates: (Option<&str>, Option<&str>), done: usize) -> RoadProject {
        RoadProject {
            id: format!("id of {name}"),
            name: name.into(),
            start: dates.0.map(str::to_string),
            target: dates.1.map(str::to_string),
            status: "Now".into(),
            status_id: Some("now".into()),
            status_at: (0, 0),
            lead: None,
            lead_id: None,
            done,
            total: 10,
            open: (done..10)
                .map(|n| RoadIssue {
                    id: format!("{}-{n}", name.to_uppercase()),
                    title: format!("{name} step {n}"),
                    state: "Todo".into(),
                    kind: "unstarted".into(),
                    ..RoadIssue::default()
                })
                .collect(),
        }
    }

    fn sprint_issue(id: &str, who: Option<&str>, kind: &str, updated: &str) -> RoadIssue {
        RoadIssue {
            id: id.into(),
            title: format!("{id} title"),
            state: if kind == "started" {
                "In Progress"
            } else {
                "Todo"
            }
            .into(),
            kind: kind.into(),
            assignee: who.map(str::to_string),
            priority: 0,
            project: Some("id of Billing".into()),
            updated_at: format!("{updated}T10:00:00Z"),
        }
    }

    fn roadmap() -> Roadmap {
        Roadmap {
            projects: vec![
                project("Someday", (None, None), 0),
                project("Billing", (Some("2026-12-01"), Some("2027-01-30")), 5),
                project("Portal", (Some("2026-10-01"), Some("2026-12-15")), 9),
            ],
            sprint: Some(Sprint {
                number: 9,
                name: None,
                starts: "2026-12-15T00:00:00.000Z".into(),
                ends: "2026-12-29T00:00:00.000Z".into(),
                issues: vec![
                    sprint_issue("END-5", None, "unstarted", "2026-12-20"),
                    sprint_issue("END-2", Some("Zoe"), "started", "2026-12-16"),
                    sprint_issue("END-3", Some("Zoe"), "completed", "2026-12-20"),
                    sprint_issue("END-4", Some("Ann"), "started", "2026-12-22"),
                ],
            }),
            statuses: [("now", "Now", (0, 0)), ("next", "Next", (2, 0))]
                .map(|(id, name, at)| ProjectStatus {
                    id: id.into(),
                    name: name.into(),
                    at,
                })
                .to_vec(),
        }
    }

    fn settled(road: Option<Roadmap>) -> Screen {
        settled_with(road, Arc::default())
    }

    /// As `settled`, keeping in `given` each project's status it is given.
    fn settled_with(road: Option<Roadmap>, given: Given) -> Screen {
        let mut screen = Screen::new(vec![Arc::new(Fake(road, given))], 0, Vec::new());
        screen.today = || days_from_civil(2026, 12, 22);
        screen.show_roadmap();
        settle(&mut screen);
        screen
    }

    fn settle(screen: &mut Screen) {
        for _ in 0..200 {
            screen.poll();
            let is_read = screen.road().is_some_and(|r| !r.is_reading);
            if is_read && !screen.issues.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("nothing was read");
    }

    /// The roadmap as drawn on Dec 22 2026.
    fn drawn(screen: &Screen, width: u16, height: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        let p = Palette::default();
        term.draw(|f| screen.draw_roadmap(f, f.area(), &p)).unwrap();
        let buffer = term.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    fn row<'a>(shown: &'a [String], has: &str) -> &'a str {
        shown
            .iter()
            .find(|l| l.contains(has))
            .unwrap_or_else(|| panic!("no {has}:\n{}", shown.join("\n")))
    }

    fn press(screen: &mut Screen, code: KeyCode) -> Action {
        screen.handle_key(KeyEvent::from(code))
    }

    #[test]
    fn a_day_and_its_civil_date_read_back_as_each_other() {
        for (date, days) in [
            ("1970-01-01", 0),
            ("2024-02-29", 19_782),
            ("2027-01-01", 20_819),
        ] {
            assert_eq!(day(date), Some(days), "{date}");
            let (y, m, d) = civil(days);
            assert_eq!(format!("{y:04}-{m:02}-{d:02}"), date);
        }
        assert_eq!(day("soon"), None);
    }

    #[test]
    fn projects_are_under_their_status_the_soonest_due_first_with_what_is_left() {
        let mut road = roadmap();
        let of =
            |name: &str, status: &str, at: (u8, i64), due: Option<&str>, done: usize| RoadProject {
                status: status.into(),
                status_at: at,
                ..project(name, (None, due), done)
            };
        road.projects = vec![
            of("Someday", "Later", (3, 0), None, 0),
            of("Moving", "Next", (2, 0), None, 3),
            of("Upkeep", "Ongoing", (0, 974_320), None, 1),
            // Late, but with nothing left to do.
            of("Closed", "Now", (0, 2_000), Some("2026-12-01"), 10),
            RoadProject {
                lead: Some("Zoe Hart".into()),
                ..of("Billing", "Now", (0, 2_000), Some("2027-01-30"), 5)
            },
            of("Portal", "Now", (0, 2_000), Some("2026-12-15"), 9),
        ];
        let shown = drawn(&settled(Some(road)), 140, 40);
        let list: Vec<String> = shown
            .iter()
            .filter_map(|l| l.strip_prefix('│')?.split('│').next())
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .take_while(|l| !l.is_empty())
            .collect();
        let has = [
            "Now 3",
            "› Portal Dec 15 1 left",
            "Billing Jan 30 5 left Zoe",
            "Closed Dec 1 10 done",
            "Ongoing 1",
            "Upkeep 9 left",
            "Next 1",
            "Moving 7 left",
            "Later 1",
            "Someday 10 left",
        ];
        assert_eq!(list, has);
    }

    #[test]
    fn beside_the_projects_are_the_open_issues_of_the_one_under_the_cursor() {
        let mut road = roadmap();
        let issue =
            |id: &str, state: &str, kind: &str, priority: u8, who: Option<&str>| RoadIssue {
                id: id.into(),
                title: format!("{id} title"),
                state: state.into(),
                kind: kind.into(),
                priority,
                assignee: who.map(str::to_string),
                ..RoadIssue::default()
            };
        road.projects[1].open = vec![
            issue("END-10", "Backlog", "backlog", 1, None),
            issue("END-11", "Todo", "unstarted", 0, Some("Zoe Hart")),
            issue("END-12", "Todo", "unstarted", 2, None),
            issue("END-13", "In Review", "started", 0, Some("Ann Lee")),
            issue("END-14", "In Staging", "started", 0, Some("Zoe Hart")),
        ];
        let mut screen = settled(Some(road));
        assert!(row(&drawn(&screen, 140, 40), "PORTAL-9").contains("Portal step 9"));
        press(&mut screen, KeyCode::Char('j'));
        let shown = drawn(&screen, 140, 40);
        let said = row(&shown, "due Jan 30");
        assert!(said.contains("5 of 10 left") && said.contains("1 of 4 done this sprint"));
        row(&shown, "Zoe 2, Ann 1, 2 on no one");
        let at = |text: &str| shown.iter().position(|l| l.contains(text)).unwrap();
        let order = [
            "In progress  1",
            "END-14",
            "In review  1",
            "END-13",
            "To do  3",
            "END-12",
            "END-11",
            "END-10",
        ];
        assert!(order.is_sorted_by_key(|text| at(text)), "{shown:#?}");
        assert!(
            row(&shown, "END-14").contains("In Staging") && row(&shown, "END-12").contains("high")
        );
        assert!(!shown.join("").contains("PORTAL-9"));
        row(&shown, "[2] Billing");
        // The sprint's panel leaves them there.
        press(&mut screen, KeyCode::Char('3'));
        row(&drawn(&screen, 140, 40), "END-14 title");
        // Too narrow, the projects are on their own.
        assert!(!drawn(&screen, 80, 24).join("").contains("END-14"));
    }

    #[test]
    fn what_does_not_fit_is_counted_and_the_cursor_brings_it_into_view() {
        let mut road = roadmap();
        for n in 0..20 {
            road.projects
                .push(project(&format!("Later {n:02}"), (None, None), 0));
        }
        let mut screen = settled(Some(road));
        press(&mut screen, KeyCode::Char('G'));
        press(&mut screen, KeyCode::Char('g'));
        let shown = drawn(&screen, 140, 20);
        assert!(!shown.join("").contains("Later 19"));
        assert!(row(&shown, "more below").contains("└"));
        press(&mut screen, KeyCode::Char('j'));
        press(&mut screen, KeyCode::Char('j'));
        row(&drawn(&screen, 140, 20), "more: Enter goes through them");
        press(&mut screen, KeyCode::Char('G'));
        let shown = drawn(&screen, 140, 20);
        row(&shown, "› Someday");
        assert!(!shown.join("").contains("more below"));
    }

    #[test]
    fn a_due_date_near_enough_is_counted_down() {
        let p = Palette::default();
        let now = days_from_civil(2026, 12, 22);
        for (due, says) in [
            ("2026-12-21", "late, was due Dec 21"),
            ("2026-12-22", "due today"),
            ("2026-12-23", "due tomorrow"),
            ("2026-12-25", "due Dec 25, in 3 days"),
            ("2027-01-06", "due Jan 6"),
        ] {
            let project = project("P", (None, Some(due)), 0);
            assert_eq!(due_said(&project, now, &p).0, says);
        }
    }

    #[test]
    fn the_sprint_across_the_bottom_says_its_pace_and_who_is_stuck() {
        let mut road = roadmap();
        let sprint = road.sprint.as_mut().unwrap();
        sprint.issues[3].title = "a very long title ".repeat(9);
        let shown = drawn(&settled(Some(road)), 160, 30);
        let title = row(&shown, "[3] Sprint");
        assert!(title.contains("9, day 8 of 14, ends Dec 28"), "{title}");
        let line = row(&shown, "in progress");
        assert!(line.contains("1 of 4 done"), "{line}");
        assert!(line.contains("2 in progress   1 to do"), "{line}");
        // Half of the days gone, two of the four were due and one is done.
        assert!(line.contains("1 behind pace"), "{line}");
        let zoe = row(&shown, "END-2 END-2 title");
        assert!(zoe.contains("Zoe      1 of 2 done"), "{zoe}");
        assert!(zoe.contains("In Progress   no change in 6 days"), "{zoe}");
        assert!(row(&shown, "1 to give out").contains("no one"));
        // A long title leaves its status beside it, not across the screen.
        let ann = row(&shown, "Ann");
        let at = ann.find("In Progress").unwrap();
        assert!(at < 100, "{ann}");
        assert_eq!(shown.last().unwrap().matches('└').count(), 1);
    }

    #[test]
    fn it_opens_on_the_first_project_and_one_cursor_goes_through_both_panels() {
        let mut screen = settled(Some(roadmap()));
        row(&drawn(&screen, 140, 30), "› Portal");
        for _ in 0..3 {
            press(&mut screen, KeyCode::Char('j'));
        }
        assert_eq!((screen.road_panel, screen.person_at), (Panel::Sprint, 0));
        press(&mut screen, KeyCode::Char('k'));
        let shown = drawn(&screen, 140, 30);
        row(&shown, "› Someday");
    }

    #[test]
    fn enter_lists_the_issues_of_what_the_cursor_is_on_and_esc_comes_back() {
        let mut screen = settled(Some(roadmap()));
        press(&mut screen, KeyCode::Char('j'));
        press(&mut screen, KeyCode::Enter);
        assert!(!screen.is_roadmap());
        assert!(screen.issues.is_empty(), "none of the last list stay");
        assert_eq!(screen.filters.project_id.as_deref(), Some("id of Billing"));
        settle(&mut screen);
        assert_eq!(press(&mut screen, KeyCode::Esc), Action::None);
        assert!(screen.is_roadmap());
        // `2` lists them as Enter does.
        press(&mut screen, KeyCode::Char('2'));
        assert_eq!(screen.filters.project_id.as_deref(), Some("id of Billing"));
        settle(&mut screen);
        press(&mut screen, KeyCode::Esc);
        // The sprint lists done ones too; a person only theirs.
        press(&mut screen, KeyCode::Char('3'));
        press(&mut screen, KeyCode::Enter);
        assert_eq!(screen.filters.cycle.as_deref(), Some("current"));
        assert_eq!(screen.filters.state.as_deref(), Some(ANY_STATE));
        assert_eq!(screen.filters.assignee, None);
        press(&mut screen, KeyCode::Esc);
        press(&mut screen, KeyCode::Char('j'));
        press(&mut screen, KeyCode::Char('j'));
        press(&mut screen, KeyCode::Enter);
        assert_eq!(screen.filters.assignee.as_deref(), Some("Zoe"));
    }

    /// The panels as treetop lays them out: the roadmap, or the list beside
    /// it.
    fn on_panels(screen: &Screen) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
        let p = Palette::default();
        term.draw(|f| {
            if screen.is_roadmap() {
                screen.draw_roadmap(f, f.area(), &p);
            } else {
                let area = screen.draw_beside(f, f.area(), &p);
                screen.draw_list_panel(f, area, &p, &crate::NoTrees);
            }
        })
        .unwrap();
        let buffer = term.backend().buffer().clone();
        (0..40)
            .map(|y| (0..140).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn on_the_panels_enter_lists_beside_the_projects_and_the_digits_go_back() {
        let mut screen = settled(Some(roadmap()));
        screen.set_panels(true);
        press(&mut screen, KeyCode::Char('j'));
        press(&mut screen, KeyCode::Enter);
        // Until they are read, those the roadmap knows of stay.
        let shown = on_panels(&screen);
        row(&shown, "Billing step 5");
        settle(&mut screen);
        let shown = on_panels(&screen);
        assert!(row(&shown, "[1] Projects").contains("[1] Projects"));
        row(&shown, "› Billing");
        assert!(
            row(&shown, "› END-1").contains("Todo"),
            "the list's own row"
        );
        let title = screen.beside_title(&Palette::default());
        assert_eq!(
            title[0].content, " [2] Billing ",
            "the title treetop gives it"
        );
        row(&shown, "[3] Sprint");
        assert!(press(&mut screen, KeyCode::Char('P')) != Action::None);
        // Back with its cursor where it was, then in the list as it was left.
        press(&mut screen, KeyCode::Char('1'));
        assert!(screen.is_roadmap());
        press(&mut screen, KeyCode::Enter);
        assert!(!screen.is_roadmap() && !screen.issues.is_empty());
        press(&mut screen, KeyCode::Enter);
        assert!(screen.is_reading());
        press(&mut screen, KeyCode::Char('3'));
        assert!(screen.is_roadmap() && screen.road_panel == Panel::Sprint);
    }

    #[test]
    fn s_gives_the_project_under_the_cursor_another_status_here_and_in_linear() {
        let given = Arc::default();
        let mut screen = settled_with(Some(roadmap()), Arc::clone(&given));
        press(&mut screen, KeyCode::Char('s'));
        let picker = screen.picker.as_ref().expect("s opens the statuses");
        assert_eq!(picker.issue, "Status of Portal");
        assert_eq!(picker.current.as_deref(), Some("now"));
        press(&mut screen, KeyCode::Down);
        press(&mut screen, KeyCode::Enter);
        assert!(screen.picker.is_none() && screen.editing.is_none());
        // On screen at once, under its new heading, with the cursor.
        let shown = drawn(&screen, 140, 30);
        let at = |text: &str| shown.iter().position(|l| l.contains(text)).unwrap();
        assert!(at("Next  1") < at("› Portal"), "{shown:#?}");
        assert_eq!(screen.message.as_deref(), Some("Portal moved to Next"));
        // Once Linear answers it is read again, and what the source says
        // shows: this one still has it Now.
        let status = |screen: &Screen| {
            let projects = screen.road_projects();
            let portal = projects.iter().find(|p| p.name == "Portal");
            portal.map(|p| p.status.clone())
        };
        for _ in 0..200 {
            screen.poll();
            if status(&screen).as_deref() == Some("Now") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(status(&screen).as_deref(), Some("Now"), "read again");
        let sent = given.lock().unwrap().clone();
        let next = ProjectChange {
            status_id: Some("next".into()),
            ..ProjectChange::default()
        };
        assert_eq!(sent, [("id of Portal".to_string(), next)]);
        // Esc leaves it as it was, and the sprint has no status to give.
        press(&mut screen, KeyCode::Char('s'));
        press(&mut screen, KeyCode::Esc);
        assert!(screen.picker.is_none() && screen.editing.is_none());
        press(&mut screen, KeyCode::Char('3'));
        press(&mut screen, KeyCode::Char('s'));
        assert!(screen.picker.is_none());
    }

    #[test]
    fn a_projects_list_reads_as_it_did_beside_it_and_its_cursor_follows_the_groups() {
        let listed = |id: &str, state: &str, priority: u8| Issue {
            id: id.into(),
            title: format!("{id} title"),
            state: state.into(),
            state_id: Some(state.into()),
            priority,
            assignee: Some("Zoe Hart".into()),
            ..Issue::default()
        };
        let mut screen = settled(Some(roadmap()));
        screen.set_panels(true);
        let state = |name: &str, kind: &str| linear::State {
            id: name.into(),
            name: name.into(),
            kind: kind.into(),
            position: 0.0,
        };
        let team = linear::Team {
            states: vec![
                state("Todo", "unstarted"),
                state("In Progress", "started"),
                state("In Review", "started"),
                state("Done", "completed"),
            ],
            id: "t".into(),
            key: "END".into(),
            name: "End".into(),
            labels: Vec::new(),
            members: Vec::new(),
            projects: Vec::new(),
            cycles: Vec::new(),
            me: None,
        };
        screen.teams.insert(0, Arc::new(team));
        press(&mut screen, KeyCode::Enter);
        settle(&mut screen);
        screen.all = vec![
            listed("END-1", "Todo", 0),
            listed("END-22", "Done", 0),
            listed("END-3", "In Review", 0),
            listed("END-4", "Todo", 2),
            listed("END-5", "In Progress", 0),
        ];
        screen.issues = screen.all.clone();
        screen.arrange();
        let shown = on_panels(&screen);
        assert!(row(&shown, "of 10 left").contains("late, was due Dec 15"));
        let at = |text: &str| shown.iter().position(|l| l.contains(text)).unwrap();
        let order = [
            "In progress  1",
            "END-5",
            "In review  1",
            "END-3",
            "To do  2",
            "END-4",
            "END-1",
            "▸ Done  1",
        ];
        assert!(order.is_sorted_by_key(|text| at(text)), "{shown:#?}");
        assert!(!shown.join("").contains("END-22 title"), "folded");
        for id in ["END-5", "END-3", "END-4", "END-1"] {
            assert_eq!(screen.current().unwrap().id, id);
            row(&on_panels(&screen), &format!("› {id}"));
            press(&mut screen, KeyCode::Char('j'));
        }
        // On the folded heading, Enter opens it.
        press(&mut screen, KeyCode::Enter);
        row(&on_panels(&screen), "END-22 title");
        assert_eq!(screen.current().unwrap().id, "END-22");
    }

    #[test]
    fn a_click_opens_what_it_is_on_a_project_a_listed_issue_or_one_beside_them() {
        let mut screen = settled(Some(roadmap()));
        screen.set_panels(true);
        let click = |screen: &mut Screen, text: &str| {
            let shown = on_panels(screen);
            let y = shown.iter().position(|l| l.contains(text)).unwrap();
            let before = shown[y].split(text).next().unwrap().chars().count();
            let at = (u16::try_from(before).unwrap(), u16::try_from(y).unwrap());
            assert!(screen.click(at.into()), "{text}");
        };
        click(&mut screen, "PORTAL-9");
        assert!(screen.is_reading());
        assert_eq!(screen.viewed_id(), Some("PORTAL-9"));
        assert_eq!(press(&mut screen, KeyCode::Esc), Action::None);
        assert!(screen.is_roadmap());
        click(&mut screen, "Billing");
        assert_eq!(screen.filters.project.as_deref(), Some("Billing"));
        settle(&mut screen);
        click(&mut screen, "END-1 ");
        assert!(screen.is_reading() && screen.viewed_id() == Some("END-1"));
        press(&mut screen, KeyCode::Esc);
        assert!(!screen.is_roadmap(), "the list it was opened from");
        press(&mut screen, KeyCode::Esc);
        press(&mut screen, KeyCode::Char('/'));
        assert_eq!(screen.search.as_deref(), Some(""));
        assert_eq!(screen.filters, Filters::default());
    }

    #[test]
    fn a_source_with_no_projects_opens_on_its_list_and_esc_leaves() {
        let mut screen = settled(None);
        assert!(!screen.is_roadmap());
        assert_eq!(screen.group, Group::Status, "laid out as a list");
        assert_eq!(press(&mut screen, KeyCode::Esc), Action::Back);
    }

    /// A team whose members are you, `u-me`, and Zoe Hart, `u-zoe`.
    fn team_with_me() -> Arc<linear::Team> {
        let named = |id: &str, name: &str| linear::Named {
            id: id.into(),
            name: name.into(),
        };
        Arc::new(linear::Team {
            id: "t".into(),
            key: "END".into(),
            name: "End".into(),
            states: Vec::new(),
            labels: Vec::new(),
            members: vec![named("u-me", "Me Myself"), named("u-zoe", "Zoe Hart")],
            projects: Vec::new(),
            cycles: Vec::new(),
            me: Some(named("u-me", "Me Myself")),
        })
    }

    /// The roadmap with Portal led by Zoe and Billing by you.
    fn led() -> Roadmap {
        let mut road = roadmap();
        for (project, lead) in road
            .projects
            .iter_mut()
            .zip([None, Some("u-me"), Some("u-zoe")])
        {
            project.lead_id = lead.map(str::to_string);
            project.lead = lead.map(|id| {
                if id == "u-me" {
                    "Me Myself"
                } else {
                    "Zoe Hart"
                }
                .into()
            });
        }
        road
    }

    fn names(shown: &[String]) -> Vec<&'static str> {
        ["Portal", "Billing", "Someday"]
            .into_iter()
            .filter(|name| shown.iter().any(|l| l.contains(&format!(" {name} "))))
            .collect()
    }

    #[test]
    fn projects_list_yours_and_those_with_no_lead_and_m_shows_every_one() {
        let mut screen = settled(Some(led()));
        screen.teams.insert(0, team_with_me());
        screen.road_at = 0;
        let shown = drawn(&screen, 140, 30);
        assert_eq!(names(&shown), ["Billing", "Someday"]);
        let title = row(&shown, "[1] Projects");
        assert!(title.contains(" Mine 2  All 3 "), "{title}");
        row(&shown, "› Billing");
        assert!(row(&shown, "› Billing").contains("you"));
        press(&mut screen, KeyCode::Char('m'));
        let shown = drawn(&screen, 140, 30);
        assert_eq!(names(&shown), ["Portal", "Billing", "Someday"]);
        row(&shown, "› Billing");
        assert!(row(&shown, " Portal ").contains("Zoe"));
        press(&mut screen, KeyCode::Char('m'));
        assert_eq!(names(&drawn(&screen, 140, 30)), ["Billing", "Someday"]);
    }

    #[test]
    fn a_gives_the_project_under_the_cursor_a_lead_here_and_in_linear() {
        let given = Arc::default();
        let mut screen = settled_with(Some(led()), Arc::clone(&given));
        screen.teams.insert(0, team_with_me());
        screen.road_at = 0;
        press(&mut screen, KeyCode::Char('a'));
        let picker = screen.picker.as_ref().expect("a opens who can lead it");
        assert_eq!(picker.issue, "Lead of Billing");
        let choices: Vec<&str> = picker.choices.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(choices, ["Me Myself (you)", "no lead", "Zoe Hart"]);
        assert_eq!(picker.current.as_deref(), Some("u-me"));
        for key in [KeyCode::Down, KeyCode::Down, KeyCode::Enter] {
            press(&mut screen, key);
        }
        assert_eq!(
            screen.message.as_deref(),
            Some("Billing is now led by Zoe Hart")
        );
        // Led by someone else, it leaves Mine, and the cursor stays in it.
        let shown = drawn(&screen, 140, 30);
        assert_eq!(names(&shown), ["Someday"]);
        row(&shown, "› Someday");
        for _ in 0..200 {
            if !given.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let zoe = ProjectChange {
            lead_id: Some(Some("u-zoe".into())),
            ..ProjectChange::default()
        };
        assert_eq!(*given.lock().unwrap(), [("id of Billing".to_string(), zoe)]);
        // No lead clears it, and it shows in Mine again.
        press(&mut screen, KeyCode::Char('m'));
        let at = screen
            .road_projects()
            .iter()
            .position(|p| p.name == "Billing");
        screen.road_at = at.unwrap();
        press(&mut screen, KeyCode::Char('a'));
        press(&mut screen, KeyCode::Char('n'));
        press(&mut screen, KeyCode::Char('o'));
        press(&mut screen, KeyCode::Enter);
        assert_eq!(screen.message.as_deref(), Some("Billing has no lead now"));
        press(&mut screen, KeyCode::Char('m'));
        assert_eq!(names(&drawn(&screen, 140, 30)), ["Billing", "Someday"]);
    }
}
