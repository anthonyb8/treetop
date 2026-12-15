//! treetop: an htop-style view of a treehouse worktree pool, for seeing which
//! agent works in each tree and what it serves, talking to them and to the
//! assistant that oversees them, and marking trees and returning or
//! destroying them. Run it from anywhere in a pooled repository. Chats and
//! diffs open in popups over the pool; `t` goes to the tree itself, a tmux
//! pane or window inside tmux, else a shell that comes back to treetop when
//! it exits. With arguments, it runs one of the commands in `cli` instead.

mod actions;
mod agents;
mod app;
mod assistant;
mod base;
mod branch;
mod builtin;
mod cache;
mod chat;
mod child;
mod cli;
mod coderabbit;
mod config;
mod diff;
mod dispatch;
mod github_plugin;
mod guard;
mod handoff;
mod hook;
mod jobs;
mod keel;
mod keeper;
mod live;
mod marks;
mod naming;
mod nomistakes_plugin;
mod phone;
mod planned;
mod plugin;
mod pool;
mod popup;
mod pr_view;
mod ranking;
mod refresh;
mod reports;
mod scratch;
mod serve;
mod ship;
mod sidecar;
mod snapshot;
mod state;
mod syntax;
mod theme;
mod tickets;
mod tmux;
mod tree_issues;
mod ui;
mod update;
mod watch;
mod workspaces;

use std::collections::HashMap;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Position, Rect};

use crate::app::{App, Choice, Opening, Outcome};
use crate::chat::{Chat, Chats};
use crate::dispatch::Recipient;
use crate::jobs::{Kind, Worker};
use crate::keeper::Keeper;
use crate::refresh::{Refresher, Update};

type Term = Terminal<CrosstermBackend<Stdout>>;

const TICK: Duration = Duration::from_millis(100);

/// How long the restart spinner turns before treetop hands over to the new
/// one, so `U` is seen to take.
const RESTART_SHOWN: Duration = Duration::from_millis(800);
/// The tick while a chat is open, so what is typed echoes without a lag.
const CHAT_TICK: Duration = Duration::from_millis(16);
/// How long the cursor rests on a tree before the window under the table
/// opens its chat, so moving down the list starts no chat on the way.
const WINDOW_REST: Duration = Duration::from_millis(300);
/// How long before the second window of a double tries again to start a
/// chat that would not start.
const OTHER_RETRY: Duration = Duration::from_secs(5);
/// How often the Plan screen reads again what its planning chats made,
/// their transcripts and the issues in Linear, while it is shown.
const PLAN_READ: Duration = Duration::from_secs(30);

/// What a read of the planning chats found: the chats with the issues their
/// transcripts showed made, and each one's issues as the workspace's issue
/// source has them, with its name, or why there is none.
type PlanRead = (
    Vec<scratch::Scratch>,
    Result<(String, std::collections::HashMap<String, app::MadeRead>), String>,
);
/// How often the screen is drawn when nothing has changed, for the listing's
/// age in the summary.
const REDRAW: Duration = Duration::from_secs(1);

/// Bracketed paste stays on throughout, so a paste into the box arrives as
/// one piece rather than as keys, where its first line break would send it.
fn enter_screen() -> Result<Term> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
    Ok(Terminal::new(CrosstermBackend::new(io::stdout()))?)
}

/// Gives the terminal back as treetop found it. The modes a chat switches
/// on are switched off here too, so leaving with a chat open, or on a
/// panic, never leaves the mouse captured.
fn leave_screen() -> Result<()> {
    disable_raw_mode()?;
    execute!(
        io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen
    )?;
    Ok(())
}

/// The size of the terminal a tree's chat runs in: the window under the
/// table, under its tab bar. Where the screen is too short for that window,
/// the size a popup chat gets.
fn chat_size(term: &Term, app: &App) -> Result<(u16, u16)> {
    let size = term.size()?;
    let screen = Rect::new(0, 0, size.width, size.height);
    Ok(match ui::window_chat_area(app, screen) {
        Some(area) => (area.height.max(1), area.width.max(1)),
        None => popup_size(term)?,
    })
}

/// The agent plugin planning chats run as.
const CLAUDE: &str = "claude";

/// The size of the terminal a popup chat runs in, the assistant's or a
/// scratch one: its popup, less its sidebar.
fn popup_size(term: &Term) -> Result<(u16, u16)> {
    let size = term.size()?;
    Ok(popup::terminal_size(size.height, size.width))
}

/// A chat takes the keys: one in a popup, or the window's while it has
/// them on its chat or shell tab.
fn chat_has_keys(chats: &Chats, app: &App) -> bool {
    // The palette takes the keys over any chat while it is open.
    app.palette.is_none()
        && chats
            .open()
            .is_some_and(|chat| ui::is_popup_chat(app, chat) || app.is_inserting())
}

/// The chat open is the one the window's tab shows for its tree: its
/// agent's on the chat tab, and its shell on the shell tab. A chat of an
/// agent the tree does not list yet stays, so one just started is not closed.
fn is_window_chat(chat: &Chat, app: &App) -> bool {
    // On the Plan screen, the planning chat under its cursor.
    if app.is_plan {
        return app
            .plan_chat()
            .is_some_and(|shown| shown.attach() == chat.command());
    }
    let is_here = app.window_tree().map(|t| t.name.as_str()) == Some(chat.tree.as_str());
    let is_shell = chat.agent == app::SHELL;
    is_here
        && match app.shown_tab() {
            app::WindowTab::Chat => {
                let is_listed = app
                    .window_tree()
                    .is_some_and(|t| App::agents_of(t).iter().any(|a| a.name == chat.agent));
                let shown = app.window_agent().map(|a| a.name.as_str());
                !is_shell && (shown == Some(chat.agent.as_str()) || !is_listed)
            }
            app::WindowTab::Shell => is_shell,
            _ => false,
        }
}

/// Opens an agent's chat with the keys: a tree's in the window under the
/// table, its tree under the cursor, and the assistant's or a scratch one
/// in a popup over treetop. Says why where it could not.
fn open_chat(
    term: &Term,
    app: &mut App,
    chats: &mut Chats,
    command: &[String],
    agent: String,
    tree: String,
) -> Result<()> {
    let is_popup = ui::is_popup(app, &agent, &tree);
    if !is_popup && !app.is_plan {
        app.select_tree(&tree);
        app.select_agent(&tree, &agent);
        app.tab = app::WindowTab::Chat;
        if app.window_tree().map(|t| t.name.as_str()) != Some(tree.as_str()) {
            app.message = Some(format!(
                "tree {tree} is out of the list; open its group or clear the filter to see its chat"
            ));
            return Ok(());
        }
    }
    let size = if is_popup {
        popup_size(term)?
    } else {
        chat_size(term, app)?
    };
    let hints = app
        .trees
        .iter()
        .flat_map(|t| &t.agents)
        .find(|a| a.attach.as_deref() == Some(command))
        .and_then(|a| a.plugin.as_deref())
        .or(app.is_plan.then_some(CLAUDE))
        .and_then(plugin::screen_of);
    if chats.open().is_some_and(|open| open.command() != command) {
        chats.hide();
    }
    match chats.show(command, size, agent, tree, hints) {
        // The mouse is captured while a chat has the keys, so the wheel
        // scrolls it; on the list, the terminal keeps the mouse to itself.
        // A tree's chat opens in Normal, so a second Enter starts Insert
        // and nothing typed reaches the agent by accident.
        Ok(()) => {
            app.is_window_focused = !is_popup;
            app.is_inserting = false;
            execute!(io::stdout(), EnableMouseCapture)?;
        }
        Err(err) => app.message = Some(format!("{err:#}")),
    }
    Ok(())
}

/// Shows the chat of the tree under the cursor in the window under the
/// table, without the keys, once the cursor has rested on it.
fn show_in_window(
    term: &Term,
    app: &App,
    chats: &mut Chats,
    (command, agent, tree): (Vec<String>, String, String),
) -> Result<()> {
    let size = chat_size(term, app)?;
    let plugin = if app.is_plan {
        Some(CLAUDE)
    } else {
        app.window_plugin()
    };
    let hints = plugin.and_then(plugin::screen_of);
    // A chat that cannot open says so in the window, as an opening note
    // that stays; the next cursor move tries another.
    let _ = chats.show(&command, size, agent, tree, hints);
    Ok(())
}

/// Gives the mouse back to the terminal once no chat has the keys.
fn chat_closed(app: &mut App, agent: &str, tree: &str) -> Result<()> {
    app.message = Some(format!("back from {agent} in tree {tree}"));
    leave_window(app)
}

/// The window's chat gives the keys back to the table and keeps running
/// on screen.
fn leave_window(app: &mut App) -> Result<()> {
    app.is_window_focused = false;
    execute!(io::stdout(), DisableMouseCapture)?;
    Ok(())
}

/// The editor with no `$VISUAL` or `$EDITOR` set: Notepad on Windows,
/// which every Windows has, else `vi`.
const DEFAULT_EDITOR: &str = if cfg!(windows) { "notepad" } else { "vi" };

/// Opens `text` in the user's editor, `$VISUAL`, else `$EDITOR`, else
/// `DEFAULT_EDITOR`,
/// with treetop's screen given back to the terminal until it exits, and
/// returns what was saved.
fn edit_in_editor(term: &mut Term, text: &str) -> Result<String, String> {
    let path = std::env::temp_dir().join(format!("treetop-issue-{}.md", std::process::id()));
    std::fs::write(&path, text).map_err(|err| format!("{}: {err}", path.display()))?;
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| DEFAULT_EDITOR.into());
    let mut words = editor.split_whitespace();
    let program = words.next().unwrap_or(DEFAULT_EDITOR);
    leave_screen().map_err(|err| format!("{err:#}"))?;
    let status = std::process::Command::new(program)
        .args(words)
        .arg(&path)
        .status();
    *term = enter_screen().map_err(|err| format!("{err:#}"))?;
    let saved = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);
    match status {
        Ok(status) if status.success() => saved.map_err(|err| err.to_string()),
        Ok(status) => Err(format!("{program} {status}")),
        Err(err) => Err(format!("{program}: {err}")),
    }
}

/// Types `text` into each recipient's chat behind the screen, or has its
/// plugin deliver it to one that is not running.
fn send(
    term: &Term,
    app: &mut App,
    chats: &mut Chats,
    worker: &Worker,
    to: Vec<Recipient>,
    text: &str,
) -> Result<()> {
    let size = chat_size(term, app)?;
    for recipient in to {
        if let Some(job) = app.send_cold(&recipient, text) {
            worker.push(job);
            continue;
        }
        let agent = recipient.agent.clone();
        let is_planning = recipient.tree == app::SCRATCH;
        let hints = recipient.plugin.as_deref().and_then(plugin::screen_of);
        if let Err(err) = chats.deliver(
            &recipient.command,
            text,
            size,
            (recipient.agent, recipient.tree),
            hints,
        ) {
            app.message = Some(format!("could not reach {agent}: {err:#}"));
            if is_planning {
                app.plan_undelivered(&agent);
            }
        }
    }
    Ok(())
}

/// Why `run` stopped showing a pool.
enum Exit {
    Quit,
    /// Show the pool of the repository checked out here instead.
    Switch(PathBuf),
    /// Start the treetop installed over this one, on this workspace.
    Restart,
}

/// Every workspace, with how many trees each held at its last listing.
fn choices() -> Vec<Choice> {
    workspaces::list()
        .into_iter()
        .map(|workspace| Choice {
            trees: cache::read(&workspace.checkout).map(|trees| {
                let held = trees.iter().filter(|t| t.is_held()).count();
                (held, trees.len() - held)
            }),
            name: workspace.name(),
            checkout: workspace.checkout,
        })
        .collect()
}

/// The git repositories in the home folder and one level under it that are
/// not workspaces yet, by name: treehouse needs no setup in one, so adding
/// it is switching to it, which records it.
fn repos() -> Vec<Choice> {
    let Some(home) = std::env::home_dir() else {
        return Vec::new();
    };
    let known: Vec<PathBuf> = workspaces::list().into_iter().map(|w| w.checkout).collect();
    let dirs = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter(|path| {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                name.is_some_and(|n| !n.starts_with('.') && n != "node_modules")
            })
            .collect()
    };
    let mut found: Vec<Choice> = dirs(&home)
        .into_iter()
        .flat_map(|dir| {
            let mut level = vec![dir.clone()];
            level.extend(dirs(&dir));
            level
        })
        // A checkout's own `.git` is a directory; a worktree's is a file.
        .filter(|dir| dir.join(".git").is_dir() && !known.contains(dir))
        .map(|checkout| Choice {
            name: checkout
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            checkout,
            trees: None,
        })
        .collect();
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    found
}

/// What a workspace showed when `w` left it: the Trees screen's view and the
/// Issues screen as it stood (its view, cursor and open issue).
#[derive(Default)]
struct Left {
    view: Option<app::View>,
    issues: Option<issues::Screen>,
}

/// A read of the trees' issues: all of them, or one's text and comments.
enum IssueRead {
    All(tree_issues::Read),
    One(
        tree_issues::Key,
        std::result::Result<Box<linear::Detail>, String>,
    ),
    /// The project [3] on the Issues screen shows.
    Project(
        app::ProjectKey,
        std::result::Result<planned::ProjectRead, String>,
    ),
    /// [3] Ranked's issues, read and ranked.
    Ranked(std::result::Result<ranking::Read, String>),
}

fn run(
    term: &mut Term,
    app: &mut App,
    checkout: &Path,
    chats: &mut Chats,
    editor: &mut tree_issues::Editor,
    issues: &mut Option<issues::Screen>,
) -> Result<Exit> {
    let refresher = Refresher::spawn(checkout.to_path_buf(), app.trees.clone());
    let worker = Worker::spawn();
    app.base = diff::base(checkout);
    let diffs = diff::Loader::spawn(app.base.clone());
    // Each PR the popup asks for is read on a thread of its own, since a
    // read is a few `gh` calls and the popup stays live meanwhile.
    let (prs_done, prs) = std::sync::mpsc::channel();
    app.tree_issues.own = tickets::own_team(checkout);
    let (issue_reads_done, issue_reads) = std::sync::mpsc::channel();
    let mut was_issues = false;
    // When U asked for a restart, while its spinner turns.
    let mut restarting: Option<Instant> = None;
    // Drawn only when something changed, or every REDRAW: drawing the whole
    // table ten times a second is most of what treetop costs while idle.
    let mut is_stale = true;
    let mut drawn_at = Instant::now();
    // The last event was a step of the wheel: a spin sends hundreds, and a
    // click after it would wait for a draw of each.
    let mut is_spinning = false;
    let mut keeper = Keeper::default();
    // Whether the mouse is captured for an open issue or the list, apart
    // from a chat's.
    let mut is_issue_mouse = false;
    // The sizes the chats' terminals were last given: the window's, and the
    // popup's for the one open in a popup.
    let mut chat_sized: Option<((u16, u16), (u16, u16))> = None;
    // The tree and tab the window under the table shows, and since when:
    // its chat, diff or PR opens once the cursor has rested there for
    // WINDOW_REST.
    // Events read ahead of a paste on Windows, taken before any new one.
    let mut queued = std::collections::VecDeque::new();
    let mut window_wants: (Option<(PathBuf, app::WindowTab, Option<String>)>, Instant) =
        (None, Instant::now());
    // The second window's chat last started behind the screen, and when.
    let mut other_tried: (Option<Vec<String>>, Instant) = (None, Instant::now());
    // A scratch chat starting, and those being deleted, off this thread.
    let mut starting_scratch: Option<mpsc::Receiver<Result<scratch::Scratch, String>>> = None;
    // The chat starting is a planning chat, for where its outcome is said.
    let mut is_planning = false;
    // The Plan screen's read of what its chats made, off this thread, and
    // when the last began; each transcript read on from where it stopped.
    // The planning chat last looked at, when, and whether its session runs.
    let mut plan_running = (String::new(), Instant::now(), false);
    let mut was_plan = false;
    let mut plan_reading: Option<mpsc::Receiver<PlanRead>> = None;
    let mut plan_read_at: Option<Instant> = None;
    let transcripts = std::sync::Arc::new(std::sync::Mutex::new(planned::Reader::default()));
    let mut removing_scratch: Vec<mpsc::Receiver<Result<String, String>>> = Vec::new();
    // URLs a configured browser is opening, off this thread, each with
    // whether the Issues screen asked, so its outcome is said there.
    let mut opening_urls: Vec<(actions::Pending, bool)> = Vec::new();
    // The port `p` is sharing with the phone, or `P` publishing, off this
    // thread.
    let mut sharing: Option<phone::Sharing> = None;
    // Ports being taken off the phone and the internet, each saying what
    // came of it.
    let mut unsharing: Vec<mpsc::Receiver<String>> = Vec::new();
    // When `treetop status` was last written for this workspace.
    let mut snapshots = snapshot::Clock::default();
    // `U` installing a newer release, off this thread.
    let mut updating: Option<mpsc::Receiver<Result<String, String>>> = None;
    loop {
        while let Ok(update) = refresher.updates.try_recv() {
            is_stale = true;
            match update {
                Update::ListingStarted => app.start_listing(),
                Update::Listing(Ok(listing)) => app.set_trees(listing),
                Update::Listing(Err(err)) => {
                    app.is_listing = false;
                    app.error = Some(format!("{err:#}"));
                }
                Update::Processes(processes) => {
                    app.apply_processes(&processes);
                    app.replaced = update::is_replaced();
                }
                Update::Work(work) => app.apply_work(&work),
                Update::Reports(reports) => {
                    app.planning = scratch::planning_jobs();
                    app.apply_reports(reports);
                }
                Update::Sidecars(sidecars) => app.apply_sidecars(sidecars),
                Update::Ship(answer) => {
                    app.apply_ship(answer);
                    for job in app.ready_landings() {
                        worker.push(job);
                    }
                }
                Update::Usage(usage) => app.usage = usage,
                Update::Runs(runs) => app.runs = runs.unwrap_or_default(),
                Update::Base(standing) => app.apply_base(standing),
                Update::Release(tag) => app.apply_release(tag),
                Update::Shares(shares) => app.apply_shares(shares),
                Update::CatchUpHookFailed(why) => app.message = Some(why),
                Update::Agents(agents) => {
                    app.apply_agents(&agents);
                    let live: Vec<&Vec<String>> = agents
                        .values()
                        .flatten()
                        .filter_map(|a| a.attach.as_ref())
                        .collect();
                    // A shell is no agent's, so it stays while its tree does.
                    chats.retain(|chat| {
                        live.iter().any(|c| c.as_slice() == chat.command())
                            || chat.agent == app::SHELL && app.keeps_shell(&chat.tree)
                    });
                    keeper.keep(app.kept());
                    for job in app.idle_returns() {
                        worker.push(job);
                    }
                }
            }
        }
        while let Ok(event) = worker.events.try_recv() {
            is_stale = true;
            match event {
                jobs::Event::Started(job) => app.job_started(&job),
                jobs::Event::Step { key, step } => app.job_step(key, step),
                jobs::Event::Finished { job, is_ok, output } => {
                    let is_preview = job.kind == Kind::Preview;
                    if job.kind == Kind::Ship {
                        refresher.refresh_ship();
                    }
                    app.job_finished(job, is_ok, output);
                    if !is_preview {
                        refresher.refresh();
                    }
                }
            }
        }
        if let Some(result) = updating.as_ref().and_then(|r| r.try_recv().ok()) {
            updating = None;
            app.is_updating = false;
            match result {
                Ok(_) if update::is_replaced().is_some() && app.active_jobs() == 0 => {
                    restarting.get_or_insert_with(Instant::now);
                }
                Ok(done) => app.message = done.lines().next().map(str::to_string),
                Err(why) => app.message = Some(format!("update failed: {why}")),
            }
            is_stale = true;
        }
        if app.is_read() && app.is_work_read && snapshots.is_due() {
            let known = app.known(app.ready.iter().cloned().collect());
            let status = cli::status_json(&app.trees, &app.reports, &known, SystemTime::now());
            snapshot::write(checkout, &status);
        }
        if let Some(Outcome::Send { to, text }) = app.ready_failure() {
            send(term, app, chats, &worker, to, &text)?;
            refresher.refresh_ship();
        }
        // A handoff is read once its agent has written it and stopped, and
        // taken out of the tree, so the new agent never finds it there.
        if !chat_has_keys(chats, app)
            && let Some(file) = app.wanted_handoff()
            && let Ok(text) = std::fs::read_to_string(&file)
        {
            let _ = std::fs::remove_file(&file);
            app.handoff_written(text);
            is_stale = true;
        }
        while let Ok((path, diff)) = diffs.results.try_recv() {
            is_stale = true;
            app.diff_loaded(path, diff);
        }
        if let Some((path, base)) = app.wanted_diff() {
            diffs.request(path, base);
        }
        while let Ok((path, pr)) = prs.try_recv() {
            is_stale = true;
            app.pr_loaded(path, pr);
        }
        if let Some((path, branch, plugin)) = app.wanted_pr() {
            let done = prs_done.clone();
            std::thread::spawn(move || {
                let pr = ship::view(&plugin, &path, &branch);
                let _ = done.send((path, pr));
            });
            is_stale = true;
        }
        // The issues the trees work on, and the edits made to them here.
        if was_issues && !app.is_issues {
            app.tree_issues.read_again();
        }
        while let Ok(read) = issue_reads.try_recv() {
            is_stale = true;
            match read {
                IssueRead::All(read) => app.tree_issues.apply(read),
                IssueRead::One(key, read) => app.tree_issues.apply_detail(key, read),
                IssueRead::Project(key, read) => app.apply_project_read(key, read),
                IssueRead::Ranked(read) => app.ranking.apply(read),
            }
        }
        while let Some(answered) = editor.answered() {
            is_stale = true;
            if answered.checkout == checkout {
                app.edit_answered(answered.asked, answered.said);
            } else if let Some(why) = answered.failed() {
                app.message = Some(why);
            }
        }
        if !chat_has_keys(chats, app)
            && app.can_reopen_comment()
            && let Some(refused) = editor.take_unposted(checkout)
        {
            app.reopen_comment(refused);
            is_stale = true;
        }
        if let Some(wanted) = app.wanted_issues() {
            let done = issue_reads_done.clone();
            let here = checkout.to_path_buf();
            std::thread::spawn(move || {
                let at = Instant::now();
                let read = tree_issues::read(wanted, at, |name| tickets::named(name, &here));
                let _ = done.send(IssueRead::All(read));
            });
        }
        // Ranked only while the panels show [3], since a ranking asks a model.
        if app.shows_panels() && !app.is_issues && !app.is_plan && app.ranking.wanted() {
            let done = issue_reads_done.clone();
            let here = checkout.to_path_buf();
            let last = app.ranking.answer.clone();
            std::thread::spawn(move || {
                let read = tickets::named(None, &here)
                    .and_then(|backend| ranking::read(backend.as_ref(), last));
                let _ = done.send(IssueRead::Ranked(read));
            });
        }
        if let Some(key) = app.wanted_detail() {
            let done = issue_reads_done.clone();
            let here = checkout.to_path_buf();
            std::thread::spawn(move || {
                let read = tickets::named(key.source.as_deref(), &here)
                    .and_then(|backend| backend.detail(&key.id))
                    .map(Box::new);
                let _ = done.send(IssueRead::One(key, read));
            });
        }
        if app.is_issues {
            match issues.as_mut() {
                None => match tickets::backends(checkout) {
                    Ok((backends, Ok(at))) => {
                        *issues = Some(issues::Screen::new(backends, at, tickets::views()));
                    }
                    Ok((backends, Err(why))) => {
                        *issues = Some(issues::Screen::without_source(
                            backends,
                            why,
                            tickets::views(),
                        ));
                    }
                    Err(err) => {
                        app.is_issues = false;
                        app.message = Some(err);
                    }
                },
                Some(screen) if !was_issues => screen.open(),
                Some(_) => {}
            }
            if let Some(screen) = issues.as_mut() {
                // Set before the keys that follow, as the screen is drawn.
                let size = term.size()?;
                let is_panels = ui::issues_on_panels(app, Rect::new(0, 0, size.width, size.height));
                screen.set_panels(is_panels);
                if let Some(id) = app.open_issue.take() {
                    screen.show_issue(&id);
                }
                if let Some(tree) = app.choose_issue_for.take() {
                    screen.choose_issue(format!("the issue tree {tree} works on"));
                }
                is_stale |= screen.poll();
                // [3] follows the issue in [1], its project read behind
                // the screen so the cursor never waits on it.
                match screen.current() {
                    None if !screen.is_issue_unread() => app.lose_project(),
                    issue => app.follow_project(screen.source_name(), issue),
                }
                screen.set_project(app.project_ids());
                if is_panels && let Some(key) = app.wanted_project() {
                    let done = issue_reads_done.clone();
                    let here = checkout.to_path_buf();
                    std::thread::spawn(move || {
                        let read = tickets::named(Some(&key.0), &here)
                            .and_then(|backend| planned::project(&*backend, &key.1));
                        let _ = done.send(IssueRead::Project(key, read));
                    });
                }
                // Asked only once an image is wanted, since a terminal that
                // never answers holds the screen up while it is asked.
                if screen.wants_terminal_asked() {
                    screen.ask_terminal_for_images();
                    is_stale = true;
                }
                if let Some(text) = screen.take_editor() {
                    refresher.set_paused(true);
                    let edited = edit_in_editor(term, &text);
                    refresher.set_paused(false);
                    screen.edited(edited);
                    is_stale = true;
                }
            }
        }
        was_issues = app.is_issues;
        // An open issue takes the mouse, for its links and the wheel, and
        // the list does where it wants it; a chat
        // captures it on its own, and gives it back when it closes.
        if chat_has_keys(chats, app) {
            is_issue_mouse = false;
        } else {
            let wants = if app.is_issues {
                !app.is_help && issues.as_ref().is_some_and(|s| s.wants_mouse())
            } else {
                app.wants_mouse()
            };
            if wants != is_issue_mouse {
                if wants {
                    execute!(io::stdout(), EnableMouseCapture)?;
                } else {
                    execute!(io::stdout(), DisableMouseCapture)?;
                }
                is_issue_mouse = wants;
            }
        }
        if app.is_quitting && app.active_jobs() == 0 {
            return Ok(Exit::Quit);
        }
        if let Some(result) = starting_scratch.as_ref().and_then(|r| r.try_recv().ok()) {
            starting_scratch = None;
            is_stale = true;
            match result {
                // Esc while it started leaves it for C to open.
                Ok(chat) if app.opening.is_none() && !is_planning => {
                    app.message = Some(format!("{} is ready; C opens it", chat.name));
                }
                // A planning chat's joins Plan's list, to open from there.
                Ok(chat) if app.opening.is_none() => {
                    let chats = scratch::planning(checkout);
                    let said = if app.is_plan {
                        app.open_plan(chats);
                        "Enter on it opens it"
                    } else {
                        app.plan_chats = chats;
                        "it is on Plan"
                    };
                    app.message = Some(format!("{} is ready; {said}", chat.name));
                }
                Ok(chat) => {
                    app.opening = None;
                    // A planning chat joins the Plan screen's list, and goes
                    // under its cursor.
                    if app.is_plan {
                        app.plan_wanted = Some(chat.job.clone());
                        app.open_plan(scratch::planning(checkout));
                    }
                    open_chat(
                        term,
                        app,
                        chats,
                        &chat.attach(),
                        chat.name,
                        app::SCRATCH.into(),
                    )?;
                    // A planning chat is ready to type to.
                    if app.is_plan {
                        app.insert_in_window();
                    }
                }
                // Said in the list it was asked from, whole, since the bar
                // would cut it short.
                // A planning chat's on the bar, wherever you are by now.
                Err(err) if is_planning => {
                    app.opening = None;
                    app.message = Some(format!("could not start a planning chat: {err}"));
                }
                Err(err) => {
                    app.opening = None;
                    app.open_scratch_menu(scratch::list());
                    if let Some(menu) = app.scratch_menu.as_mut() {
                        menu.error = Some(format!("could not start a scratch chat: {err}"));
                    }
                }
            }
        }
        opening_urls.retain(|(pending, from_issues)| {
            let Some(said) = pending.poll() else {
                return true;
            };
            match issues.as_mut().filter(|_| *from_issues) {
                Some(screen) => screen.say(said),
                None => app.message = Some(said),
            }
            is_stale = true;
            false
        });
        if let Some(share) = &sharing
            && let Some(shared) = share.poll()
        {
            // A public link is for handing to someone, so it goes straight
            // to the clipboard.
            if share.is_public
                && let Ok(url) = &shared
            {
                app.message = Some(match actions::copy(url) {
                    Ok(()) => "link copied".to_string(),
                    Err(err) => format!("{err:#}"),
                });
            }
            app.set_shared(share.port, shared);
            sharing = None;
            // The PORTS column marks what is shared, so it reads it back
            // rather than waiting out the tick.
            refresher.refresh_shares();
            is_stale = true;
        }
        unsharing.retain(|result| match result.try_recv() {
            Ok(said) => {
                app.message = Some(said);
                refresher.refresh_shares();
                is_stale = true;
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        removing_scratch.retain(|result| match result.try_recv() {
            Ok(Ok(name)) => {
                app.message = Some(format!("deleted {name}"));
                is_stale = true;
                false
            }
            Ok(Err(err)) => {
                app.message = Some(format!("could not delete the scratch chat: {err}"));
                is_stale = true;
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        if !chat_has_keys(chats, app)
            && let Some(Outcome::Chat {
                command,
                agent,
                tree,
            }) = app.ready_chat()
        {
            open_chat(term, app, chats, &command, agent, tree)?;
            is_stale = true;
        }
        app.land_pick();
        // Leaving the Plan screen leaves its chat running, off the screen.
        if was_plan && !app.is_plan && chats.open().is_some_and(|c| c.tree == app::SCRATCH) {
            chats.hide();
            leave_window(app)?;
            is_stale = true;
        }
        was_plan = app.is_plan;
        // What the planning chats made, while the Plan screen shows.
        if let Some((chats, made)) = plan_reading.as_ref().and_then(|r| r.try_recv().ok()) {
            plan_reading = None;
            is_stale = true;
            app.apply_plan_read(chats, made);
        }
        if app.is_plan
            && plan_reading.is_none()
            && plan_read_at.is_none_or(|at| at.elapsed() >= PLAN_READ)
        {
            plan_read_at = Some(Instant::now());
            let (done, result) = mpsc::channel();
            let mut chats = app.plan_chats.clone();
            let here = checkout.to_path_buf();
            let transcripts = std::sync::Arc::clone(&transcripts);
            std::thread::spawn(move || {
                for chat in &mut chats {
                    let Some(path) = agents::claude::job_transcript(&chat.job) else {
                        continue;
                    };
                    let found = transcripts
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .new_ids(&path);
                    let fresh: Vec<String> = found
                        .into_iter()
                        .filter(|id| !chat.issues.contains(id))
                        .collect();
                    if !fresh.is_empty() {
                        chat.issues.extend(fresh);
                        let _ = scratch::edit(&chat.record, |kept| {
                            kept.issues.clone_from(&chat.issues);
                        });
                    }
                }
                let made = tickets::own(&here).map(|backend| {
                    let made = chats
                        .iter()
                        .map(|chat| (chat.job.clone(), planned::read(&*backend, &chat.issues)))
                        .collect();
                    (backend.name().to_string(), made)
                });
                let _ = done.send((chats, made));
            });
            plan_reading = Some(result);
        }
        // An agent asking you something gets its chat opened once nothing
        // else is on screen, the next as the last one closes.
        match chats.open() {
            // A chat read in Normal counts as seen, as one typed to does.
            Some(open)
                if chat_has_keys(chats, app)
                    || app.is_window_focused && is_window_chat(open, app) =>
            {
                app.saw_chat(open.command())
            }
            _ => {
                if let Some(Outcome::Chat {
                    command,
                    agent,
                    tree,
                }) = app.next_ask()
                {
                    app.ask_opened = Some(Instant::now());
                    open_chat(term, app, chats, &command, agent, tree)?;
                    is_stale = true;
                }
            }
        }
        // The window under the table follows the cursor: the chat of the
        // tree under it, once the cursor has rested there, so moving down
        // the list opens no chat on the way. Ctrl+Q with nothing open there
        // opens it at once. A chat already open on the window's tree stays,
        // whichever of its agents it is and however the listing has it, so
        // one Enter just started is not closed while it comes up.
        if !chats.open().is_some_and(|c| ui::is_popup_chat(app, c)) {
            let here = if app.is_plan {
                app.plan_chat()
                    .map(|c| (c.record.clone(), app::WindowTab::Chat, None))
            } else {
                let agent = app.window_agent().map(|a| a.name.clone());
                app.window_tree()
                    .map(|t| (t.path.clone(), app.shown_tab(), agent))
            };
            if here != window_wants.0 {
                window_wants = (here, Instant::now());
                // A double is kept as the cursor leaves it, for a restart.
                if app.other.is_some() {
                    app.save_layout();
                }
            }
            let is_rested = app.is_window_focused || window_wants.1.elapsed() >= WINDOW_REST;
            // A planning chat shows once it is rested on and while its
            // session runs: one that stopped starts again only when asked.
            let wanted = match app.plan_chat() {
                Some(_) if app.is_plan && !is_rested => None,
                Some(shown) if app.is_plan => {
                    if plan_running.0 != shown.job || plan_running.1.elapsed() >= OTHER_RETRY {
                        let is_running = agents::claude::running_jobs().contains(&shown.job);
                        plan_running = (shown.job.clone(), Instant::now(), is_running);
                    }
                    plan_running
                        .2
                        .then(|| (shown.attach(), shown.name.clone(), app::SCRATCH.into()))
                }
                None if app.is_plan => None,
                _ => app.window_chat(),
            };
            let is_shown_here = chats.open().is_some_and(|c| is_window_chat(c, app));
            let is_terminal_tab = app.is_plan
                || matches!(
                    app.shown_tab(),
                    app::WindowTab::Chat | app::WindowTab::Shell
                );
            if app.is_window_focused && is_terminal_tab && wanted.is_none() && !is_shown_here {
                leave_window(app)?;
            }
            if !is_shown_here {
                if chats.open().is_some() {
                    chats.hide();
                    is_stale = true;
                }
                if let Some(wanted) = wanted.filter(|_| is_rested) {
                    show_in_window(term, app, chats, wanted)?;
                    is_stale = true;
                }
            }
            if is_rested {
                app.sync_window();
            }
            // The second window of a double shows its chat or shell live,
            // run behind the one with the keys; one that will not start is
            // tried again every OTHER_RETRY rather than on every pass.
            if let Some((command, agent, tree)) = app.other_chat()
                && chats.running(&command).is_none()
                && (other_tried.0.as_ref() != Some(&command)
                    || other_tried.1.elapsed() >= OTHER_RETRY)
            {
                let size = chat_size(term, app)?;
                let hints = app.other_plugin().and_then(plugin::screen_of);
                if chats
                    .run_behind(&command, size, (agent, tree), hints)
                    .is_ok()
                {
                    is_stale = true;
                }
                other_tried = (Some(command), Instant::now());
            }
        }
        let pumped = chats.pump();
        is_stale |= pumped.is_stale;
        if let Some((agent, tree)) = pumped.delivered.last() {
            app.message = Some(match pumped.delivered.len() {
                1 => format!("sent to {agent} in {tree}"),
                n => format!("sent to {n} agents"),
            });
            is_stale = true;
        }
        for (agent, tree) in &pumped.delivered {
            if tree == app::SCRATCH
                && let Some((record, asked)) = app.plan_delivered(agent)
            {
                let _ = scratch::edit(&record, |kept| kept.asked = Some(asked));
            }
        }
        if let Some((agent, tree, why)) = pumped.failed.first() {
            app.message = Some(format!("not sent to {agent} in {tree}: {why}"));
            is_stale = true;
        }
        for (agent, tree, _) in &pumped.failed {
            if tree == app::SCRATCH {
                app.plan_undelivered(agent);
            }
            app.handoff_unsent(agent, tree);
        }
        if let Some((agent, _)) = &pumped.kept {
            app.message = Some(format!("kept in {agent}'s chat; Ctrl+Q leaves it"));
        }
        if let Some((agent, tree)) = pumped.ended {
            if app.is_window_focused || ui::is_popup(app, &agent, &tree) {
                chat_closed(app, &agent, &tree)?;
            }
            is_stale = true;
        }
        // A resize, or the windows split or joined, changes the room a chat
        // has, before it is drawn there.
        let sizes = (chat_size(term, app)?, popup_size(term)?);
        if chat_sized != Some(sizes) {
            let ((rows, cols), (popup_rows, popup_cols)) = sizes;
            chats.resize(rows, cols);
            let size = term.size()?;
            let screen = Rect::new(0, 0, size.width, size.height);
            if let Some(open) = chats
                .open_mut()
                .filter(|c| ui::floats(app, ui::is_popup_chat(app, c), screen))
            {
                open.resize(popup_rows, popup_cols);
            }
            chat_sized = Some(sizes);
        }
        if let Some(at) = restarting {
            if at.elapsed() >= RESTART_SHOWN {
                return Ok(Exit::Restart);
            }
            app.say_restarting(at.elapsed());
            // The Issues screen draws a bar of its own.
            if let (Some(screen), Some(said)) = (issues.as_mut(), app.message.clone()) {
                screen.say(said);
            }
            is_stale = true;
        }
        let is_held_back = is_spinning && event::poll(Duration::ZERO)?;
        if (is_stale && !is_held_back) || drawn_at.elapsed() >= REDRAW {
            let size = term.size()?;
            app.window_rows = ui::window_chat_area(app, Rect::new(0, 0, size.width, size.height))
                .map_or(0, |area| area.height);
            app.measure_usage(ui::usage_overflow(
                app,
                Rect::new(0, 0, size.width, size.height),
            ));
            app.show_usage(ui::has_usage_column(
                app,
                Rect::new(0, 0, size.width, size.height),
            ));
            app.show_panels(ui::has_panels(
                app,
                Rect::new(0, 0, size.width, size.height),
            ));
            app.hold_cursors();
            // The window's chat asking a question, for number keys to answer.
            app.dialog = chats
                .open()
                .filter(|c| app.is_window_focused && is_window_chat(c, app))
                .and_then(|c| {
                    let text = c.screen().contents();
                    (chat::input(&text, c.hints()?) == chat::Input::Dialog)
                        .then(|| serve::answer::choices(&text))
                        .flatten()
                });
            // Or a draft in its box, which Enter sends.
            app.is_draft_shown = chats
                .open()
                .filter(|c| app.is_window_focused && is_window_chat(c, app))
                .and_then(|c| Some(chat::input(&c.screen().contents(), c.hints()?)))
                .is_some_and(|input| matches!(input, chat::Input::Holding(_)));
            let other = app
                .other_chat()
                .and_then(|(command, ..)| chats.running(&command));
            term.draw(|frame| ui::draw(frame, app, chats.open(), other, issues.as_ref()))?;
            is_stale = false;
            drawn_at = Instant::now();
        }
        if queued.is_empty()
            && !event::poll(if chat_has_keys(chats, app) {
                CHAT_TICK
            } else {
                TICK
            })?
        {
            continue;
        }
        // A key or a resize: either way the screen is drawn again.
        let was_stale = is_stale;
        is_stale = true;
        let event = chat::as_ctrl_q(chat::read_event(&mut queued)?);
        is_spinning = matches!(
            &event,
            Event::Mouse(mouse) if matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            )
        );
        // Over the window's chat while the table has the keys, the wheel
        // scrolls it and a click gives it the keys.
        if let &Event::Mouse(mouse) = &event
            && !chat_has_keys(chats, app)
            && let Some(open) = chats.open_mut()
        {
            let size = term.size()?;
            let area = ui::window_chat_area(app, Rect::new(0, 0, size.width, size.height));
            if let Some(area) = area.filter(|a| a.contains(Position::new(mouse.column, mouse.row)))
            {
                match mouse.kind {
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                        open.send_mouse(mouse, area);
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        app.insert_in_window();
                        execute!(io::stdout(), EnableMouseCapture)?;
                    }
                    _ => {}
                }
                continue;
            }
        }
        if chat_has_keys(chats, app)
            && let Some(open) = chats.open_mut()
        {
            let size = term.size()?;
            let is_popup = ui::floats(
                app,
                ui::is_popup_chat(app, open),
                Rect::new(0, 0, size.width, size.height),
            );
            let mut is_list_click = false;
            match &event {
                &Event::Key(key) if key.kind != KeyEventKind::Release => {
                    // Ctrl+F zooms the windows from an agent's chat; a shell
                    // keeps it, as cursor-forward and page down.
                    // From a tree's chat only: the assistant's and a scratch
                    // chat's popups belong to no tree, and would cover a
                    // command's dialog.
                    // The Plan screen's has no tree either.
                    let is_trees = !is_popup && !app.is_plan;
                    if chat::is_palette(key) && is_trees && open.agent != app::SHELL {
                        app.open_palette();
                    } else if chat::is_zoom(key)
                        && !app.is_plan
                        && !ui::is_popup_chat(app, open)
                        && open.agent != app::SHELL
                    {
                        app.toggle_zoom(app::Zoom::Windows);
                    } else if key.code == KeyCode::Esc
                        && key.modifiers.is_empty()
                        && !is_popup
                        && open.is_esc_free()
                    {
                        // Esc with nothing to clear or interrupt stops typing,
                        // as Ctrl+Q does, so ← and the panel keys work again.
                        app.is_inserting = false;
                    } else if is_trees && app.shows_panels() && open.would_leave(key) {
                        // ← with nothing typed goes to [2] Trees, left of
                        // the window, as it does from the window in Normal.
                        app.is_inserting = false;
                        app.is_window_focused = false;
                        app.panel = app::Panel::Trees;
                    } else if chat::is_exit(key) && !is_popup {
                        // Ctrl+Q drops Insert to Normal, the window keeping
                        // the keys and the mouse, for the wheel and a click.
                        app.is_inserting = false;
                    } else if chat::is_exit(key) && !ui::is_popup_chat(app, open) {
                        // A tree's chat floating over the Issues screen or a
                        // short terminal has no Normal to drop to on screen.
                        app.cycle_keys();
                        if !app.is_window_focused {
                            leave_window(app)?;
                        }
                    } else if chat::is_exit(key) {
                        let (agent, tree) = (open.agent.clone(), open.tree.clone());
                        chats.hide();
                        chat_closed(app, &agent, &tree)?;
                    } else if chat::is_next(key) && !app.is_plan {
                        let from = open.tree.clone();
                        if let Some(Outcome::Chat {
                            command,
                            agent,
                            tree,
                        }) = app.next_chat(&from)
                        {
                            chats.hide();
                            open_chat(term, app, chats, &command, agent, tree)?;
                        }
                    } else {
                        if is_window_chat(open, app) {
                            app.typed_in_window();
                        }
                        open.send_key(key);
                    }
                }
                Event::Paste(text) => {
                    if is_window_chat(open, app) {
                        app.typed_in_window();
                    }
                    open.paste(text);
                }
                &Event::Mouse(mouse) => {
                    let size = term.size()?;
                    let screen = Rect::new(0, 0, size.width, size.height);
                    let area = if is_popup {
                        Some(popup::chat(screen))
                    } else {
                        ui::window_chat_area(app, screen)
                    };
                    let is_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
                    let is_over =
                        area.is_some_and(|a| a.contains(Position::new(mouse.column, mouse.row)));
                    // A click outside the window gives the table the keys,
                    // and lands there as a click on the list.
                    is_list_click = !is_popup && is_click && !is_over;
                    if is_list_click {
                        leave_window(app)?;
                    } else if !is_over {
                        // The wheel over the list does nothing.
                        is_stale = was_stale;
                    } else if let Some(area) = area {
                        open.send_mouse(mouse, area);
                    }
                }
                _ => {}
            }
            if !is_list_click {
                continue;
            }
        }
        let outcome = if let Event::Mouse(mouse) = event {
            if let Some(screen) = issues.as_mut().filter(|_| app.is_issues) {
                screen.handle_mouse(mouse);
                is_stale = true;
                continue;
            }
            let size = term.size()?;
            let screen = Rect::new(0, 0, size.width, size.height);
            let is_wheel = matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            );
            if is_wheel
                && ui::window_chat_area(app, screen)
                    .is_some_and(|a| a.contains(Position::new(mouse.column, mouse.row)))
            {
                app.wheel_window(mouse.kind == MouseEventKind::ScrollDown);
                continue;
            }
            if is_wheel && ui::is_on_usage(app, screen, mouse) {
                app.wheel_usage(mouse.kind == MouseEventKind::ScrollDown);
                continue;
            }
            // A click on the Usage column gives it the keys, and a click
            // anywhere else takes them from it, once nothing floats over it.
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) && !ui::is_floating(app) {
                let is_on = ui::is_on_usage(app, screen, mouse);
                app.click_usage(is_on);
                if is_on {
                    continue;
                }
            }
            match ui::click(app, screen, mouse) {
                Some(outcome) => outcome,
                None => {
                    // The wheel over the list does nothing.
                    is_stale = was_stale || mouse.kind == MouseEventKind::Down(MouseButton::Left);
                    continue;
                }
            }
        } else {
            if let Event::Paste(text) = &event {
                match issues.as_mut().filter(|_| app.is_issues) {
                    Some(screen) => screen.paste(text),
                    None => app.paste(text),
                }
                continue;
            }
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            // treetop's help over the Issues panels closes on any key, as
            // it does over its own.
            if app.is_issues && app.is_help {
                app.is_help = false;
                continue;
            }
            let on_issues = issues
                .as_mut()
                .filter(|_| app.is_issues && app.prompt.is_none());
            // U or F5 restarts from the Issues screen too, unless it takes text.
            let is_restart = matches!(key.code, KeyCode::Char('U') | KeyCode::F(5))
                && on_issues.as_ref().is_some_and(|s| !s.is_typing());
            match on_issues {
                Some(_) if is_restart => app.restart(),
                Some(screen) => match screen.handle_key(key) {
                    issues::Action::None => Outcome::Continue,
                    issues::Action::Back => {
                        app.is_issues = false;
                        app.stop_attaching();
                        Outcome::Continue
                    }
                    issues::Action::Quit => app.quit(),
                    issues::Action::Pick(issue) => {
                        app.pick(issue.id, screen.source_name().to_string())
                    }
                    issues::Action::PickFromProject(id) => {
                        match app.pick_from_project(&id, screen.source_name().to_string()) {
                            Ok(outcome) => outcome,
                            Err(why) => {
                                screen.say(why);
                                Outcome::Continue
                            }
                        }
                    }
                    issues::Action::Ask(context) => {
                        app.open_ask(Some(context));
                        Outcome::Continue
                    }
                    issues::Action::Attach(issue) => {
                        if let Some((tree, record)) =
                            app.attach(issue.id, screen.source_name().to_string())
                            && let Err(err) = sidecar::write(&tree, &record)
                        {
                            app.message = Some(format!("could not record the issue: {err}"));
                        }
                        Outcome::Continue
                    }
                    issues::Action::Help => {
                        app.is_help = true;
                        Outcome::Continue
                    }
                    issues::Action::Open(url) => {
                        let opening = actions::open_url(&url);
                        screen.say(opening.said_now());
                        if let actions::Opening::Pending(pending) = opening {
                            opening_urls.push((pending, true));
                        }
                        Outcome::Continue
                    }
                },
                None => app.handle_key(key),
            }
        };
        match outcome {
            Outcome::Continue => {}
            Outcome::Quit => return Ok(Exit::Quit),
            Outcome::Workspaces => app.open_picker(choices()),
            Outcome::FindRepos => app.open_adder(repos()),
            Outcome::Scratches => app.open_scratch_menu(scratch::list()),
            Outcome::Plan => {
                app.open_plan(scratch::planning(checkout));
                // Read at once on coming to Plan.
                plan_read_at = None;
            }
            Outcome::NewPlan => {
                app.opening = Some(Opening {
                    agent: "a planning chat".into(),
                    tree: app::SCRATCH.into(),
                    key: None,
                    failed: None,
                    leases: false,
                    side: None,
                });
                let (done, result) = mpsc::channel();
                let here = checkout.to_path_buf();
                std::thread::spawn(move || {
                    let _ = done.send(scratch::start(Some(&here)));
                });
                starting_scratch = Some(result);
                is_planning = true;
            }
            Outcome::NewScratch => {
                app.opening = Some(Opening {
                    agent: "a scratch chat".into(),
                    tree: app::SCRATCH.into(),
                    key: None,
                    failed: None,
                    leases: false,
                    side: None,
                });
                let (done, result) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = done.send(scratch::start(None));
                });
                starting_scratch = Some(result);
                is_planning = false;
            }
            Outcome::RemoveScratch(chat) => {
                let (done, result) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = done.send(scratch::remove(&chat).map(|()| chat.name));
                });
                removing_scratch.push(result);
            }
            Outcome::Switch(path) => return Ok(Exit::Switch(path)),
            Outcome::Forget(path) => workspaces::forget(&path),
            Outcome::Edit(asked) => editor.send(checkout, asked),
            Outcome::Restart => {
                restarting.get_or_insert_with(Instant::now);
            }
            Outcome::Update => {
                app.is_updating = true;
                let (done, result) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ =
                        done.send(update::install(None, &mut |_| {}).map_err(|e| format!("{e:#}")));
                });
                updating = Some(result);
            }
            Outcome::Chat {
                command,
                agent,
                tree,
            } => open_chat(term, app, chats, &command, agent, tree)?,
            Outcome::TypeTo {
                command,
                agent,
                tree,
            } => {
                open_chat(term, app, chats, &command, agent, tree)?;
                if chats
                    .open()
                    .is_some_and(|c| c.command() == command.as_slice())
                {
                    app.insert_in_window();
                }
            }
            Outcome::ScrollChat(lines) => {
                let size = term.size()?;
                let area = ui::window_chat_area(app, Rect::new(0, 0, size.width, size.height));
                if let Some(area) = area
                    && let Some(open) = chats.open_mut().filter(|c| is_window_chat(c, app))
                {
                    open.scroll(lines, area);
                }
            }
            Outcome::Record { path, record } => {
                if let Err(err) = sidecar::write(&path, &record) {
                    app.message = Some(format!("could not record it: {err}"));
                }
            }
            // Only while the dialog is still there: one gone since the
            // screen was drawn would take the number as typing.
            Outcome::Answer(key) => {
                if let Some(open) = chats.open_mut().filter(|c| {
                    c.hints().is_some_and(|hints| {
                        chat::input(&c.screen().contents(), hints) == chat::Input::Dialog
                    })
                }) {
                    open.send_key(event::KeyEvent::from(event::KeyCode::Char(key)));
                }
            }
            Outcome::Records(records) => {
                for (path, record) in records {
                    if let Err(err) = sidecar::write(&path, &record) {
                        app.message = Some(format!("could not record it: {err}"));
                    }
                }
            }
            Outcome::OpenUrl(url) => {
                let opening = actions::open_url(&url);
                app.message = Some(opening.said_now());
                if let actions::Opening::Pending(pending) = opening {
                    opening_urls.push((pending, false));
                }
            }
            Outcome::Share { port, is_public } => {
                let config = config::load().unwrap_or_default();
                sharing = Some(if is_public {
                    phone::publish(&config.publish, port)
                } else {
                    phone::start(&config.share, port)
                });
            }
            Outcome::Unshare(port) => {
                let unpublish = config::load().map(|c| c.unpublish).unwrap_or_default();
                unsharing.push(phone::unshare(&unpublish, port));
            }
            Outcome::Browse { port, tree } => {
                let opening = actions::browse(port, &tree);
                app.message = Some(opening.said_now());
                if let actions::Opening::Pending(pending) = opening {
                    opening_urls.push((pending, false));
                }
            }
            Outcome::Enter(tree) if tmux::is_inside() => {
                app.message = Some(tmux::open(&tree).unwrap_or_else(|err| format!("{err:#}")));
            }
            Outcome::Enter(tree) => {
                leave_screen()?;
                refresher.set_paused(true);
                actions::shell(&tree.path);
                refresher.set_paused(false);
                *term = enter_screen()?;
                refresher.refresh();
            }
            Outcome::Send { to, text } => {
                // Plan's `S` makes issues: read for them at the next look.
                if app.is_plan {
                    plan_read_at = None;
                }
                send(term, app, chats, &worker, to, &text)?;
            }
            Outcome::Editor => {
                let text = app
                    .prompt
                    .as_ref()
                    .map(|p| p.text.clone())
                    .unwrap_or_default();
                let edited = edit_in_editor(term, &text);
                match (edited, app.prompt.as_mut()) {
                    (Ok(edited), Some(prompt)) => {
                        prompt.text = edited.trim_end().to_string();
                        prompt.is_from_top = true;
                    }
                    (Err(err), _) => app.message = Some(format!("could not edit it: {err}")),
                    (Ok(_), None) => {}
                }
            }
            Outcome::Queue(jobs) => {
                for job in jobs {
                    worker.push(job);
                }
            }
        }
    }
}

/// The repository to open: the one `start` is in, else, for the screen, the
/// workspace opened most recently, so treetop opens from anywhere.
fn checkout_for(start: &Path, is_screen: bool) -> Result<PathBuf> {
    match pool::main_checkout(start) {
        Ok(checkout) => Ok(checkout),
        Err(err) => match workspaces::list().into_iter().next() {
            Some(last) if is_screen => Ok(last.checkout),
            _ => Err(err),
        },
    }
}

/// Shows the pool of `checkout`, and of each workspace `w` switches to,
/// until treetop quits, opening on the Issues screen when `is_issues`. Each
/// switch starts the pool's clocks and worker afresh; ending the old pool's
/// chat clients leaves its agents running, and its shells keep running for
/// coming back. Returns the workspace to restart on, when `U` asked for the
/// newer treetop.
fn show(
    term: &mut Term,
    start: PathBuf,
    mut checkout: PathBuf,
    is_issues: bool,
    editor: &mut tree_issues::Editor,
) -> Result<Option<PathBuf>> {
    let mut here = Some(start);
    let mut is_issues = is_issues;
    // What was still to be sent in the workspace left, for the bar of the next.
    let mut unsent = None;
    let mut chats = Chats::default();
    // What each workspace showed when it was left, put back on coming back.
    let mut kept: HashMap<PathBuf, Left> = HashMap::new();
    loop {
        std::env::set_current_dir(&checkout)?;
        workspaces::record(&checkout);
        let mut app = App::new(here.take());
        app.is_in_tmux = tmux::is_inside();
        app.checkout = checkout.clone();
        app.user = branch::user();
        app.scratch_root = scratch::root();
        if let Some(file) = state::asked_file(&checkout) {
            app.keep_asked_in(file);
        }
        app.look = config::load().map(|c| c.layout).unwrap_or_default();
        // As the first draw will have it, so the cursor is placed by it.
        let size = term.size()?;
        app.show_panels(ui::has_panels(
            &app,
            Rect::new(0, 0, size.width, size.height),
        ));
        // For the planning chats' count on every screen.
        app.plan_chats = scratch::planning(&checkout);
        // The panels layout shows one tree, so a double kept from the table
        // waits in its file for it.
        if app.look == config::Look::Table
            && let Some(file) = state::layout_file(&checkout)
        {
            app.keep_layout_in(file);
        }
        app.message = unsent.take();
        app.ship_plugins = ship::plugins(&checkout).0;
        let mut was = kept.remove(&checkout).unwrap_or_default();
        if let Some(mut cached) = cache::read(&checkout) {
            cached.insert(0, pool::main_tree(&checkout));
            app.set_cached(cached);
        }
        if let Some(view) = was.view.take() {
            app.restore(view);
        }
        app.is_issues |= std::mem::take(&mut is_issues);
        let exit = run(
            term,
            &mut app,
            &checkout,
            &mut chats,
            editor,
            &mut was.issues,
        );
        if matches!(exit, Ok(Exit::Switch(..))) {
            let left = workspaces::name(&checkout);
            let mut to = Vec::new();
            for (agent, tree) in chats.unsent() {
                to.push(format!("{agent} in {left}:{tree}"));
            }
            unsent = (!to.is_empty()).then(|| {
                format!(
                    "not sent to {}, you switched workspace first",
                    to.join(" or ")
                )
            });
        }
        match exit? {
            Exit::Quit => return Ok(None),
            Exit::Switch(next) => {
                chats.switch(&checkout, &next);
                let left = Left {
                    view: Some(app.view()),
                    issues: was.issues,
                };
                kept.insert(checkout, left);
                checkout = next;
            }
            Exit::Restart => return Ok(Some(checkout)),
        }
    }
}

fn main() -> Result<()> {
    let start = std::env::current_dir()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(answer) = cli::answer_anywhere(&args) {
        println!("{answer}");
        return Ok(());
    }
    if let [command, name] = args.as_slice()
        && command == "plugin"
    {
        return builtin::serve(name);
    }
    // Claude Code runs its hooks wherever a session stands, in a repository
    // or not.
    if let [command, event] = args.as_slice()
        && command == "hook"
    {
        return hook::run(event);
    }
    // `treetop update` needs no repository, since it replaces the binary.
    if let [command, rest @ ..] = args.as_slice()
        && command == "update"
        && rest.len() <= 1
    {
        return update::run(rest.first().map(String::as_str));
    }
    // `treetop serve` serves the pool treetop would open here, as the
    // screen does from outside any repository.
    if let [command, rest @ ..] = args.as_slice()
        && command == "serve"
    {
        if rest == ["--uninstall"] {
            return serve::uninstall();
        }
        let checkout = checkout_for(&start, true)?;
        std::env::set_current_dir(&checkout)?;
        return serve::run(rest, checkout);
    }
    // `treetop issues` opens the screen on the Issues screen.
    let is_issues = args == ["issues"];
    let checkout = checkout_for(&start, args.is_empty() || is_issues)?;
    std::env::set_current_dir(&checkout)?;
    if !args.is_empty() && !is_issues {
        return cli::run(&args, &checkout, &start);
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = leave_screen();
        default_hook(info);
    }));

    let mut term = enter_screen()?;
    // Kept across a switch, so a change made just before one still goes, and
    // waited for before quitting.
    let mut editor = tree_issues::Editor::spawn(tickets::named);
    let result = show(&mut term, start, checkout, is_issues, &mut editor);
    leave_screen()?;
    for answered in editor.finish() {
        if let Some(why) = answered.failed() {
            eprintln!("treetop: {why}");
        }
        if let Some(text) = answered.unposted() {
            eprintln!("{text}");
        }
    }
    match result? {
        Some(workspace) => restart(&workspace),
        None => Ok(()),
    }
}

/// Becomes the treetop installed over this one, opened on `workspace`. Only
/// returns when it could not start.
#[cfg(windows)]
fn restart(workspace: &Path) -> Result<()> {
    // Windows cannot replace a running process: run the new treetop in this
    // console and leave with its exit code once it closes.
    // With no newer build, this one runs again, afresh.
    let exe = match update::is_replaced() {
        Some(build) => update::stage(&build)?,
        None => std::env::current_exe().context("finding the running binary")?,
    };
    let status = std::process::Command::new(&exe)
        .current_dir(workspace)
        .status()
        .with_context(|| format!("starting {}", exe.display()))?;
    std::process::exit(status.code().unwrap_or(1));
}

#[cfg(unix)]
fn restart(workspace: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    let exe = match update::is_replaced() {
        Some(exe) => exe,
        None => std::env::current_exe().context("finding the running binary")?,
    };
    let err = std::process::Command::new(&exe)
        .current_dir(workspace)
        .exec();
    Err(err).with_context(|| format!("starting {}", exe.display()))
}
