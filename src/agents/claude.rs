//! The Claude Code agent plugin, built in: `treetop plugin claude` serves it.
//! `EnterWorktree` moves a session into a tree without changing its
//! process's cwd, so the process scan cannot see it; Claude Code's own files
//! can. These files are internal and undocumented, so every field is read by
//! name, extra ones are ignored, and anything unexpected yields no agent
//! rather than an error.
//!
//! - `<config>/sessions/<pid>.json`: one per running session, with its id,
//!   name, status, kind (`interactive` or `bg`) and process start time.
//! - `<config>/projects/<dir>/<sessionId>.jsonl`: the transcript. Every entry
//!   carries the session's `cwd`, which after `EnterWorktree` is the tree,
//!   and every reply the tokens its request sent, which is how full the
//!   context is, and what it cost, which summed is what the session spent. The attachments before the first request say how much of
//!   it is memory files and skills.
//! - `<config>/jobs/<id>/state.json`: every background job, running or not,
//!   which `reports` reads. One with no running session is a cold agent.
//!
//! - `<config>/jobs/pins.json`: the jobs Claude Code's daemon never retires
//!   for sitting idle, which its agent view toggles with Ctrl+T. `keep` adds
//!   to it and `stop` takes away, under the lock Claude Code takes.
//!
//! `resume` starts a stopped or failed job again as `claude --bg --resume`
//! with the `respawnFlags` its `state.json` keeps, where it was started.
//!
//! - `~/.claude/.credentials.json` (in `CLAUDE_CONFIG_DIR` when that is
//!   set): Claude Code's login, with which `usage` asks Anthropic how much
//!   of the plan is used, as `/usage` does. It is only read, and an expired
//!   one is not refreshed, since that would sign Claude Code out.
//! - `~/.claude.json`: the plan's limits as `/usage` last fetched them,
//!   under `cachedUsageUtilization`, which `usage` falls back on.
//!
//! `clear` deletes every job that worked in a tree, whatever its state,
//! failed ones included, when the tree goes back to the pool.
//!
//! A background session opens in a terminal with `claude attach <id>`, where
//! the id is the short one `claude --bg` prints: the session id's first eight
//! characters. Attaching to a cold one starts it again, and so does `claude
//! --bg --resume` with its session id, without a terminal or a new message.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::child::{self, End};
use crate::live;
use crate::plugin::{Code, Context, Error, Limit, PROTOCOL, Part, Seen, Spend, Usage as Plan};
use crate::reports::Reader;

/// How much of a transcript's end is read for its latest `cwd`. One entry is
/// rarely more than a few kilobytes.
const TAIL: u64 = 64 * 1024;

/// How long `claude` gets to start, stop or resume a session.
const CLAUDE_LIMIT: Duration = Duration::from_secs(60);

/// How long a started session gets to show up in `claude agents`.
const CONFIRM_LIMIT: Duration = Duration::from_secs(20);

/// How often `claude agents` is asked again while confirming.
const CONFIRM_EVERY: Duration = Duration::from_millis(500);

/// How long after waking a job it is not woken again, so a job that does not
/// come up, or that the daemon retires again because memory is short, is not
/// started over and over.
const WAKE_AGAIN: Duration = Duration::from_secs(10 * 60);

/// How long Claude Code's lock on `pins.json` lasts unrefreshed before it is
/// stale, as Claude Code takes it.
const PINS_STALE: Duration = Duration::from_secs(5);

/// How long `keep` and `stop` wait for that lock.
const PINS_WAIT: Duration = Duration::from_secs(2);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    pid: u32,
    session_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    /// The process start time in clock ticks, written as a string; a number
    /// is accepted too, in case that changes.
    #[serde(default)]
    proc_start: Option<Value>,
    #[serde(default)]
    job_id: Option<String>,
    /// Where it started.
    #[serde(default)]
    cwd: Option<PathBuf>,
}

/// `CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| Path::new(&home).join(".claude")))
}

/// Every config dir sessions are found in, the first where new agents
/// start: `[claude] config_dirs` in treetop's config, else the one Claude
/// Code uses by default.
pub fn config_dirs() -> Vec<PathBuf> {
    let listed = crate::config::load()
        .map(|config| config.claude.dirs())
        .unwrap_or_default();
    if listed.is_empty() {
        config_dir().into_iter().collect()
    } else {
        listed
    }
}

/// Whether `claude` run with no `CLAUDE_CONFIG_DIR` of its own uses `home`.
/// Only another dir is ever named: naming `~/.claude` would move Claude
/// Code's `.claude.json` from the home directory into it.
fn is_default(home: &Path) -> bool {
    config_dir().as_deref() == Some(home)
}

/// What a session under `home` is labelled with: nothing under the default
/// dir, else the setup's name, `keel` for `~/.keel/claude`.
fn label(home: &Path) -> Option<String> {
    if is_default(home) {
        return None;
    }
    let name = home.file_name()?.to_str()?;
    let name = if name.trim_start_matches('.') == "claude" {
        home.parent()?.file_name()?.to_str()?
    } else {
        name
    };
    Some(name.trim_start_matches('.').to_string()).filter(|name| !name.is_empty())
}

/// The command that opens job `id` under `home` in a terminal.
fn attach(home: &Path, id: &str) -> Vec<String> {
    let mut argv = Vec::new();
    if !is_default(home) {
        argv.extend([
            "env".into(),
            format!("CLAUDE_CONFIG_DIR={}", home.display()),
        ]);
    }
    argv.extend(["claude".into(), "attach".into(), id.into()]);
    argv
}

/// The config dir job `id` belongs to: the one with a job or a running
/// session by that id, else none.
fn home_of(id: &str) -> Option<PathBuf> {
    let homes = config_dirs();
    let has_session = |home: &Path| {
        dirs(&home.join("sessions")).iter().any(|path| {
            fs::read_to_string(path)
                .ok()
                .and_then(|text| serde_json::from_str::<Session>(&text).ok())
                .is_some_and(|s| s.job_id.as_deref() == Some(id) || s.session_id.starts_with(id))
        })
    };
    homes
        .iter()
        .find(|home| home.join("jobs").join(id).is_dir())
        .or_else(|| homes.iter().find(|home| has_session(home)))
        .cloned()
}

/// The command that opens job `id` in a terminal, under the config dir it
/// belongs to.
pub fn attach_job(id: &str) -> Vec<String> {
    match home_of(id) {
        Some(home) => attach(&home, id),
        None => vec!["claude".into(), "attach".into(), id.into()],
    }
}

/// The config dir of job `id`, for reading its files.
pub fn job_home(id: &str) -> Option<PathBuf> {
    home_of(id)
}

/// The session working in `dir`, if it is still running: its pid is alive
/// and started when the session file says, so a pid reused since does not
/// count. `start` is the pid's start time now, None when it has exited.
fn live_session(home: &Path, session: &Session, start: Option<u64>, dir: PathBuf) -> Option<Seen> {
    let start = start?;
    let recorded = match &session.proc_start {
        Some(Value::String(text)) => text.parse().ok(),
        Some(Value::Number(number)) => number.as_u64(),
        _ => None,
    };
    if recorded.is_some_and(|recorded| recorded != start) {
        return None;
    }
    let is_background = session.kind.as_deref() == Some("bg");
    // An interactive session belongs to the terminal it runs in; only a
    // background one can be attached from another, by its job's id. That is
    // its session id's first eight characters until `/clear` gives it a new
    // session id, when only the job keeps the old one.
    let short = session.session_id.get(..8).filter(|_| is_background);
    let id = session.job_id.clone().or_else(|| short.map(str::to_string));
    Some(Seen {
        attach: id
            .as_deref()
            .filter(|_| is_background)
            .map(|id| attach(home, id)),
        id,
        name: session.name.clone().unwrap_or_else(|| "claude".into()),
        dir,
        live: true,
        pid: Some(session.pid),
        status: session.status.as_deref().map(protocol_status),
        background: is_background,
        active_at: None,
        answered_at: None,
        said: None,
        context: None,
        spend: None,
        label: label(home),
    })
}

/// A session's status in the plugin protocol's words. Claude Code sets
/// `shell` as a background turn ends, waiting on nobody, so it reads idle, and
/// its job's report says what it waits on; any other word goes through as it
/// is, and treetop reads one it does not know as no status, never as asking.
fn protocol_status(status: &str) -> String {
    match status {
        "shell" => "idle",
        other => other,
    }
    .to_string()
}

/// The last `cwd` in a transcript's tail. The tail can begin or end mid-entry,
/// so a value cut off by either end is skipped for the one before it.
fn last_cwd(tail: &str) -> Option<PathBuf> {
    const KEY: &str = "\"cwd\":";
    let mut end = tail.len();
    while let Some(at) = tail[..end].rfind(KEY) {
        let value = &tail[at + KEY.len()..];
        let mut stream = serde_json::Deserializer::from_str(value).into_iter::<String>();
        if let Some(Ok(cwd)) = stream.next() {
            return Some(PathBuf::from(cwd));
        }
        end = at;
    }
    None
}

/// When the session last ran a turn, from the end of its transcript: the
/// time of its own last reply, in seconds since the epoch. Claude Code also
/// writes its own records there, such as an away summary minutes after a
/// turn ends, a reply of its own making, and your slash and `!` commands as
/// messages of yours, all with no turn run, so only a model's reply counts;
/// nor does the file's own time, which they move. None with no reply in
/// `tail`.
fn last_turn(tail: &str) -> Option<u64> {
    #[derive(Deserialize)]
    struct Message {
        model: Option<String>,
    }
    #[derive(Deserialize)]
    struct Line {
        #[serde(rename = "type")]
        kind: String,
        timestamp: Option<String>,
        message: Option<Message>,
    }
    tail.lines().rev().find_map(|line| {
        let line: Line = serde_json::from_str(line).ok()?;
        // Claude Code's own replies, such as "No response requested.", come
        // from no model and run no turn.
        let is_synthetic =
            line.message.as_ref().and_then(|m| m.model.as_deref()) == Some("<synthetic>");
        (line.kind == "assistant" && !is_synthetic)
            .then_some(line.timestamp)
            .flatten()
            .and_then(|at| secs(&at))
    })
}

/// When a prompt was last typed to the session in `tail`: what answers
/// whatever it asked. A tool's result, a task's notification, a `!`
/// command and Claude Code's own records are typed by nobody. None with no
/// prompt in `tail`.
fn last_prompt(tail: &str) -> Option<u64> {
    #[derive(Deserialize)]
    struct Origin {
        kind: String,
    }
    #[derive(Deserialize)]
    struct Message {
        content: Option<Value>,
    }
    #[derive(Deserialize)]
    struct Line {
        #[serde(rename = "type")]
        kind: String,
        timestamp: Option<String>,
        origin: Option<Origin>,
        #[serde(rename = "isMeta", default)]
        is_meta: bool,
        message: Option<Message>,
    }
    tail.lines().rev().find_map(|line| {
        let line: Line = serde_json::from_str(line).ok()?;
        let is_human = line.origin.as_ref().is_some_and(|o| o.kind == "human");
        let text = line
            .message
            .and_then(|m| m.content)
            .and_then(|c| c.as_str().map(str::to_string))
            .unwrap_or_default();
        let is_command = text.starts_with("<bash-") || text.starts_with("<local-command");
        (line.kind == "user" && is_human && !line.is_meta && !is_command)
            .then_some(line.timestamp)
            .flatten()
            .and_then(|at| secs(&at))
    })
}

/// A transcript entry as the readers of the session's own replies take it.
#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    message: Option<Value>,
}

/// Whether a part of a reply's content calls a tool.
fn is_tool_call(part: &Value) -> bool {
    part.get("type").and_then(Value::as_str) == Some("tool_use")
}

/// A transcript's timestamp in seconds since the epoch.
fn secs(at: &str) -> Option<u64> {
    crate::pool::seconds(at)
}

/// When the session last called a tool of its own in `tail`, in seconds
/// since the epoch: a call made after it asked means it was answered. A
/// subagent's calls are its own. None with no call in `tail`.
fn last_tool_call(tail: &str) -> Option<u64> {
    tail.lines().rev().find_map(|line| {
        let line: Reply = serde_json::from_str(line).ok()?;
        let calls = line
            .message
            .as_ref()
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .is_some_and(|content| content.iter().any(is_tool_call));
        (line.kind == "assistant" && !line.is_sidechain && calls)
            .then_some(line.timestamp)
            .flatten()
            .and_then(|at| secs(&at))
    })
}

fn tail(path: &Path) -> Option<String> {
    tail_of(path, TAIL)
}

/// How far back a transcript is read for its last reply when the tail has
/// none: Claude Code can write a snapshot of over 100 KB after one.
const DEEP_TAIL: u64 = 1024 * 1024;

/// When the session in the transcript at `path` last replied, from its
/// tail, else further back.
fn last_turn_in(path: &Path) -> Option<u64> {
    tail(path)
        .as_deref()
        .and_then(last_turn)
        .or_else(|| tail_of(path, DEEP_TAIL).as_deref().and_then(last_turn))
}

/// The session's last message in `tail`: the text of its own last reply,
/// Claude Code's replies of its own making and subagents' skipped. Some(None)
/// when a tool call came after it, since what it said then is under way, and
/// None with neither in `tail`.
fn last_words(tail: &str) -> Option<Option<String>> {
    tail.lines().rev().find_map(|line| {
        let line: Reply = serde_json::from_str(line).ok()?;
        let message = line
            .message
            .filter(|_| line.kind == "assistant" && !line.is_sidechain)?;
        if message.get("model").and_then(Value::as_str) == Some("<synthetic>") {
            return None;
        }
        let parts = message.get("content")?.as_array()?;
        if parts.iter().any(is_tool_call) {
            return Some(None);
        }
        let text: Vec<&str> = parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .collect();
        (!text.is_empty()).then(|| Some(text.join("\n\n")))
    })
}

/// The session's last message in the transcript at `path`, from its tail,
/// else further back.
fn last_words_in(path: &Path) -> Option<String> {
    tail(path)
        .as_deref()
        .and_then(last_words)
        .or_else(|| tail_of(path, DEEP_TAIL).as_deref().and_then(last_words))
        .flatten()
}

fn tail_of(path: &Path, bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(bytes))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// How much of a transcript's start is read for its first request, which
/// follows the session's opening attachments and first message.
const HEAD: u64 = 1024 * 1024;

/// The window of a model run with Claude Code's long context, and of the
/// rest.
const LONG_WINDOW: u64 = 1_000_000;
const WINDOW: u64 = 200_000;

/// A transcript entry, as far as its context is concerned.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    /// A subagent's turn, whose context is its own.
    #[serde(default)]
    is_sidechain: bool,
    #[serde(default)]
    message: Option<Message>,
    #[serde(default)]
    attachment: Option<Attachment>,
    /// The text an attachment puts in the context.
    #[serde(default)]
    rendered: Option<Value>,
}

#[derive(Deserialize)]
struct Message {
    /// The reply's id, the same on every entry of one reply.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Attachment {
    #[serde(rename = "type")]
    kind: String,
}

/// The tokens of one request: every token of its input was in the context.
#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

impl Entry {
    /// The context of the session's own request this entry answers, in
    /// tokens, and the model it went to.
    fn request(&self) -> Option<(u64, Option<&str>)> {
        if self.kind != "assistant" || self.is_sidechain {
            return None;
        }
        let message = self.message.as_ref()?;
        let usage = message.usage.as_ref()?;
        let used =
            usage.input_tokens + usage.cache_creation_input_tokens + usage.cache_read_input_tokens;
        Some((used, message.model.as_deref()))
    }

    /// The attachment's type and roughly how many tokens it adds, at four
    /// characters a token.
    fn attached(&self) -> Option<(&str, u64)> {
        let kind = &self.attachment.as_ref()?.kind;
        let chars = match self.rendered.as_ref()? {
            Value::String(text) => text.chars().count(),
            other => other.to_string().chars().count(),
        };
        Some((kind, u64::try_from(chars).unwrap_or(u64::MAX) / 4))
    }
}

/// What the session's first request held: everything that is there before
/// the conversation is, and of it, the memory files and the skills listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Opening {
    used: u64,
    memory: u64,
    skills: u64,
}

/// The opening read from the start of a transcript, None while it has had
/// no request.
fn opening(head: &str) -> Option<Opening> {
    let (mut memory, mut skills) = (0, 0);
    for line in head.lines() {
        let Ok(entry) = serde_json::from_str::<Entry>(line) else {
            continue;
        };
        if let Some((used, _)) = entry.request() {
            return Some(Opening {
                used,
                memory,
                skills,
            });
        }
        match entry.attached() {
            Some(("instructions", tokens)) => memory += tokens,
            Some(("skill_listing", tokens)) => skills += tokens,
            _ => {}
        }
    }
    None
}

/// The context of the latest request in a transcript's tail, and its
/// model. The tail can begin mid-entry, which is skipped.
fn latest(tail: &str) -> Option<(u64, Option<String>)> {
    tail.lines()
        .rev()
        .filter(|line| line.contains("\"usage\""))
        .filter_map(|line| serde_json::from_str::<Entry>(line).ok())
        .find_map(|entry| {
            entry
                .request()
                .map(|(used, model)| (used, model.map(str::to_string)))
        })
}

/// Whether a model id is a Claude 5 one: its version follows the family, as
/// in `claude-opus-5` and `claude-opus-5-5`, but not `claude-haiku-4-5-…` or
/// `claude-3-5-sonnet-…`.
fn is_claude_5(model: &str) -> bool {
    let mut parts = model.split('-').skip(1);
    let family = parts.next().unwrap_or_default();
    family.starts_with(|c: char| c.is_ascii_alphabetic()) && parts.next() == Some("5")
}

/// The window a session's model has. Claude Code runs a model with a
/// million tokens when its id says `[1m]`, and Claude 5 models with one by
/// default; a context already past the shorter window had the longer one.
fn window(model: Option<&str>, used: u64) -> u64 {
    let is_long = model.is_some_and(|m| m.ends_with("[1m]") || is_claude_5(m));
    if is_long || used > WINDOW {
        LONG_WINDOW
    } else {
        WINDOW
    }
}

/// How full the context is and where it comes from: the conversation is
/// what it has grown by since the first request, and the rest of that
/// request is the system prompt and tools.
fn split(used: u64, window: u64, opening: Option<Opening>) -> Context {
    let mut parts = Vec::new();
    if let Some(o) = opening {
        let start = [
            ("memory files", o.memory),
            ("skills", o.skills),
            ("system & tools", o.used.saturating_sub(o.memory + o.skills)),
        ];
        parts.push(("conversation", used.saturating_sub(o.used)));
        parts.extend(start);
    }
    parts.retain(|(_, tokens)| *tokens > 0);
    parts.sort_by_key(|(_, tokens)| std::cmp::Reverse(*tokens));
    Context {
        used,
        window,
        parts: parts
            .into_iter()
            .map(|(name, tokens)| Part {
                name: name.into(),
                tokens,
            })
            .collect(),
    }
}

/// What is known of each transcript: its opening once it has one, its
/// latest request, kept for a tail that holds none, and what it has spent up
/// to `read_to`, with the replies already counted.
struct Known {
    opening: Option<Opening>,
    latest: Option<(u64, Option<String>)>,
    spend: Spend,
    read_to: u64,
    counted: HashSet<String>,
    /// When a running session last asked for it.
    looked_at: Instant,
}

impl Default for Known {
    fn default() -> Known {
        Known {
            opening: None,
            latest: None,
            spend: Spend::default(),
            read_to: 0,
            counted: HashSet::new(),
            looked_at: Instant::now(),
        }
    }
}

/// How long what is known of a transcript no running session asks for is
/// kept.
const FORGET: Duration = Duration::from_secs(10 * 60);

/// Forgets each transcript gone from disk, or that no running session has
/// asked about within FORGET of `now`.
fn forget(now: Instant) {
    KNOWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|path, known| {
            now.saturating_duration_since(known.looked_at) < FORGET && path.exists()
        });
}

static KNOWN: LazyLock<Mutex<HashMap<PathBuf, Known>>> = LazyLock::new(Mutex::default);

fn head(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// How full the session's context is, from its transcript at `path`, whose
/// tail is `end`. The opening is read once.
fn context(path: &Path, end: &str) -> Option<Context> {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.entry(path.to_path_buf()).or_default();
    known.looked_at = Instant::now();
    if known.opening.is_none() {
        known.opening = head(path).as_deref().and_then(opening);
    }
    if let Some(latest) = latest(end) {
        known.latest = Some(latest);
    }
    let (used, model) = known.latest.as_ref()?;
    Some(split(*used, window(model.as_deref(), *used), known.opening))
}

/// What the session of the transcript at `path` has spent, every request
/// counted once, subagents' included: Claude Code writes each content block
/// of a reply as an entry of its own, every one carrying the reply's usage.
/// Only what was written since the last read is read.
fn spend(path: &Path) -> Spend {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.entry(path.to_path_buf()).or_default();
    known.looked_at = Instant::now();
    let Ok(mut file) = File::open(path) else {
        return known.spend;
    };
    let len = file.metadata().map_or(0, |m| m.len());
    if len < known.read_to {
        // Written over: count it again from the start.
        (known.spend, known.read_to) = (Spend::default(), 0);
        known.counted.clear();
    }
    if file.seek(SeekFrom::Start(known.read_to)).is_err() {
        return known.spend;
    }
    // A line at a time, so a long transcript read for the first time is
    // never held whole.
    let mut reader = io::BufReader::new(file.take(len - known.read_to));
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            // A line still being written is read next time, whole.
            Ok(n) if n > 0 && line.ends_with(b"\n") => {}
            _ => break,
        }
        known.read_to += line.len() as u64;
        let line = String::from_utf8_lossy(&line);
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Entry>(&line) else {
            continue;
        };
        let Some(message) = entry.message.filter(|_| entry.kind == "assistant") else {
            continue;
        };
        let (Some(usage), is_new) = (
            message.usage,
            message.id.is_none_or(|id| known.counted.insert(id)),
        ) else {
            continue;
        };
        if is_new {
            known.spend.input += usage.input_tokens;
            known.spend.cache_read += usage.cache_read_input_tokens;
            known.spend.cache_write += usage.cache_creation_input_tokens;
            known.spend.output += usage.output_tokens;
        }
    }
    known.spend
}

/// The session's transcript: the most recently written `<sessionId>.jsonl`
/// across the project directories.
fn transcript(projects: &[PathBuf], session_id: &str) -> Option<PathBuf> {
    let file = format!("{session_id}.jsonl");
    projects
        .iter()
        .map(|dir| dir.join(&file))
        .filter_map(|path| {
            let modified = fs::metadata(&path).and_then(|m| m.modified()).ok()?;
            Some((modified, path))
        })
        .max_by_key(|(modified, _): &(SystemTime, PathBuf)| *modified)
        .map(|(_, path)| path)
}

fn dirs(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// The jobs whose session is running now, by job id.
pub fn running_jobs() -> HashSet<String> {
    config_dirs()
        .iter()
        .flat_map(|home| {
            dirs(&home.join("sessions"))
                .iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                .filter_map(|path| {
                    serde_json::from_str::<Session>(&fs::read_to_string(path).ok()?).ok()
                })
                .filter_map(|session| {
                    let start = live::stat(session.pid).map(|s| s.start);
                    live_session(home, &session, start, PathBuf::new())?.id
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Whether `dir` is in one of `within`; with none asked for, every one is.
fn is_in(dir: &Path, within: Option<&[PathBuf]>) -> bool {
    within.is_none_or(|within| within.iter().any(|d| dir.starts_with(d)))
}

/// Every running session and where it works, of those in `within`. Where
/// it works is read from its transcript, so a session neither started in
/// nor running in one of them is left unread: an agent that moves to another
/// tree moves its process there too.
fn live_sessions(config: &Path, within: Option<&[PathBuf]>) -> Vec<Seen> {
    let sessions = dirs(&config.join("sessions"));
    if sessions.is_empty() {
        return Vec::new();
    }
    let projects = dirs(&config.join("projects"));
    sessions
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| {
            let session: Session = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
            let runs_in = fs::read_link(format!("/proc/{}/cwd", session.pid)).ok();
            if within.is_some()
                && !session
                    .cwd
                    .iter()
                    .chain(&runs_in)
                    .any(|dir| is_in(dir, within))
            {
                return None;
            }
            // A session that has had no message yet has no transcript; until
            // it does, it works where its process runs.
            let transcript = transcript(&projects, &session.session_id);
            let end = transcript.as_deref().and_then(tail);
            let cwd = end.as_deref().and_then(last_cwd).or(runs_in)?;
            let context = transcript
                .as_deref()
                .zip(end.as_deref())
                .and_then(|(path, end)| context(path, end));
            let spend = transcript.as_deref().map(spend);
            // It last worked at its last reply, not when its transcript last
            // grew: Claude Code writes there between turns too.
            let active_at = transcript.as_deref().and_then(last_turn_in);
            // Answered by a prompt typed to it, or by working on: a tool
            // call it made after asking.
            let answered_at = end
                .as_deref()
                .and_then(|end| last_prompt(end).max(last_tool_call(end)));
            // A background session's last words are in its job's report.
            let said = transcript
                .as_deref()
                .filter(|_| session.kind.as_deref() != Some("bg"))
                .and_then(last_words_in);
            live_session(
                config,
                &session,
                live::stat(session.pid).map(|s| s.start),
                cwd,
            )
            .map(|seen| Seen {
                active_at,
                answered_at,
                said,
                context,
                spend,
                ..seen
            })
        })
        .collect()
}

/// The background jobs' reports, read again only where they changed.
static JOBS: LazyLock<Mutex<Reader>> = LazyLock::new(Mutex::default);

/// Every background job with no running session, as a cold agent where it
/// last worked, of those in `within`.
fn cold(within: Option<&[PathBuf]>) -> Vec<Seen> {
    let running = running_jobs();
    let homes = config_dirs();
    let reports = JOBS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .read_all();
    reports
        .into_iter()
        .filter(|report| !running.contains(report.job.as_str()))
        .filter(|report| report.dir.as_deref().is_some_and(|dir| is_in(dir, within)))
        .filter_map(|report| {
            let active_at = report
                .updated
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|since| since.as_secs());
            let home = homes
                .iter()
                .find(|home| home.join("jobs").join(&report.job).is_dir())
                .or(homes.first())?;
            Some(Seen {
                active_at,
                answered_at: None,
                said: None,
                attach: Some(attach(home, &report.job)),
                label: label(home),
                id: Some(report.job),
                name: report.name,
                dir: report.dir?,
                live: false,
                pid: None,
                status: None,
                background: true,
                context: None,
                spend: None,
            })
        })
        .collect()
}

/// Every Claude Code agent working in `within`, running or cold; with
/// none asked for, every one.
fn find(within: Option<&[PathBuf]>) -> Vec<Seen> {
    let mut seen: Vec<Seen> = config_dirs()
        .iter()
        .flat_map(|home| live_sessions(home, within))
        .collect();
    forget(Instant::now());
    seen.extend(cold(within));
    seen
}

/// The id `claude --bg` prints for `claude attach`, from the line it
/// suggests running: `claude attach cbcfd8c8    open in this terminal`.
pub fn attach_id(output: &str) -> Option<&str> {
    output.lines().find_map(|line| {
        let id = line
            .split("claude attach ")
            .nth(1)?
            .split_whitespace()
            .next()?;
        id.chars().all(|c| c.is_ascii_alphanumeric()).then_some(id)
    })
}

/// Runs `claude` under config dir `home` with `args` in `dir`, and returns
/// its stdout.
fn claude(home: &Path, args: &[&str], dir: Option<&Path>) -> Result<String, Error> {
    let mut command = Command::new("claude");
    command.args(args);
    if !is_default(home) {
        command.env("CLAUDE_CONFIG_DIR", home);
    }
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let ran = child::run(&mut command, None, CLAUDE_LIMIT)
        .map_err(|err| Error::new(Code::Unavailable, format!("claude: {err}")))?;
    let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&ran.stderr);
    let last = |text: &str| {
        text.lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .map(str::to_string)
    };
    match ran.end {
        End::Exited(status) if status.success() => Ok(stdout),
        End::Exited(status) => Err(Error::new(
            Code::Failed,
            last(&stderr)
                .or_else(|| last(&stdout))
                .unwrap_or_else(|| format!("claude: {status}")),
        )),
        End::TimedOut | End::HeldOpen(_) => Err(Error::new(
            Code::Unavailable,
            format!("claude took over {}s", CLAUDE_LIMIT.as_secs()),
        )),
    }
}

/// Waits for Claude Code to list session `id`, which is what says it
/// started: `claude --bg` exits 0 once the session is queued, not running.
pub fn confirm(id: &str) -> Result<(), Error> {
    confirm_in(&config_dir().unwrap_or_default(), id)
}

/// `confirm`, for a session under config dir `home`.
fn confirm_in(home: &Path, id: &str) -> Result<(), Error> {
    let deadline = Instant::now() + CONFIRM_LIMIT;
    loop {
        let is_listed = claude(home, &["agents", "--json", "--all"], None).is_ok_and(|json| {
            serde_json::from_str::<Vec<Value>>(&json).is_ok_and(|sessions| {
                sessions
                    .iter()
                    .any(|s| s.get("id").and_then(Value::as_str) == Some(id))
            })
        });
        if is_listed {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Error::new(
                Code::Unavailable,
                format!(
                    "claude never listed session {id} in {}s",
                    CONFIRM_LIMIT.as_secs()
                ),
            ));
        }
        thread::sleep(CONFIRM_EVERY);
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, Error> {
    text(args, key).ok_or_else(|| Error::new(Code::Failed, format!("no {key} given")))
}

/// What a session started in a tree of its own is told, so it works there
/// rather than taking a second tree with `EnterWorktree`, which would leave
/// the first held with no agent in it.
fn stay(dir: &Path) -> String {
    format!(
        "You are already isolated: {} is a pool worktree leased for you alone, \
         on a branch of its own. It is the worktree your instructions ask you to take, \
         so do all your work in it and run everything from it. Do not call EnterWorktree \
         or lease another tree: that would separate you from the tree you were given.",
        dir.display()
    )
}

/// The arguments `start` runs `claude` with: in the background, named, told
/// to stay in its tree when it has one of its own, and the prompt after
/// `--`, so one that starts with `-` is never read as a flag.
fn start_args<'a>(
    name: Option<&'a str>,
    stay: Option<&'a str>,
    prompt: Option<&'a str>,
) -> Vec<&'a str> {
    let mut args = vec!["--bg"];
    if let Some(name) = name {
        args.extend(["--name", name]);
    }
    if let Some(stay) = stay {
        args.extend(["--append-system-prompt", stay]);
    }
    if let Some(prompt) = prompt {
        args.extend(["--", prompt]);
    }
    args
}

/// Starts a session in `dir` and waits until it runs, stopping it again if
/// it never does. `isolated` says `dir` is a tree of the session's own.
fn start(args: &Value) -> Result<Value, Error> {
    let dir = PathBuf::from(required(args, "dir")?);
    let is_isolated = args.get("isolated").and_then(Value::as_bool) == Some(true);
    let told = is_isolated.then(|| stay(&dir));
    let home = config_dirs()
        .into_iter()
        .next()
        .ok_or_else(|| Error::new(Code::Unavailable, "no HOME"))?;
    let out = claude(
        &home,
        &start_args(text(args, "name"), told.as_deref(), text(args, "prompt")),
        Some(&dir),
    )?;
    let id = attach_id(&out)
        .ok_or_else(|| Error::new(Code::Failed, "claude printed no session id"))?
        .to_string();
    if let Err(err) = confirm_in(&home, &id) {
        let _ = claude(&home, &["stop", &id], None);
        return Err(err);
    }
    Ok(json!({ "id": id }))
}

/// What a background job's `state.json` says about how to start it again.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobState {
    #[serde(default)]
    resume_session_id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    /// Where it was started, which `--resume` runs in again.
    #[serde(default)]
    cwd: Option<PathBuf>,
    /// The tree it took with `EnterWorktree`, if it did.
    #[serde(default)]
    worktree_path: Option<PathBuf>,
    /// The flags it was started with, which a resume passes again.
    #[serde(default)]
    respawn_flags: Vec<String>,
}

impl JobState {
    fn session(&self) -> Option<&str> {
        self.resume_session_id
            .as_deref()
            .or(self.session_id.as_deref())
    }

    /// Where it works: the tree it took, else where it was started.
    fn dir(self) -> Option<PathBuf> {
        self.worktree_path.or(self.cwd)
    }
}

fn job_state(text: &str) -> Option<JobState> {
    serde_json::from_str(text).ok()
}

fn read_job(home: &Path, id: &str) -> Option<JobState> {
    let path = home.join("jobs").join(id).join("state.json");
    job_state(&fs::read_to_string(path).ok()?)
}

/// The session a background job ran as, which `--resume` takes.
fn resume_id(home: &Path, id: &str) -> Option<String> {
    read_job(home, id)?.session().map(str::to_string)
}

/// Job `id`'s config dir, or an error naming the job when there is none.
fn home_for(id: &str) -> Result<PathBuf, Error> {
    home_of(id).ok_or_else(|| Error::new(Code::NotFound, format!("no background job {id}")))
}

/// Sends `text` to a cold session by starting it again in the background
/// with `text` as its next message, under the same id. A running one is
/// messaged through its chat instead.
fn send(args: &Value) -> Result<Value, Error> {
    let id = required(args, "id")?;
    let message = required(args, "text")?;
    if find(None)
        .iter()
        .any(|s| s.live && s.id.as_deref() == Some(id))
    {
        return Err(Error::new(
            Code::Conflict,
            format!("{id} is running; type into its chat"),
        ));
    }
    let home = home_for(id)?;
    let session = resume_id(&home, id)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no background job {id}")))?;
    claude(&home, &["--bg", "--resume", &session, "--", message], None)?;
    Ok(json!({ "delivered": true }))
}

/// Starts a stopped or failed job again where it was started, with its
/// conversation and the flags it was started with: job `id`, else the job
/// that last worked in `dir` and is not running, written since `since`
/// seconds after the epoch when that is given.
fn resume(args: &Value) -> Result<Value, Error> {
    let seen = find(None);
    let is_live = |id: &str| seen.iter().any(|s| s.live && s.id.as_deref() == Some(id));
    let id = match text(args, "id") {
        Some(id) => id.to_string(),
        None => {
            let dir = PathBuf::from(required(args, "dir")?);
            let since = args.get("since").and_then(Value::as_u64).unwrap_or(0);
            let since = SystemTime::UNIX_EPOCH + Duration::from_secs(since);
            worked_in(&dir)
                .into_iter()
                .filter(|(_, id, at)| *at >= since && !is_live(id))
                .max_by_key(|(_, _, at)| *at)
                .map(|(_, id, _)| id)
                .ok_or_else(|| {
                    Error::new(
                        Code::NotFound,
                        format!("no stopped agent worked in {}", dir.display()),
                    )
                })?
        }
    };
    if is_live(&id) {
        return Err(Error::new(
            Code::Conflict,
            format!("{id} is running; open its chat"),
        ));
    }
    let home = home_for(&id)?;
    let state = read_job(&home, &id)
        .ok_or_else(|| Error::new(Code::NotFound, format!("no background job {id}")))?;
    let projects = dirs(&home.join("projects"));
    let session = state
        .session()
        .filter(|session| transcript(&projects, session).is_some())
        .ok_or_else(|| {
            Error::new(
                Code::NotFound,
                format!("{id} has no conversation to resume"),
            )
        })?;
    let mut argv = vec!["--bg", "--resume", session];
    argv.extend(state.respawn_flags.iter().map(String::as_str));
    let dir = state.cwd.as_deref().filter(|dir| dir.is_dir());
    let out = claude(&home, &argv, dir)?;
    let started = attach_id(&out)
        .ok_or_else(|| Error::new(Code::Failed, "claude printed no session id"))?
        .to_string();
    confirm_in(&home, &started)?;
    Ok(json!({ "id": started, "resumed": id }))
}

/// Claude Code's lock on `pins.json`: a directory beside it, as the lock
/// library it uses makes one, removed when this is dropped.
struct PinsLock(PathBuf);

impl PinsLock {
    /// Takes the lock, clearing one left stale by a process that died
    /// holding it.
    fn take(pins: &Path) -> Result<Self, Error> {
        let lock = pins.with_extension("json.lock");
        let deadline = Instant::now() + PINS_WAIT;
        loop {
            match fs::create_dir(&lock) {
                Ok(()) => return Ok(PinsLock(lock)),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    let is_stale = fs::metadata(&lock)
                        .and_then(|m| m.modified())
                        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > PINS_STALE));
                    if is_stale {
                        let _ = fs::remove_dir(&lock);
                        continue;
                    }
                }
                Err(err) => {
                    return Err(Error::new(
                        Code::Failed,
                        format!("could not lock {}: {err}", pins.display()),
                    ));
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::new(
                    Code::Unavailable,
                    format!("{} stayed locked", pins.display()),
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for PinsLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

/// Pins `ids`, or unpins them, in `<config>/jobs/pins.json`. A file that is
/// not the list of ids Claude Code writes is left as it is.
fn set_pinned(config: &Path, ids: &[&str], is_pinned: bool) -> Result<(), Error> {
    let pins = config.join("jobs").join("pins.json");
    fs::create_dir_all(config.join("jobs"))
        .map_err(|err| Error::new(Code::Failed, format!("{}: {err}", pins.display())))?;
    let _lock = PinsLock::take(&pins)?;
    let mut pinned: Vec<String> = match fs::read_to_string(&pins) {
        Ok(text) => serde_json::from_str(&text).map_err(|err| {
            Error::new(
                Code::Failed,
                format!("{} is not a list of ids: {err}", pins.display()),
            )
        })?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(err) => {
            return Err(Error::new(
                Code::Failed,
                format!("{}: {err}", pins.display()),
            ));
        }
    };
    let before = pinned.clone();
    if is_pinned {
        let had: BTreeSet<String> = pinned.iter().cloned().collect();
        pinned.extend(
            ids.iter()
                .filter(|id| !had.contains(**id))
                .map(|id| id.to_string()),
        );
    } else {
        pinned.retain(|id| !ids.contains(&id.as_str()));
    }
    if pinned == before {
        return Ok(());
    }
    let partial = pins.with_extension("json.treetop");
    let text = serde_json::to_string_pretty(&pinned).unwrap_or_else(|_| "[]".into());
    fs::write(&partial, text)
        .and_then(|()| fs::rename(&partial, &pins))
        .map_err(|err| Error::new(Code::Failed, format!("{}: {err}", pins.display())))
}

/// When each job was last woken, so it is not woken again within WAKE_AGAIN.
static WOKEN: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);

/// Keeps the jobs `ids` awake: pins them, so Claude Code's daemon does not
/// retire them for sitting idle, and starts each one that is cold again in
/// the background where it last worked, with its conversation and no new
/// message. A cold job with no conversation to resume is left alone:
/// `claude --bg --resume` would start a new job in its place that fails,
/// cold in its turn, and so on without end.
fn keep(args: &Value) -> Result<Value, Error> {
    let ids: Vec<&str> = args
        .get("ids")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(json!({ "woken": [] }));
    }
    let seen = find(None);
    let resumable = |id: &str| {
        let home = home_of(id)?;
        let projects = dirs(&home.join("projects"));
        resume_id(&home, id).filter(|s| transcript(&projects, s).is_some())
    };
    let ids: Vec<&str> = ids
        .into_iter()
        .filter(|id| {
            seen.iter().any(|s| s.live && s.id.as_deref() == Some(id)) || resumable(id).is_some()
        })
        .collect();
    if ids.is_empty() {
        return Ok(json!({ "woken": [] }));
    }
    for (home, ids) in by_home(&ids) {
        set_pinned(&home, &ids, true)?;
    }
    let mut woken = Vec::new();
    for id in ids {
        let Some(agent) = seen.iter().find(|s| s.id.as_deref() == Some(id)) else {
            continue;
        };
        if agent.live {
            continue;
        }
        {
            let mut at = WOKEN.lock().unwrap_or_else(PoisonError::into_inner);
            if at.get(id).is_some_and(|at| at.elapsed() < WAKE_AGAIN) {
                continue;
            }
            at.insert(id.to_string(), Instant::now());
        }
        let Some(session) = resumable(id) else {
            continue;
        };
        let dir = Some(agent.dir.as_path()).filter(|dir| dir.is_dir());
        let Some(home) = home_of(id) else {
            continue;
        };
        let Ok(output) = claude(&home, &["--bg", "--resume", &session], dir) else {
            continue;
        };
        match attach_id(&output) {
            // It came up as a job of its own rather than as `id`, which
            // stays cold: the new one is no agent anyone started.
            Some(other) if other != id => {
                let _ = claude(&home, &["rm", other], None);
            }
            _ => woken.push(id),
        }
    }
    Ok(json!({ "woken": woken }))
}

/// Lets job `id` rest: unpins it, and stops it if it runs.
fn stop(args: &Value) -> Result<Value, Error> {
    let id = required(args, "id")?;
    let home = home_for(id)?;
    set_pinned(&home, &[id], false)?;
    if find(None)
        .iter()
        .any(|s| s.live && s.id.as_deref() == Some(id))
    {
        claude(&home, &["stop", id], None)?;
    }
    Ok(json!({}))
}

/// Deletes a background session, running or not, so nothing finds it again:
/// `claude rm`. A session that entered a tree with `EnterWorktree` hands that
/// tree back through the `WorktreeRemove` hook as it goes.
fn remove(args: &Value) -> Result<Value, Error> {
    let id = required(args, "id")?;
    let home = home_for(id)?;
    set_pinned(&home, &[id], false)?;
    claude(&home, &["rm", id], None)?;
    Ok(json!({}))
}

/// Every background job that worked in `dir` or under it, in any state:
/// failed ones too, which no report shows.
fn jobs_in(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut ids: Vec<(PathBuf, String)> = worked_in(dir)
        .into_iter()
        .map(|(home, id, _)| (home, id))
        .collect();
    ids.sort();
    ids
}

/// Every background job that worked in `dir` or under it, in any config
/// dir, with that dir and when its state was last written.
fn worked_in(dir: &Path) -> Vec<(PathBuf, String, SystemTime)> {
    config_dirs()
        .into_iter()
        .flat_map(|home| {
            dirs(&home.join("jobs"))
                .into_iter()
                .filter_map(|job| {
                    let state = job.join("state.json");
                    let worked = job_state(&fs::read_to_string(&state).ok()?)?.dir()?;
                    let at = fs::metadata(&state).and_then(|m| m.modified()).ok()?;
                    let id = job.file_name()?.to_str()?.to_string();
                    worked.starts_with(dir).then(|| (home.clone(), id, at))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `ids` grouped by the config dir each belongs to.
fn by_home<'a>(ids: &[&'a str]) -> Vec<(PathBuf, Vec<&'a str>)> {
    let mut groups: Vec<(PathBuf, Vec<&'a str>)> = Vec::new();
    for id in ids {
        let Some(home) = home_of(id) else {
            continue;
        };
        match groups.iter_mut().find(|(h, _)| *h == home) {
            Some((_, group)) => group.push(id),
            None => groups.push((home, vec![id])),
        }
    }
    groups
}

/// Deletes every background job that worked in `dir`, running or not, so a
/// tree handed back keeps none of them, and nothing keeps them awake.
fn clear(args: &Value) -> Result<Value, Error> {
    let dir = PathBuf::from(required(args, "dir")?);
    let ids = jobs_in(&dir);
    if ids.is_empty() {
        return Ok(json!({ "removed": [], "failed": [] }));
    }
    for (home, _) in &ids {
        let here: Vec<&str> = ids
            .iter()
            .filter(|(h, _)| h == home)
            .map(|(_, id)| id.as_str())
            .collect();
        set_pinned(home, &here, false)?;
    }
    let (mut removed, mut failed) = (Vec::new(), Vec::new());
    for (home, id) in ids {
        match claude(&home, &["rm", &id], None) {
            Ok(_) => removed.push(id),
            Err(err) => failed.push(format!("{id}: {err}")),
        }
    }
    Ok(json!({ "removed": removed, "failed": failed }))
}

/// Where Claude Code asks how much of the plan is used, as `/usage` does.
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

/// How long a reading of the plan is used before it is asked for again.
const USAGE_EVERY: Duration = Duration::from_secs(60);

/// How long after a failed ask the plan is not asked for again, so an
/// outage or a rate limit is never pressed on.
const USAGE_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// How long one ask gets.
const USAGE_LIMIT: Duration = Duration::from_secs(10);

/// `name` in `CLAUDE_CONFIG_DIR`, else in the home directory under
/// `inside`, as Claude Code keeps its account files.
fn account_path(name: &str, inside: &str) -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => Some(Path::new(&dir).join(name)),
        None => std::env::home_dir().map(|home| Path::new(&home).join(inside).join(name)),
    }
}

/// A limit's name on screen, from its kind and the model it is scoped to.
fn limit_name(kind: &str, model: Option<&str>) -> String {
    let name = match kind {
        "session" => "5-hour".to_string(),
        "weekly_all" | "weekly_scoped" => "weekly".to_string(),
        other => other.replace('_', " "),
    };
    match model {
        Some(model) => format!("{name} {model}"),
        None => name,
    }
}

/// The plan's limits from `utilization`, as the usage endpoint answers and
/// Claude Code caches it, read at `at`.
fn plan(utilization: &Value, at: Option<u64>) -> Option<Plan> {
    let limits = utilization
        .get("limits")?
        .as_array()?
        .iter()
        .filter_map(|limit| {
            let model = limit
                .pointer("/scope/model/display_name")
                .and_then(Value::as_str);
            let percent = limit.get("percent")?.as_f64()?;
            Some(Limit {
                name: limit_name(limit.get("kind")?.as_str()?, model),
                percent: percent.round().clamp(0.0, 1000.0) as u64,
                resets_at: limit
                    .get("resets_at")
                    .and_then(Value::as_str)
                    .and_then(crate::pool::seconds),
            })
        })
        .collect();
    Some(Plan { limits, at })
}

/// The plan as Claude Code last fetched it for `/usage`, from the text of
/// its `.claude.json`.
fn cached_plan(text: &str) -> Option<Plan> {
    let account: Value = serde_json::from_str(text).ok()?;
    let cached = account.get("cachedUsageUtilization")?;
    let at = cached
        .get("fetchedAtMs")
        .and_then(Value::as_u64)
        .map(|ms| ms / 1000);
    plan(cached.get("utilization")?, at)
}

/// Claude Code's login, from the text of its `.credentials.json`, while it
/// has not expired at `now_ms`. It is never refreshed here: a refresh
/// replaces the token Claude Code holds, and would sign it out.
fn token(text: &str, now_ms: u64) -> Option<String> {
    let credentials: Value = serde_json::from_str(text).ok()?;
    let oauth = credentials.get("claudeAiOauth")?;
    let expires = oauth.get("expiresAt").and_then(Value::as_u64)?;
    (expires > now_ms)
        .then(|| oauth.get("accessToken")?.as_str().map(str::to_string))
        .flatten()
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
}

/// Asks how much of the plan is used now, with Claude Code's login.
fn fetch_plan() -> Result<Plan, String> {
    let credentials = account_path(".credentials.json", ".claude")
        .and_then(|path| fs::read_to_string(path).ok())
        .ok_or("no Claude Code login to ask with")?;
    let token = token(
        &credentials,
        u64::try_from(now().as_millis()).unwrap_or(u64::MAX),
    )
    .ok_or("Claude Code's login has expired; it renews it when next used")?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(USAGE_LIMIT))
        .build()
        .into();
    let mut response = agent
        .get(USAGE_URL)
        .header("Authorization", &format!("Bearer {token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .call()
        .map_err(|err| format!("{USAGE_URL}: {err}"))?;
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|err| format!("{USAGE_URL}: {err}"))?;
    let body: Value = serde_json::from_str(&text).map_err(|err| format!("{USAGE_URL}: {err}"))?;
    plan(&body, Some(now().as_secs())).ok_or_else(|| format!("{USAGE_URL} gave no limits"))
}

/// The last plan read here, and when the next ask may go.
struct Asked {
    plan: Option<Plan>,
    next: Instant,
}

static ASKED: LazyLock<Mutex<Option<Asked>>> = LazyLock::new(Mutex::default);

/// How much of the plan is used: asked of Anthropic as `/usage` asks, at
/// most every USAGE_EVERY, else the latest reading, here or Claude Code's;
/// none when there is neither.
fn usage() -> Result<Value, Error> {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    if asked.as_ref().is_none_or(|a| Instant::now() >= a.next) {
        let fetched = fetch_plan();
        let wait = if fetched.is_ok() {
            USAGE_EVERY
        } else {
            USAGE_BACKOFF
        };
        let last = asked.take().and_then(|a| a.plan);
        *asked = Some(Asked {
            plan: fetched.ok().or(last),
            next: Instant::now() + wait,
        });
    }
    let cached = || {
        account_path(".claude.json", "")
            .and_then(|path| fs::read_to_string(path).ok())
            .as_deref()
            .and_then(cached_plan)
    };
    // Whichever reading is newer: Claude Code may have asked since.
    let plan = [asked.as_ref().and_then(|a| a.plan.clone()), cached()]
        .into_iter()
        .flatten()
        .max_by_key(|plan| plan.at)
        .unwrap_or_default();
    serde_json::to_value(plan).map_err(|err| Error::new(Code::Failed, err.to_string()))
}

/// Answers one request as the Claude Code plugin.
pub fn op(op: &str, args: &Value) -> Result<Value, Error> {
    match op {
        "describe" => Ok(json!({
            "protocol": PROTOCOL,
            "name": "claude",
            "kind": "agent",
            "ops": [
                "start", "find", "attach", "send", "resume", "stop", "remove", "keep", "clear",
                "usage",
            ],
            // The prompt box sits between two rules; a permission or
            // question dialog takes its place and numbers its choices. The
            // agent view, which `claude attach` goes back to, prompts for a
            // new session and offers to return.
            "screen": {
                "input": "❯",
                "rule": "─",
                "dialogs": ["Do you want to", "❯ 1."],
                "away": ["describe a task for a new session", "enter to return"],
            },
        })),
        "find" => {
            let dirs: Option<Vec<PathBuf>> = serde_json::from_value(args["dirs"].clone()).ok();
            Ok(json!({ "agents": find(dirs.as_deref()) }))
        }
        "start" => start(args),
        "attach" => Ok(json!({ "argv": attach_job(required(args, "id")?) })),
        "send" => send(args),
        "resume" => resume(args),
        "usage" => usage(),
        "stop" => stop(args),
        "remove" => remove(args),
        "keep" => keep(args),
        "clear" => clear(args),
        _ => Err(Error::new(
            Code::Unsupported,
            format!("claude does not answer {op}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks::Mark;

    #[test]
    fn a_reply_behind_a_large_snapshot_still_counts_as_the_last_turn() {
        // Claude Code can write a snapshot bigger than the tail after a reply.
        let dir = std::env::temp_dir().join(format!("treetop-turn-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let reply = r#"{"type":"assistant","timestamp":"2026-11-06T16:57:15.149Z","message":{}}"#;
        let snapshot = format!(
            r#"{{"type":"attachment","snapshot":"{}"}}"#,
            "x".repeat(150 * 1024)
        );
        fs::write(&path, format!("{reply}\n{snapshot}\n")).unwrap();
        assert_eq!(last_turn_in(&path), Some(1_793_984_235));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_session_was_answered_at_the_last_prompt_typed_to_it() {
        // A prompt typed, then what Claude Code writes as user entries that
        // nobody typed: a tool's result, a task's notification, a `!`
        // command and a local command's record.
        let tail = r#"{"type":"user","origin":{"kind":"human"},"timestamp":"2026-11-06T16:57:15.149Z","message":{"content":"Postgres, please"}}
{"type":"assistant","timestamp":"2026-11-06T16:57:20.000Z","message":{}}
{"type":"user","timestamp":"2026-11-06T16:58:00.000Z","message":{"content":[{"type":"tool_result","content":"ok"}]}}
{"type":"user","origin":{"kind":"task-notification"},"timestamp":"2026-11-06T16:59:00.000Z","message":{"content":"<task-notification>"}}
{"type":"user","origin":{"kind":"human"},"timestamp":"2026-11-06T17:00:00.000Z","message":{"content":"<bash-input>ls</bash-input>"}}
{"type":"user","origin":{"kind":"human"},"isMeta":true,"timestamp":"2026-11-06T17:01:00.000Z","message":{"content":"<local-command-caveat>"}}"#;
        assert_eq!(last_prompt(tail), Some(1_793_984_235));
        assert_eq!(last_prompt(r#"{"type":"assistant","message":{}}"#), None);
    }

    #[test]
    fn a_session_last_worked_at_its_last_turn_not_its_bookkeeping() {
        // Claude Code writes an away summary and its own records into the
        // transcript minutes after a turn, with no turn run.
        let tail = r#"{"type":"user","timestamp":"2026-11-06T16:56:40.000Z"}
{"type":"assistant","timestamp":"2026-11-06T16:57:15.149Z","message":{}}
{"type":"system","subtype":"away_summary","timestamp":"2026-11-06T17:03:20.644Z"}
{"type":"permission-mode","permissionMode":"default"}
{"type":"custom-title","customTitle":"x"}"#;
        assert_eq!(last_turn(tail), Some(1_793_984_235));
        // A slash command or a `!` command writes user entries but runs no
        // turn, so it does not count either.
        let tail = r#"{"type":"assistant","timestamp":"2026-11-06T16:57:15.149Z","message":{}}
{"type":"user","isMeta":true,"timestamp":"2026-11-07T09:00:00.000Z","message":{"content":"<local-command-caveat>"}}
{"type":"user","timestamp":"2026-11-07T09:00:01.000Z","message":{"content":"<command-name>/login</command-name>"}}
{"type":"user","timestamp":"2026-11-07T09:00:05.000Z","message":{"content":"<bash-input>gh pr comment 766</bash-input>"}}"#;
        assert_eq!(last_turn(tail), Some(1_793_984_235));
        // Nor does a reply Claude Code writes itself, with no turn run.
        let tail = r#"{"type":"assistant","timestamp":"2026-11-06T16:57:15.149Z","message":{"model":"claude-opus-5-5"}}
{"type":"assistant","timestamp":"2026-11-06T17:57:30.000Z","message":{"model":"<synthetic>","content":[{"type":"text","text":"No response requested."}]}}"#;
        assert_eq!(last_turn(tail), Some(1_793_984_235));
        // A tail cut mid-entry, or with no turn in it, says nothing.
        assert_eq!(
            last_turn(
                r#"tamp":"2026"}
{"type":"system","timestamp":"2026-11-06T17:03:20.644Z"}"#
            ),
            None
        );
    }

    #[test]
    fn a_session_says_the_text_of_its_last_reply_and_nothing_while_a_tool_runs() {
        let asked = r#"{"type":"user","origin":{"kind":"human"},"message":{"content":"Where should the inbox sit?"}}
{"type":"assistant","message":{"model":"claude-opus-5-5","content":[{"type":"thinking","thinking":"..."}]}}
{"type":"assistant","message":{"model":"claude-opus-5-5","content":[{"type":"text","text":"Beside the list, or under it?"}]}}
{"type":"assistant","isSidechain":true,"message":{"model":"claude-opus-5-5","content":[{"type":"text","text":"a subagent's"}]}}
{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"No response requested."}]}}
{"type":"system","subtype":"away_summary"}"#;
        assert_eq!(
            last_words(asked),
            Some(Some("Beside the list, or under it?".into())),
            "a finished turn's question, past Claude Code's own records"
        );
        let answered = format!(
            "{asked}\n{}",
            r#"{"type":"user","origin":{"kind":"human"},"message":{"content":"Beside it"}}"#
        );
        assert_eq!(
            last_words(&answered),
            Some(Some("Beside the list, or under it?".into())),
            "a message of yours last leaves its words as they were"
        );
        let running = format!(
            "{answered}\n{}",
            r#"{"type":"assistant","message":{"model":"claude-opus-5-5","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{}}]}}"#
        );
        assert_eq!(last_words(&running), Some(None), "a tool call under way");
        assert_eq!(last_words(r#"{"type":"user","message":{}}"#), None);
    }

    #[test]
    fn a_session_was_answered_by_a_tool_call_of_its_own() {
        let tail = r#"{"type":"assistant","timestamp":"2026-11-06T16:57:15.149Z","message":{"content":[{"type":"tool_use","name":"Bash"}]}}
{"type":"assistant","isSidechain":true,"timestamp":"2026-11-06T16:58:00.000Z","message":{"content":[{"type":"tool_use","name":"Read"}]}}
{"type":"assistant","timestamp":"2026-11-06T16:59:00.000Z","message":{"content":[{"type":"text","text":"Which?"}]}}
{"type":"user","timestamp":"2026-11-06T17:00:00.000Z","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#;
        assert_eq!(last_tool_call(tail), Some(1_793_984_235));
        assert_eq!(last_tool_call(r#"{"type":"assistant","message":{}}"#), None);
    }

    /// The shape of a session file as Claude Code 2.1 writes it.
    const SESSION: &str = r#"{"pid":2263518,"sessionId":"e6b79280-2509-446f-ab75-bf36407bf701",
      "cwd":"/home/me/app","startedAt":1791475782827,"procStart":"163482243","version":"2.1.294",
      "kind":"bg","entrypoint":"cli","tmux":null,"name":"trading-card-check","nameSource":"auto",
      "status":"waiting","updatedAt":1791637420174}"#;

    fn session() -> Session {
        serde_json::from_str(SESSION).unwrap()
    }

    fn here() -> PathBuf {
        PathBuf::from("/p/4/app")
    }

    /// A config dir under the temp dir with a live session, run as this
    /// test's own process, working in each of `dirs`, each with a
    /// transcript; and the transcripts, in the same order.
    fn config_with_sessions(name: &str, dirs: &[&Path]) -> (PathBuf, Vec<PathBuf>) {
        let home =
            std::env::temp_dir().join(format!("treetop-claude-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("sessions")).unwrap();
        fs::create_dir_all(home.join("projects/p")).unwrap();
        let pid = std::process::id();
        let start = live::stat(pid).unwrap().start;
        let transcripts = dirs
            .iter()
            .enumerate()
            .map(|(n, dir)| {
                let id = format!("{n:08}-0000-0000-0000-000000000000");
                let session = json!({"pid": pid, "sessionId": id, "cwd": dir,
                    "procStart": start.to_string(), "kind": "bg"});
                fs::write(home.join(format!("sessions/{n}.json")), session.to_string()).unwrap();
                let transcript = home.join(format!("projects/p/{id}.jsonl"));
                let line = json!({"type": "user", "cwd": dir, "message": {"content": "hi"}});
                fs::write(&transcript, format!("{line}\n")).unwrap();
                transcript
            })
            .collect();
        (home, transcripts)
    }

    #[test]
    fn a_transcript_gone_or_not_looked_at_for_a_while_is_forgotten() {
        let (home, transcripts) = config_with_sessions(
            "forget",
            &[
                Path::new("/p/1/app"),
                Path::new("/p/2/app"),
                Path::new("/p/3/app"),
            ],
        );
        let [kept, gone, stale] = [0, 1, 2].map(|n| transcripts[n].clone());
        for path in [&kept, &gone, &stale] {
            spend(path);
        }
        fs::remove_file(&gone).unwrap();
        let now = Instant::now();
        KNOWN.lock().unwrap().get_mut(&stale).unwrap().looked_at =
            now.checked_sub(FORGET + Duration::from_secs(1)).unwrap();
        forget(now);
        let known = KNOWN.lock().unwrap();
        assert!(known.contains_key(&kept));
        assert!(!known.contains_key(&gone), "its file is gone");
        assert!(!known.contains_key(&stale), "no session has asked for it");
        drop(known);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn spend_counts_each_reply_of_a_long_transcript_once() {
        let home =
            std::env::temp_dir().join(format!("treetop-claude-spend-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let path = home.join("long.jsonl");
        let reply = |n: usize| {
            format!(
                "{}\n",
                json!({"type": "assistant", "message": {"id": format!("m{n}"),
                    "usage": {"input_tokens": 1, "output_tokens": 2,
                              "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0},
                    "content": [{"type": "text", "text": "y".repeat(2_000)}]}})
            )
        };
        let text: String = (0..2_000).map(reply).collect();
        fs::write(&path, &text).unwrap();
        let spent = spend(&path);
        assert_eq!((spent.input, spent.output), (2_000, 4_000));
        // Read again, nothing new is counted.
        assert_eq!(spend(&path).output, 4_000);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn find_asked_for_some_dirs_reads_no_transcript_outside_them() {
        let (here, there) = (Path::new("/p/4/app"), Path::new("/q/7/web"));
        let (home, transcripts) = config_with_sessions("scoped", &[here, there]);
        let seen = live_sessions(&home, Some(&[PathBuf::from("/p")]));
        assert_eq!(
            seen.iter().map(|s| s.dir.as_path()).collect::<Vec<_>>(),
            [here]
        );
        let known = KNOWN.lock().unwrap();
        assert!(known.contains_key(&transcripts[0]), "its own is read");
        assert!(!known.contains_key(&transcripts[1]), "the other is not");
        drop(known);
        // Asked for no dirs, as a plugin caller may, it finds them all.
        assert_eq!(live_sessions(&home, None).len(), 2);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_live_session_is_seen_with_its_name_status_and_chat() {
        let seen = live_session(
            &config_dir().unwrap_or_default(),
            &session(),
            Some(163482243),
            here(),
        )
        .unwrap();
        assert_eq!(seen.name, "trading-card-check");
        assert_eq!(seen.status.as_deref(), Some("waiting"));
        assert!(seen.background && seen.live);
        assert_eq!(seen.id.as_deref(), Some("e6b79280"));
        assert_eq!(
            seen.attach,
            Some(vec!["claude".into(), "attach".into(), "e6b79280".into()])
        );
    }

    #[test]
    fn a_cleared_session_is_attached_by_its_job_not_its_new_session_id() {
        // `/clear` gives a background session a new session id, and its
        // job keeps the old one: `claude attach` knows only the job's.
        let cleared: Session = serde_json::from_str(
            &SESSION.replace(r#""kind":"bg""#, r#""kind":"bg","jobId":"3a578b49""#),
        )
        .unwrap();
        let seen = live_session(
            &config_dir().unwrap_or_default(),
            &cleared,
            Some(163482243),
            here(),
        )
        .unwrap();
        assert_eq!(seen.id.as_deref(), Some("3a578b49"));
        assert_eq!(
            seen.attach,
            Some(vec!["claude".into(), "attach".into(), "3a578b49".into()])
        );
    }

    #[test]
    fn an_interactive_session_has_no_attach_command() {
        let interactive: Session =
            serde_json::from_str(&SESSION.replace(r#""kind":"bg""#, r#""kind":"interactive""#))
                .unwrap();
        let seen = live_session(
            &config_dir().unwrap_or_default(),
            &interactive,
            Some(163482243),
            here(),
        )
        .unwrap();
        assert!(!seen.background);
        assert_eq!((seen.attach, seen.id), (None, None));
    }

    #[test]
    fn an_exited_or_reused_pid_is_no_live_session() {
        assert_eq!(
            live_session(&config_dir().unwrap_or_default(), &session(), None, here()),
            None
        );
        assert_eq!(
            live_session(
                &config_dir().unwrap_or_default(),
                &session(),
                Some(999),
                here()
            ),
            None
        );
    }

    #[test]
    fn takes_the_last_cwd_and_skips_one_cut_off_by_the_tail() {
        let tail = concat!(
            r#"d":"/p/4/app","type":"user"}"#,
            "\n",
            r#"{"cwd":"/p/11/app","type":"assistant"}"#,
            "\n",
            r#"{"cwd":"/p/11/app/ui","message":"a \"quoted\" cwd\":\"/nope\""}"#,
            "\n",
            r#"{"cwd":"/p/1"#,
        );
        assert_eq!(last_cwd(tail), Some(PathBuf::from("/p/11/app/ui")));
        assert_eq!(last_cwd("no entries"), None);
    }

    /// Tree 4 of the marks fixture, its job `j4` having asked "Where should
    /// the inbox sit?" with its report written at `wrote`, read the way
    /// treetop reads it: its running session under a config dir of its own,
    /// at `status`, whose transcript is `transcript`. What its row's mark
    /// says, and whether the tree needs you.
    fn tree_four_with_session(status: &str, wrote: &str, transcript: &str) -> (Mark, bool) {
        // Windows takes no `:` in a file name.
        let home = std::env::temp_dir().join(format!(
            "treetop-claude-asks-{status}-{}-{}",
            wrote.replace(':', ""),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("sessions")).unwrap();
        fs::create_dir_all(home.join("projects/p")).unwrap();
        let pid = std::process::id();
        let id = "0b5e1100-0000-0000-0000-000000000000";
        let session = json!({"pid": pid, "sessionId": id, "cwd": "/pool/4/app",
            "procStart": live::stat(pid).unwrap().start.to_string(), "kind": "bg",
            "jobId": "j4", "name": "inbox-rail", "status": status});
        fs::write(home.join("sessions/0.json"), session.to_string()).unwrap();
        fs::write(home.join(format!("projects/p/{id}.jsonl")), transcript).unwrap();
        let seen = live_sessions(&home, None);
        let _ = fs::remove_dir_all(&home);
        let (dir, agent) = crate::agents::from_plugin("claude", seen.into_iter().next().unwrap());
        let mut app = crate::marks::tests::app();
        let wrote = crate::reports::unix(wrote).unwrap();
        for report in app.reports.iter_mut().filter(|r| r.job == "j4") {
            report.updated = std::time::UNIX_EPOCH + Duration::from_secs(wrote as u64);
        }
        let mut agents: HashMap<PathBuf, Vec<crate::agents::Agent>> = app
            .trees
            .iter()
            .map(|t| (t.path.clone(), t.agents.clone()))
            .collect();
        agents.insert(dir, vec![agent]);
        app.apply_agents(&agents);
        let four = app.trees.iter().find(|t| t.name == "4").unwrap();
        (crate::marks::row(&app, four).mark, app.needs_you(four))
    }

    #[test]
    fn an_interactive_session_says_its_last_reply_and_a_background_one_leaves_it_to_its_job() {
        let reply = r#"{"type":"assistant","cwd":"/pool/4/app","message":{"model":"claude-opus-5-5","content":[{"type":"text","text":"Beside the list, or under it?"}]}}
"#;
        let said = |kind: &str| {
            let home = std::env::temp_dir()
                .join(format!("treetop-claude-said-{kind}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&home);
            fs::create_dir_all(home.join("sessions")).unwrap();
            fs::create_dir_all(home.join("projects/p")).unwrap();
            let pid = std::process::id();
            let id = "5a1d0000-0000-0000-0000-000000000000";
            let session = json!({"pid": pid, "sessionId": id, "cwd": "/pool/4/app",
                "procStart": live::stat(pid).unwrap().start.to_string(), "kind": kind,
                "name": "inbox-rail", "status": "idle"});
            fs::write(home.join("sessions/0.json"), session.to_string()).unwrap();
            fs::write(home.join(format!("projects/p/{id}.jsonl")), reply).unwrap();
            let seen = live_sessions(&home, None);
            let _ = fs::remove_dir_all(&home);
            seen.into_iter().next().unwrap().said
        };
        assert_eq!(
            said("interactive").as_deref(),
            Some("Beside the list, or under it?")
        );
        assert_eq!(said("bg"), None, "its words are in its job's report");
    }

    #[test]
    fn an_agent_answered_since_it_asked_never_reads_asks_you_at_a_status_it_is_not_asking_in() {
        // Answered a minute after it asked, it runs a shell command.
        let answered = r#"{"type":"user","origin":{"kind":"human"},"cwd":"/pool/4/app","timestamp":"2026-11-06T16:58:00.000Z","message":{"content":"Beside the list"}}
{"type":"assistant","cwd":"/pool/4/app","timestamp":"2026-11-06T16:58:05.000Z","message":{"model":"claude-opus-5-5","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]}}
"#;
        // Claude Code's `shell`, set as a background turn ends, is a turn
        // done. A status it has yet to invent is no status, so its tree never
        // reads as asking.
        for (status, mark) in [
            ("shell", Mark::Done),
            ("idle", Mark::Done),
            ("compacting", Mark::Idle),
            ("busy", Mark::Working),
        ] {
            assert_eq!(
                tree_four_with_session(status, "2026-11-06T16:57:15.000Z", answered),
                (mark, false),
                "{status}, answered after its report"
            );
            // Its report rewritten as the answer came, as Claude Code does:
            // the tool call after it is what says it was answered.
            assert_eq!(
                tree_four_with_session(status, "2026-11-06T16:58:00.000Z", answered),
                (mark, false),
                "{status}, its report written with the answer"
            );
        }
        // Waiting is Claude Code's own word that it asks.
        assert_eq!(
            tree_four_with_session("waiting", "2026-11-06T16:57:15.000Z", answered),
            (Mark::Asks, true)
        );
    }

    #[test]
    fn a_long_context_is_measured_against_a_million_tokens() {
        assert_eq!(window(Some("claude-sonnet-4-5"), 150_000), 200_000);
        assert_eq!(window(Some("claude-sonnet-4-5"), 250_000), 1_000_000);
        assert_eq!(window(Some("claude-sonnet-4-5[1m]"), 50_000), 1_000_000);
        assert_eq!(window(Some("claude-opus-5-5"), 50_000), 1_000_000);
        assert_eq!(window(Some("claude-opus-5"), 50_000), 1_000_000);
        assert_eq!(window(Some("claude-fable-5"), 50_000), 1_000_000);
        assert_eq!(window(Some("claude-haiku-4-5-20251001"), 50_000), 200_000);
        assert_eq!(window(Some("claude-3-5-sonnet-20241022"), 50_000), 200_000);
        assert_eq!(window(None, 50_000), 200_000);
    }

    #[test]
    fn finds_the_newest_transcript_across_project_dirs() {
        let root = std::env::temp_dir().join(format!("treetop-claude-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (launch, tree) = (root.join("launch"), root.join("tree"));
        fs::create_dir_all(&launch).unwrap();
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join("s1.jsonl"), r#"{"cwd":"/p/11/app"}"#).unwrap();
        assert_eq!(
            transcript(&[launch.clone(), tree.clone()], "s1"),
            Some(tree.join("s1.jsonl"))
        );
        assert_eq!(transcript(&[launch], "s2"), None);
    }

    #[test]
    fn starts_in_the_background_with_the_prompt_after_a_double_dash() {
        assert_eq!(
            start_args(Some("END-9 fix login"), None, Some("-fix it")),
            ["--bg", "--name", "END-9 fix login", "--", "-fix it"]
        );
        assert_eq!(start_args(None, None, None), ["--bg"]);
    }

    #[test]
    fn a_session_in_a_tree_of_its_own_is_told_to_stay_there() {
        let stay = stay(Path::new("/p/7/app"));
        assert!(stay.contains("/p/7/app") && stay.contains("Do not call EnterWorktree"));
        assert_eq!(
            start_args(None, Some(&stay), Some("fix it")),
            ["--bg", "--append-system-prompt", &stay, "--", "fix it"]
        );
    }

    #[test]
    fn finds_the_attach_id_claude_prints() {
        let output = "started\n  claude attach cbcfd8c8    open in this terminal\n";
        assert_eq!(attach_id(output), Some("cbcfd8c8"));
        assert_eq!(attach_id("claude attach <id>"), None);
    }

    #[test]
    fn a_login_is_used_only_until_it_expires_and_never_refreshed() {
        let credentials =
            r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat","refreshToken":"r","expiresAt":2000}}"#;
        assert_eq!(token(credentials, 1999).as_deref(), Some("sk-ant-oat"));
        assert_eq!(
            token(credentials, 2000),
            None,
            "expired: left for Claude Code"
        );
        assert_eq!(token("{}", 0), None);
        assert_eq!(token("not json", 0), None);
    }

    #[test]
    fn reads_the_limits_as_the_usage_endpoint_answers() {
        let body = json!({
            "five_hour": { "utilization": 21.0 },
            "limits": [
                { "kind": "session", "percent": 21, "resets_at": "2026-10-27T22:00:00+00:00" },
                { "kind": "weekly_scoped", "percent": 0.4, "resets_at": null,
                  "scope": { "model": { "display_name": "Fable" } } },
                { "kind": "monthly_spend", "percent": 3 },
                { "percent": 9 },
            ],
        });
        let plan = plan(&body, Some(7)).unwrap();
        assert_eq!(plan.at, Some(7));
        let read: Vec<(&str, u64, Option<u64>)> = plan
            .limits
            .iter()
            .map(|l| (l.name.as_str(), l.percent, l.resets_at))
            .collect();
        assert_eq!(
            read,
            [
                ("5-hour", 21, Some(1_793_138_400)),
                ("weekly Fable", 0, None),
                ("monthly spend", 3, None),
            ],
            "a limit with no kind is left out"
        );
        assert_eq!(super::plan(&json!({}), None), None);
    }

    #[test]
    fn ops_it_does_not_answer_are_unsupported() {
        assert_eq!(op("list", &json!({})).unwrap_err().code, Code::Unsupported);
        assert_eq!(op("attach", &json!({})).unwrap_err().message, "no id given");
    }
}
