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
mod clipboard;
mod coderabbit;
mod config;
mod diff;
mod dispatch;
mod github_plugin;
mod guard;
mod handoff;
mod hook;
mod issue_chat;
mod jobs;
mod keel;
mod keeper;
mod keys;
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
    Event, KeyEventKind, MouseButton, MouseEventKind,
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
/// The tick while a chat is open, so what is typed echoes without a lag.
const CHAT_TICK: Duration = Duration::from_millis(16);
/// How long the cursor rests on a tree before the window
/// opens its chat, so moving down the list starts no chat on the way.
const WINDOW_REST: Duration = Duration::from_millis(300);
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

/// The size of the terminal a tree's chat runs in: the window, under its
/// tab bar. Where the screen is too short for that window,
/// the size a popup chat gets.
fn chat_size(term: &Term, app: &App) -> Result<(u16, u16)> {
    let size = term.size()?;
    let screen = Rect::new(0, 0, size.width, size.height);
    Ok(match ui::window_chat_area(app, screen) {
        Some(area) => (area.height.max(1), area.width.max(1)),
        None => popup_size(term)?,
    })
}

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
            .is_some_and(|chat| ui::is_popup_chat(chat) || app.is_inserting())
}

/// The chat open is the one the window's tab shows for its tree: its
/// agent's on the chat tab, whichever agent, and its shell on the shell tab.
fn is_window_chat(chat: &Chat, app: &App) -> bool {
    let is_here = app.window_tree().map(|t| t.name.as_str()) == Some(chat.tree.as_str());
    let is_shell = chat.agent == app::SHELL;
    is_here
        && match app.shown_tab() {
            app::WindowTab::Chat => !is_shell,
            app::WindowTab::Shell => is_shell,
            _ => false,
        }
}

/// A chat starting off the screen's thread, with what it was started on,
/// so it can start again once Claude Code trusts its folder.
struct Starting {
    result: mpsc::Receiver<Result<scratch::Scratch, scratch::StartError>>,
    /// A planning chat's workspace; None for a scratch chat.
    checkout: Option<PathBuf>,
    brief: Option<scratch::Brief>,
    /// You were asked to trust the folder already, so not again.
    has_asked: bool,
}

impl Starting {
    fn spawn(checkout: Option<PathBuf>, brief: Option<scratch::Brief>, has_asked: bool) -> Self {
        let (done, result) = mpsc::channel();
        let (here, on) = (checkout.clone(), brief.clone());
        std::thread::spawn(move || {
            let _ = done.send(scratch::start(here.as_deref(), on.as_ref()));
        });
        Self {
            result,
            checkout,
            brief,
            has_asked,
        }
    }
}

/// Starts a planning chat for the workspace at `checkout` off the screen's
/// thread, an issue chat on `brief` when there is one, showing it on its way;
/// the chat comes back on the receiver once it runs.
fn start_planning(app: &mut App, checkout: &Path, brief: Option<scratch::Brief>) -> Starting {
    app.opening = Some(Opening {
        agent: if brief.is_some() {
            "an issue chat"
        } else {
            "a planning chat"
        }
        .into(),
        tree: app::SCRATCH.into(),
        key: None,
        failed: None,
        leases: false,
    });
    Starting::spawn(Some(checkout.to_path_buf()), brief, false)
}

/// Says whole `why` a chat could not start: a planning chat's in its popup,
/// until Esc; a scratch chat's in the list it was asked from, since the bar
/// would cut it short.
fn start_failed(app: &mut App, is_planning: bool, why: impl std::fmt::Display) {
    if !is_planning {
        app.opening = None;
        app.open_scratch_menu(scratch::list());
        if let Some(menu) = app.scratch_menu.as_mut() {
            menu.error = Some(format!("could not start a scratch chat: {why}"));
        }
    } else if let Some(opening) = app.opening.as_mut() {
        opening.failed = Some(format!("could not start {}: {why}", opening.agent));
    }
}

/// Opens an agent's chat with the keys: a tree's in the window, its tree
/// under the cursor, and the assistant's or a scratch one
/// in a popup over treetop. Says why where it could not.
fn open_chat(
    term: &Term,
    app: &mut App,
    chats: &mut Chats,
    command: &[String],
    agent: String,
    tree: String,
) -> Result<()> {
    let is_popup = ui::is_popup(&agent, &tree);
    if !is_popup {
        app.select_tree(&tree);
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

/// Shows the chat of the tree under the cursor in the window, without the
/// keys, once the cursor has rested on it.
fn show_in_window(
    term: &Term,
    app: &App,
    chats: &mut Chats,
    (command, agent, tree): (Vec<String>, String, String),
) -> Result<()> {
    let size = chat_size(term, app)?;
    let hints = app.window_plugin().and_then(plugin::screen_of);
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

/// The window's chat gives the keys back to the panel and keeps running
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
        let hints = recipient.plugin.as_deref().and_then(plugin::screen_of);
        if let Err(err) = chats.deliver(
            &recipient.command,
            text,
            size,
            (recipient.agent, recipient.tree),
            hints,
        ) {
            app.message = Some(format!("could not reach {agent}: {err:#}"));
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
    found.sort_by_key(|c| c.name.to_lowercase());
    found
}

/// A read of the trees' issues: all of them, or one's text and comments.
enum IssueRead {
    All(tree_issues::Read),
    /// [3] Ranked's issues, read and ranked.
    Ranked(std::result::Result<ranking::Read, String>),
    One(
        tree_issues::Key,
        std::result::Result<Box<linear::Detail>, String>,
    ),
    /// The project [3] on the Issues screen shows.
    Project(
        app::ProjectKey,
        std::result::Result<planned::ProjectRead, String>,
    ),
}

fn run(
    term: &mut Term,
    app: &mut App,
    checkout: &Path,
    chats: &mut Chats,
    editor: &mut tree_issues::Editor,
) -> Result<Exit> {
    let refresher = Refresher::spawn(checkout.to_path_buf(), app.trees.clone());
    let worker = Worker::spawn();
    app.base = diff::base(checkout);
    let diffs = diff::Loader::spawn(app.base.clone());
    // Each PR the popup asks for is read on a thread of its own, since a
    // read is a few `gh` calls and the popup stays live meanwhile.
    let (prs_done, prs) = std::sync::mpsc::channel();
    // The Issues screen, made the first time it is shown.
    app.tree_issues.own = tickets::own_name(checkout);
    let (issue_reads_done, issue_reads) = std::sync::mpsc::channel();
    // The issue tab's images, by URL, as read.
    let (pictures_done, pictures) = std::sync::mpsc::channel();
    let mut issues: Option<issues::Screen> = None;
    let mut was_issues = false;
    // Drawn only when something changed, or every REDRAW: drawing the whole
    // screen ten times a second is most of what treetop costs while idle.
    let mut is_stale = true;
    let mut drawn_at = Instant::now();
    let mut keeper = Keeper::default();
    // Whether the mouse is captured for an open issue or the list, apart
    // from a chat's.
    let mut is_issue_mouse = false;
    // The sizes the chats' terminals were last given: the window's, and the
    // popup's for the one open in a popup.
    let mut chat_sized: Option<((u16, u16), (u16, u16))> = None;
    // The tree and tab the window shows, and since when:
    // its chat, diff or PR opens once the cursor has rested there for
    // WINDOW_REST.
    let mut window_wants: (Option<(PathBuf, app::WindowTab)>, Instant) = (None, Instant::now());
    // A scratch chat starting, and those being deleted, off this thread.
    let mut starting_scratch: Option<Starting> = None;
    // The clipboard being read for a paste, off the screen's thread, since
    // its reader can take seconds.
    let mut pasting: Option<mpsc::Receiver<Result<Option<clipboard::Image>, String>>> = None;
    // Events read ahead of a paste on Windows, taken before any new one.
    let mut queued = std::collections::VecDeque::new();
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
            // Processes come every tick, as they carry the check for a newer
            // build; they redraw only when they change what is shown.
            is_stale |= !matches!(update, Update::Processes(_));
            match update {
                Update::ListingStarted => app.start_listing(),
                Update::Listing(Ok(listing)) => app.set_trees(listing),
                Update::Listing(Err(err)) => {
                    app.is_listing = false;
                    app.error = Some(format!("{err:#}"));
                }
                Update::Processes(processes) => {
                    let was = app
                        .trees
                        .iter()
                        .map(|t| t.processes.clone())
                        .collect::<Vec<_>>();
                    app.apply_processes(&processes);
                    let replaced = update::is_replaced();
                    is_stale |= replaced != app.replaced
                        || app.trees.iter().map(|t| &t.processes).ne(was.iter());
                    app.replaced = replaced;
                }
                Update::Work(work) => app.apply_work(&work),
                Update::Reports(reports) => {
                    // Read with the reports, so a chat started or deleted
                    // elsewhere comes and goes on the board.
                    app.plan_chats = scratch::planning(checkout);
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
                Update::Runs(runs) => app.apply_runs(runs.unwrap_or_default()),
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
                    return Ok(Exit::Restart);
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
                IssueRead::Ranked(read) => app.ranking.apply(read),
                IssueRead::One(key, read) => app.tree_issues.apply_detail(key, read),
                IssueRead::Project(key, read) => app.apply_project_read(key, read),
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
        // Only while [3] shows them, since a ranking asks a model.
        if app.listing == app::Listing::Ranked && !app.is_issues && app.ranking.wanted() {
            let done = issue_reads_done.clone();
            let here = checkout.to_path_buf();
            std::thread::spawn(move || {
                let read =
                    tickets::named(None, &here).and_then(|backend| ranking::read(backend.as_ref()));
                let _ = done.send(IssueRead::Ranked(read));
            });
            is_stale = true;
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
        // Asked only once an image is wanted, since a terminal that never
        // answers holds the screen up while it is asked.
        if app.wants_terminal_asked() {
            app.gallery.ask_terminal();
            is_stale = true;
        }
        for (source, url) in app.wanted_pictures() {
            let done = pictures_done.clone();
            let here = checkout.to_path_buf();
            std::thread::spawn(move || {
                let read = tickets::named(source.as_deref(), &here)
                    .and_then(|backend| backend.fetch(&url))
                    .and_then(|bytes| issues::decode(&bytes));
                let _ = done.send((url, read));
            });
            is_stale = true;
        }
        while let Ok((url, read)) = pictures.try_recv() {
            app.gallery.arrived(url, read);
            is_stale = true;
        }
        if app.is_issues {
            match issues.as_mut() {
                None => {
                    match tickets::backends(checkout) {
                        Ok((backends, Ok(at))) => {
                            issues = Some(
                                issues::Screen::new(backends, at, tickets::views())
                                    .with_keys(app.keymap.issues()),
                            );
                        }
                        Ok((backends, Err(why))) => {
                            issues = Some(
                                issues::Screen::without_source(backends, why, tickets::views())
                                    .with_keys(app.keymap.issues()),
                            );
                        }
                        Err(err) => {
                            app.is_issues = false;
                            app.message = Some(err);
                        }
                    }
                    // The screen is made once, so this is said once: the
                    // issues listed are treetop's own, not the team keel
                    // names.
                    if let Some(screen) = issues.as_mut()
                        && let Some(why) = tickets::keel_trouble(checkout)
                    {
                        screen.say(why);
                    }
                }
                Some(screen) if !was_issues => screen.open(),
                Some(_) => {}
            }
            if let Some(screen) = issues.as_mut() {
                // Set before the keys that follow, as the screen is drawn.
                let size = term.size()?;
                let is_panels = ui::issues_on_panels(Rect::new(0, 0, size.width, size.height));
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
        if let Some(pasted) = pasting.as_ref().and_then(|r| r.try_recv().ok()) {
            pasting = None;
            is_stale = true;
            app.pasted_image(pasted);
        }
        if let Some(result) = starting_scratch
            .as_ref()
            .and_then(|s| s.result.try_recv().ok())
        {
            let started = starting_scratch.take().expect("a result came from it");
            // A planning chat, as against a scratch one, for where its
            // outcome is said.
            let is_planning = started.checkout.is_some();
            is_stale = true;
            match result {
                // Esc while it started leaves it for C to open.
                Ok(chat) if app.opening.is_none() && !is_planning => {
                    app.message = Some(format!("{} is ready; C opens it", chat.name));
                }
                // A planning chat's joins the board, to open from there.
                Ok(chat) if app.opening.is_none() => {
                    app.plan_chats = scratch::planning(checkout);
                    app.message = Some(format!("{} is ready; it is on the board", chat.name));
                }
                Ok(chat) => {
                    app.opening = None;
                    if is_planning {
                        app.plan_chats = scratch::planning(checkout);
                    }
                    open_chat(
                        term,
                        app,
                        chats,
                        &chat.attach(),
                        chat.name,
                        app::SCRATCH.into(),
                    )?;
                }
                // Claude Code asks on the terminal itself, with treetop's
                // screen given back to it, and the chat starts once you say
                // yes. Never once you have left it with Esc, or twice.
                Err(err @ scratch::StartError::Untrusted(_))
                    if app.opening.is_some() && !started.has_asked =>
                {
                    refresher.set_paused(true);
                    leave_screen()?;
                    let trusted = scratch::trust();
                    *term = enter_screen()?;
                    refresher.set_paused(false);
                    match trusted {
                        Ok(true) => {
                            starting_scratch =
                                Some(Starting::spawn(started.checkout, started.brief, true));
                        }
                        Ok(false) => start_failed(app, is_planning, err),
                        Err(err) => start_failed(app, is_planning, err),
                    }
                }
                // A planning chat's on the bar once you have left it,
                // wherever you are by now.
                Err(err) if is_planning && app.opening.is_none() => {
                    app.message = Some(format!("could not start a planning chat: {err}"));
                }
                Err(err) => start_failed(app, is_planning, err),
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
            // [4] Info's ports row marks what is shared, so it reads it back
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
                // A planning chat's leaves the board too.
                app.plan_chats = scratch::planning(checkout);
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
        // The window follows the cursor: the chat of the
        // tree under it, once the cursor has rested there, so moving down
        // the list opens no chat on the way. Ctrl+Q with nothing open there
        // opens it at once. A chat already open on the window's tree stays,
        // whichever of its agents it is and however the listing has it, so
        // one Enter just started is not closed while it comes up.
        if !chats.open().is_some_and(ui::is_popup_chat) {
            let here = app.window_tree().map(|t| (t.path.clone(), app.shown_tab()));
            if here != window_wants.0 {
                window_wants = (here, Instant::now());
            }
            let is_rested = app.is_window_focused || window_wants.1.elapsed() >= WINDOW_REST;
            let wanted = app.window_chat();
            let is_shown_here = chats.open().is_some_and(|c| is_window_chat(c, app));
            let is_terminal_tab = matches!(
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
        if let Some((agent, tree, why)) = pumped.failed.first() {
            app.message = Some(format!("not sent to {agent} in {tree}: {why}"));
            is_stale = true;
        }
        for (agent, tree, _) in &pumped.failed {
            app.handoff_unsent(agent, tree);
        }
        if let Some((agent, _)) = &pumped.kept {
            let leave = app.keymap.spelled(keys::Action::ToWindow);
            app.message = Some(format!("kept in {agent}'s chat; {leave} leaves it"));
        }
        if let Some((agent, tree)) = pumped.ended {
            if app.is_window_focused || ui::is_popup(&agent, &tree) {
                chat_closed(app, &agent, &tree)?;
            }
            is_stale = true;
        }
        // A resize changes the room a chat has, before it is drawn there.
        let sizes = (chat_size(term, app)?, popup_size(term)?);
        if chat_sized != Some(sizes) {
            let ((rows, cols), (popup_rows, popup_cols)) = sizes;
            chats.resize(rows, cols);
            let size = term.size()?;
            let screen = Rect::new(0, 0, size.width, size.height);
            if let Some(open) = chats
                .open_mut()
                .filter(|c| ui::floats(app, ui::is_popup_chat(c), screen))
            {
                open.resize(popup_rows, popup_cols);
            }
            chat_sized = Some(sizes);
        }
        if is_stale || drawn_at.elapsed() >= REDRAW {
            let size = term.size()?;
            app.window_rows = ui::window_chat_area(app, Rect::new(0, 0, size.width, size.height))
                .map_or(0, |area| area.height);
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
            term.draw(|frame| ui::draw(frame, app, chats.open(), issues.as_ref()))?;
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
        is_stale = true;
        let event = chat::as_high_f(chat::read_event(&mut queued)?, &app.keymap);
        // Over the window's chat while the panel has the keys, the wheel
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
                ui::is_popup_chat(open),
                Rect::new(0, 0, size.width, size.height),
            );
            let mut is_list_click = false;
            match &event {
                &Event::Key(key) if key.kind != KeyEventKind::Release => {
                    // Of the global keys a chat takes these two; the rest
                    // go to it. Claude Code binds no Ctrl+Q, and in raw mode
                    // it is no flow control, so the chat never needs it.
                    let global = app.keymap.action(keys::Context::Global, &key);
                    let is = |action| global == Some(action);
                    // The palette is taken from an agent's chat; a shell
                    // keeps Ctrl+P as its history's previous line.
                    // From a tree's chat only: the assistant's and a scratch
                    // chat's popups belong to no tree, and would cover a
                    // command's dialog.
                    if is(keys::Action::Palette) && !is_popup && open.agent != app::SHELL {
                        app.open_palette();
                    } else if is(keys::Action::ToWindow) && !is_popup {
                        // Ctrl+Q drops Insert to Normal, the window keeping
                        // the keys and the mouse, for the wheel and a click.
                        app.is_inserting = false;
                    } else if is(keys::Action::ToWindow) && !ui::is_popup_chat(open) {
                        // A tree's chat floating over the Issues screen or a
                        // short terminal has no Normal to drop to on screen.
                        app.cycle_keys();
                        if !app.is_window_focused {
                            leave_window(app)?;
                        }
                    } else if is(keys::Action::ToWindow) {
                        let (agent, tree) = (open.agent.clone(), open.tree.clone());
                        chats.hide();
                        chat_closed(app, &agent, &tree)?;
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
                    // A click outside the window gives the panel the keys,
                    // and lands there as a click on the list.
                    is_list_click = !is_popup && is_click && !is_over;
                    if is_list_click {
                        leave_window(app)?;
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
            match ui::click(app, screen, mouse) {
                Some(outcome) => outcome,
                None => continue,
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
            // treetop's help over the Issues panels scrolls and closes as
            // it does over its own.
            if app.is_issues && app.is_help {
                app.help_key(key);
                continue;
            }
            let on_issues = issues
                .as_mut()
                .filter(|_| app.is_issues && app.prompt.is_none());
            match on_issues {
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
            Outcome::Forget(path) => workspaces::forget(&path),
            Outcome::Scratches => app.open_scratch_menu(scratch::list()),
            Outcome::NewPlan => {
                starting_scratch = Some(start_planning(app, checkout, None));
            }
            Outcome::NewIssueChat { line, images } => {
                let brief = issue_chat::brief(&line, &images, checkout, &assistant::treetop());
                starting_scratch = Some(start_planning(app, checkout, Some(brief)));
            }
            // One paste at a time, so two never take the same number.
            Outcome::PasteImage(_) if pasting.is_some() => {
                app.message = Some("still reading the clipboard".into());
            }
            Outcome::PasteImage(number) => {
                app.message = Some("reading the clipboard...".into());
                let (done, result) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = done.send(clipboard::save_image(number));
                });
                pasting = Some(result);
            }
            Outcome::NewScratch => {
                app.opening = Some(Opening {
                    agent: "a scratch chat".into(),
                    tree: app::SCRATCH.into(),
                    key: None,
                    failed: None,
                    leases: false,
                });
                starting_scratch = Some(Starting::spawn(None, None, false));
            }
            Outcome::RemoveScratch(chat) => {
                let (done, result) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = done.send(scratch::remove(&chat).map(|()| chat.name));
                });
                removing_scratch.push(result);
            }
            Outcome::Switch(path) => return Ok(Exit::Switch(path)),
            Outcome::Edit(asked) => editor.send(checkout, asked),
            Outcome::Restart => return Ok(Exit::Restart),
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
/// until treetop quits, opening on the Issues screen when `is_issues`, its
/// keys where `keymap` has them and `warnings`, what treetop ignored at
/// startup, on the first bar. Each switch starts the pool's clocks and
/// worker afresh; ending the old pool's chat clients leaves its agents
/// running, and its shells keep running for coming back. Returns the
/// workspace to restart on, when `U` asked for the newer treetop.
fn show(
    term: &mut Term,
    start: PathBuf,
    mut checkout: PathBuf,
    is_issues: bool,
    keymap: &keys::Keymap,
    warnings: &[String],
    editor: &mut tree_issues::Editor,
) -> Result<Option<PathBuf>> {
    let mut here = Some(start);
    let mut is_issues = is_issues;
    // Said on the bar of the first workspace shown, not again on a switch.
    let mut startup = (!warnings.is_empty()).then(|| warnings.join("; "));
    // What was still to be sent in the workspace left, for the bar of the next.
    let mut unsent = None;
    let mut chats = Chats::default();
    // What each workspace showed when it was left, and its [3] Ranked, put
    // back on coming back, so a ranking is not asked for again.
    let mut left_at: HashMap<PathBuf, (app::View, ranking::Ranking)> = HashMap::new();
    loop {
        std::env::set_current_dir(&checkout)?;
        workspaces::record(&checkout);
        let mut app = App::new(here.take());
        app.checkout = checkout.clone();
        app.user = branch::user();
        if let Some(file) = state::asked_file(&checkout) {
            app.keep_asked_in(file);
        }
        app.keymap = keymap.clone();
        // For the board's planning chat rows before the first reports land.
        app.plan_chats = scratch::planning(&checkout);
        app.message = unsent.take().or_else(|| startup.take());
        app.ship_plugins = ship::plugins(&checkout).0;
        if let Some(mut cached) = cache::read(&checkout) {
            cached.insert(0, pool::main_tree(&checkout));
            app.set_cached(cached);
        }
        if let Some((view, ranking)) = left_at.remove(&checkout) {
            app.restore(view);
            app.ranking = ranking;
        }
        app.is_issues |= std::mem::take(&mut is_issues);
        let exit = run(term, &mut app, &checkout, &mut chats, editor);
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
                let ranking = std::mem::take(&mut app.ranking).kept();
                left_at.insert(checkout, (app.view(), ranking));
                checkout = next;
            }
            Exit::Restart => return Ok(Some(checkout)),
        }
    }
}

/// Where treetop is taken to have started: `dir` when `args` open with
/// `-C <dir>`, as git's does, read from `here` and taken off them, else
/// `here`. It lets an issue chat, which runs outside the repository, reach
/// its tickets with one command its permissions can name.
fn start_dir(args: &mut Vec<String>, here: PathBuf) -> PathBuf {
    match args.as_slice() {
        [flag, dir, ..] if flag == "-C" => {
            let dir = here.join(dir);
            args.drain(..2);
            dir
        }
        _ => here,
    }
}

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let start = start_dir(&mut args, std::env::current_dir()?);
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
    // `treetop keys` reads only the config, so it works anywhere.
    if args == ["keys", "--init"] {
        let path = keys::init().map_err(anyhow::Error::msg)?;
        println!(
            "added every action under [keys] in {}, commented out: uncomment a line to change its key",
            path.display()
        );
        return Ok(());
    }
    if args == ["keys"] {
        let keymap = keys::Keymap::load().map_err(anyhow::Error::msg)?;
        for warning in keymap.warnings() {
            eprintln!("treetop: {warning}");
        }
        println!("{}", keymap.table());
        return Ok(());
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
    let is_screen = args.is_empty() || is_issues;
    // A bad `[keys]` stops treetop here, where it can be read, rather than
    // behind the screen, and before the workspace is looked for, so it is
    // said wherever treetop is run.
    let keymap = if is_screen {
        keys::Keymap::load().map_err(anyhow::Error::msg)?
    } else {
        keys::Keymap::default()
    };
    // What the config has that treetop ignores rather than stopping on,
    // said on the bar once the screen is up.
    let mut warnings = keymap.warnings().to_vec();
    if is_screen && config::load().is_ok_and(|c| c.layout.is_some()) {
        warnings
            .push("layout: treetop has only the panels now, so it is ignored; delete it".into());
    }
    let checkout = checkout_for(&start, is_screen)?;
    std::env::set_current_dir(&checkout)?;
    if !is_screen {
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
    let result = show(
        &mut term,
        start,
        checkout,
        is_issues,
        &keymap,
        &warnings,
        &mut editor,
    );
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
    let build = update::is_replaced().context("the newer treetop is gone")?;
    let exe = update::stage(&build)?;
    let status = std::process::Command::new(&exe)
        .current_dir(workspace)
        .status()
        .with_context(|| format!("starting {}", exe.display()))?;
    std::process::exit(status.code().unwrap_or(1));
}

/// Becomes the treetop installed over this one, opened on `workspace`. Only
/// returns when it could not start.
#[cfg(unix)]
fn restart(workspace: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    let exe = update::is_replaced().context("the newer treetop is gone")?;
    let err = std::process::Command::new(&exe)
        .current_dir(workspace)
        .exec();
    Err(err).with_context(|| format!("starting {}", exe.display()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    #[test]
    fn dash_c_starts_treetop_in_its_dir_and_is_taken_off_the_command() {
        let here = PathBuf::from("/tmp/scratch");
        let words = |text: &str| -> Vec<String> { text.split(' ').map(String::from).collect() };
        let mut args = words("-C /code/app tickets rail");
        assert_eq!(
            super::start_dir(&mut args, here.clone()),
            PathBuf::from("/code/app")
        );
        assert_eq!(args, words("tickets rail"));
        let mut args = words("-C app tickets");
        assert_eq!(
            super::start_dir(&mut args, here.clone()),
            PathBuf::from("/tmp/scratch/app")
        );
        // Anywhere else it is a command's own word.
        let mut args = words("send 4 -C");
        assert_eq!(super::start_dir(&mut args, here.clone()), here);
        assert_eq!(args, words("send 4 -C"));
    }
}
