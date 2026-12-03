//! The pool as treehouse reports it. treetop never reads treehouse's own files:
//! `treehouse status --json` is the only source of pool state, so a treehouse
//! upgrade cannot leave it reading stale state. Processes and git state, which
//! change by the second, come from `live` instead.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::agents::Agent;
use crate::ship::Ship;
use crate::sidecar::Sidecar;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    /// The TCP ports it listens on, lowest first.
    pub ports: Vec<u16>,
}

/// Uncommitted files and commits on no remote: the work a destroy loses.
/// The files are counted as a Powerlevel10k prompt counts them, so a file
/// both staged and changed since is staged and unstaged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    /// Every file `git status` lists.
    pub changed: usize,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub unpushed: usize,
}

impl Work {
    /// The files `git status --porcelain` lists, by kind; no commits.
    pub fn of_status(porcelain: &str) -> Work {
        let mut work = Work::default();
        for line in porcelain.lines().filter(|l| l.len() >= 2) {
            work.changed += 1;
            let mut codes = line.chars();
            let (index, tree) = (codes.next(), codes.next());
            if index == Some('?') {
                work.untracked += 1;
                continue;
            }
            work.staged += usize::from(index.is_some_and(|c| c != ' '));
            work.unstaged += usize::from(tree.is_some_and(|c| c != ' '));
        }
        work
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub name: String,
    pub status: String,
    pub branch: Option<String>,
    pub holder: Option<String>,
    pub path: PathBuf,
    pub leased_at: Option<String>,
    pub processes: Vec<Process>,
    /// The coding agents working in the tree, the most specific source first.
    pub agents: Vec<Agent>,
    /// None for an available tree, which treehouse keeps clean, and when git fails.
    pub work: Option<Work>,
    /// The repository's main checkout, listed above the pool so agents working
    /// in place are seen too. It is never returned or destroyed.
    pub is_main: bool,
    /// treetop's record of the lease, when treetop leased it.
    pub sidecar: Option<Box<Sidecar>>,
    /// Where its branch's work stands after its agent, as its ship plugins
    /// say.
    pub ship: Option<Box<Ship>>,
}

impl Tree {
    /// Somebody holds it, so `treehouse return` has something to release.
    pub fn is_held(&self) -> bool {
        self.status != "available"
    }

    /// When its current lease began, in seconds since the epoch: as
    /// treehouse says, else as `sidecar`, treetop's record, says. treetop
    /// writes a sidecar on trees it did not lease too, such as one it parks,
    /// so the sidecar's time can be long after the lease began. The main
    /// checkout is never handed out, so it has been its own all along; an
    /// available tree has no lease.
    pub fn lease_began(&self, sidecar: Option<&Sidecar>) -> Option<u64> {
        if self.is_main {
            return Some(0);
        }
        if !self.is_held() {
            return None;
        }
        self.leased_at
            .as_deref()
            .and_then(seconds)
            .or_else(|| sidecar.map(|s| s.leased_at))
    }

    /// `dir` is this tree or inside it, compared by path component.
    pub fn contains(&self, dir: &Path) -> bool {
        dir.starts_with(&self.path)
    }

    /// Every port a process in the tree listens on, lowest first, each once:
    /// a server on both 127.0.0.1 and ::1 holds two sockets on one port.
    pub fn ports(&self) -> Vec<u16> {
        let mut ports: Vec<u16> = self
            .processes
            .iter()
            .flat_map(|p| p.ports.iter().copied())
            .collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// Every port the tree serves, lowest first, each once, with the name
    /// of the process listening on it, so a frontend and a backend can be
    /// told apart.
    pub fn served(&self) -> Vec<(u16, String)> {
        let mut served: Vec<(u16, String)> = self
            .processes
            .iter()
            .flat_map(|p| p.ports.iter().map(|&port| (port, p.name.clone())))
            .collect();
        served.sort_unstable();
        served.dedup_by_key(|(port, _)| *port);
        served
    }
}

/// The tree `dir` is in. A tree can sit inside another, as a worktree under
/// the main checkout does, so the deepest one that contains it wins.
/// Seconds since the epoch of `time`, an RFC 3339 time as treehouse writes
/// it: `2026-10-17T12:00:00.929051246-04:00`, or ending in `Z`.
pub fn seconds(time: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| time.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (h, min, s) = (number(11..13)?, number(14..16)?, number(17..19)?);
    // After the seconds, a fraction, then the offset from UTC.
    let rest = time
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.chars().next()? {
                '+' => 1,
                '-' => -1,
                _ => return None,
            };
            let hours: i64 = rest.get(1..3)?.parse().ok()?;
            let minutes: i64 = rest.get(4..6)?.parse().ok()?;
            sign * (hours * 3_600 + minutes * 60)
        }
    };
    // Days from the civil date, after Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(days * 86_400 + h * 3_600 + min * 60 + s - offset).ok()
}

pub fn holding<'a>(trees: &'a [Tree], dir: &Path) -> Option<&'a Tree> {
    trees
        .iter()
        .filter(|t| t.contains(dir))
        .max_by_key(|t| t.path.components().count())
}

/// The main checkout as a row: the branch comes from its `HEAD` file, read
/// rather than asked of git, since it is read with every listing.
pub fn main_tree(checkout: &Path) -> Tree {
    let branch = git_dir(checkout)
        .and_then(|dir| std::fs::read_to_string(dir.join("HEAD")).ok())
        .and_then(|head| {
            head.trim()
                .strip_prefix("ref: refs/heads/")
                .map(str::to_string)
        });
    Tree {
        name: "main".into(),
        status: "checkout".into(),
        branch,
        holder: None,
        path: checkout.to_path_buf(),
        leased_at: None,
        processes: Vec::new(),
        agents: Vec::new(),
        work: None,
        is_main: true,
        sidecar: None,
        ship: None,
    }
}

/// A row for a tree not leased yet, under `path`, a stand-in its Start job
/// replaces with the tree the pool hands out.
pub fn stand_in(path: PathBuf) -> Tree {
    Tree {
        name: "new".into(),
        status: "available".into(),
        branch: None,
        holder: None,
        path,
        leased_at: None,
        processes: Vec::new(),
        agents: Vec::new(),
        work: None,
        is_main: false,
        sidecar: None,
        ship: None,
    }
}

#[derive(Deserialize)]
struct RawProcess {
    pid: u32,
    name: String,
}

#[derive(Deserialize)]
struct RawTree {
    name: String,
    status: String,
    branch: Option<String>,
    lease_holder: Option<String>,
    path: PathBuf,
    leased_at: Option<String>,
    #[serde(default)]
    processes: Vec<RawProcess>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

/// Parses `treehouse status --json`, ordered by pool number the way
/// `treehouse status` prints it.
pub fn parse(json: &str) -> Result<Vec<Tree>> {
    let raw: Vec<RawTree> =
        serde_json::from_str(json).context("reading treehouse status --json")?;
    let mut trees: Vec<Tree> = raw
        .into_iter()
        .map(|t| Tree {
            name: t.name,
            status: t.status,
            branch: non_empty(t.branch),
            holder: non_empty(t.lease_holder),
            path: t.path,
            leased_at: t.leased_at,
            processes: t
                .processes
                .into_iter()
                .map(|p| Process {
                    pid: p.pid,
                    name: p.name,
                    ports: Vec::new(),
                })
                .collect(),
            agents: Vec::new(),
            work: None,
            is_main: false,
            sidecar: None,
            ship: None,
        })
        .collect();
    trees.sort_by(|a, b| {
        let key = |t: &Tree| (t.name.parse::<u64>().unwrap_or(u64::MAX), t.name.clone());
        key(a).cmp(&key(b))
    });
    Ok(trees)
}

/// The pool of the repository `dir` belongs to, and the raw JSON it was read
/// from, for the cache.
pub fn status(dir: &Path) -> Result<(Vec<Tree>, String)> {
    let out = Command::new("treehouse")
        .args(["status", "--json"])
        .current_dir(dir)
        .output()
        .context("running treehouse status")?;
    if !out.status.success() {
        bail!(
            "treehouse status: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok((parse(&raw)?, raw))
}

/// Runs git in `dir`. `--no-optional-locks` keeps a status check, run every
/// couple of seconds, from taking the index lock out from under whoever is
/// working in the tree.
pub fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The tree's own git directory: `.git` itself in a main checkout, else the
/// directory a linked worktree's `.git` file names. Read without running git,
/// because it is asked for every few seconds.
pub fn git_dir(tree: &Path) -> Option<PathBuf> {
    let dot_git = tree.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let pointer = std::fs::read_to_string(&dot_git).ok()?;
    let dir = PathBuf::from(pointer.strip_prefix("gitdir:")?.trim());
    Some(if dir.is_relative() {
        tree.join(dir)
    } else {
        dir
    })
}

/// The directory a git dir shares with every worktree of its repository,
/// which holds the refs: named by its `commondir` file, else the git dir
/// itself.
pub fn common_dir(git_dir: &Path) -> PathBuf {
    match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(common) => git_dir.join(common.trim()),
        Err(_) => git_dir.to_path_buf(),
    }
}

/// The main checkout of the repository `dir` is in. treetop runs from there,
/// because `treehouse return` terminates every process standing in the tree it
/// returns, and treetop must not be one of them.
pub fn main_checkout(dir: &Path) -> Result<PathBuf> {
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .context("not inside a git repository")?;
    let common = PathBuf::from(common.trim());
    common
        .parent()
        .map(Path::to_path_buf)
        .context("git common dir has no parent")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = r#"[
      {"name":"10","status":"available","branch":"","lease_holder":"","path":"/p/10/app",
       "leased_at":null,"processes":[],"flavor":"git","detached":true,"lease_id":""},
      {"name":"4","status":"leased","branch":"feature/end-1-x","lease_holder":"claude:abc",
       "path":"/p/4/app","leased_at":"2026-09-24T15:23:37-04:00",
       "processes":[{"pid":42,"name":"node"}],"flavor":null,"detached":null,"lease_id":"l1"}
    ]"#;

    #[test]
    fn status_lines_count_as_a_prompt_counts_them() {
        let work =
            Work::of_status("M  staged.rs\n M edited.rs\nMM both.rs\n?? new.rs\nA  added.rs\n");
        assert_eq!(
            work,
            Work {
                changed: 5,
                staged: 3,
                unstaged: 2,
                untracked: 1,
                unpushed: 0,
            }
        );
        assert_eq!(Work::of_status(""), Work::default());
    }

    #[test]
    fn parses_and_orders_by_pool_number() {
        let trees = parse(STATUS).unwrap();
        assert_eq!(
            trees.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["4", "10"]
        );
        assert_eq!(trees[0].branch.as_deref(), Some("feature/end-1-x"));
        assert_eq!(
            trees[0].processes,
            [Process {
                pid: 42,
                name: "node".into(),
                ports: vec![]
            }]
        );
        assert!(trees[0].is_held());
    }

    #[test]
    fn empty_branch_and_holder_read_as_none() {
        let trees = parse(STATUS).unwrap();
        assert_eq!(trees[1].branch, None);
        assert_eq!(trees[1].holder, None);
        assert!(!trees[1].is_held());
    }

    #[test]
    fn ports_are_listed_once_lowest_first_across_processes() {
        let mut tree = parse(STATUS).unwrap().remove(0);
        let process = |pid, ports: &[u16]| Process {
            pid,
            name: "node".into(),
            ports: ports.to_vec(),
        };
        tree.processes = vec![process(1, &[5223, 9229]), process(2, &[5223, 3000])];
        assert_eq!(tree.ports(), [3000, 5223, 9229]);
    }

    #[test]
    fn the_deepest_tree_holds_a_dir_inside_two() {
        let mut trees = parse(STATUS).unwrap();
        trees.push(main_tree(Path::new("/p/4")));
        assert_eq!(holding(&trees, Path::new("/p/4/app/ui")).unwrap().name, "4");
        assert_eq!(
            holding(&trees, Path::new("/p/4/docs")).unwrap().name,
            "main"
        );
        assert!(holding(&trees, Path::new("/elsewhere")).is_none());
    }

    #[test]
    fn contains_compares_whole_path_components() {
        let tree = &parse(STATUS).unwrap()[0];
        assert!(tree.contains(Path::new("/p/4/app/ui/src")));
        assert!(!tree.contains(Path::new("/p/40/app")));
    }
}
