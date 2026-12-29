//! What changes by the second, read directly the way htop does: which processes
//! stand in each tree and the ports they listen on, from /proc, and each held
//! tree's git state. Both cost milliseconds, where a `treehouse status` costs
//! seconds.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use crate::pool::{self, Process, Tree, Work};
use crate::watch::Check;

/// The pid and cwd of every process whose cwd is readable. One that exits
/// mid-read, or belongs to another user, is skipped.
fn running() -> Vec<(PathBuf, u32)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            Some((fs::read_link(entry.path().join("cwd")).ok()?, pid))
        })
        .collect()
}

/// Groups pids under the tree their cwd is in, which is how treehouse counts
/// them: the two agree process for process.
fn assign(trees: &[Tree], running: &[(PathBuf, u32)]) -> HashMap<PathBuf, Vec<u32>> {
    let mut by_tree: HashMap<PathBuf, Vec<u32>> = HashMap::new();
    for (cwd, pid) in running {
        if let Some(tree) = pool::holding(trees, cwd) {
            by_tree.entry(tree.path.clone()).or_default().push(*pid);
        }
    }
    for pids in by_tree.values_mut() {
        pids.sort_unstable();
    }
    by_tree
}

/// The processes standing in each tree, named from /proc, with the ports they
/// listen on. A tree with none is absent from the map.
pub fn processes(trees: &[Tree]) -> HashMap<PathBuf, Vec<Process>> {
    let listening = listening();
    assign(trees, &running())
        .into_iter()
        .map(|(path, pids)| {
            let processes = pids
                .into_iter()
                .filter_map(|pid| {
                    let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
                    let ports = if listening.is_empty() {
                        Vec::new()
                    } else {
                        ports(fd_links(pid), &listening)
                    };
                    Some(Process {
                        pid,
                        name: name.trim_end().to_string(),
                        ports,
                    })
                })
                .collect();
            (path, processes)
        })
        .collect()
}

/// Listening TCP sockets by inode, from the text of `/proc/net/tcp` or `tcp6`.
/// A row's fields are slot, local address as `hex-ip:hex-port`, remote
/// address, state (`0A` is LISTEN), and its inode tenth; every other state is
/// dropped.
fn parse_listen(table: &str) -> HashMap<u64, u16> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.get(3) != Some(&"0A") {
                return None;
            }
            let port = u16::from_str_radix(fields.get(1)?.rsplit(':').next()?, 16).ok()?;
            Some((fields.get(9)?.parse().ok()?, port))
        })
        .collect()
}

/// Every listening TCP socket on the machine, IPv4 and IPv6, by inode.
fn listening() -> HashMap<u64, u16> {
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|table| fs::read_to_string(table).ok())
        .flat_map(|table| parse_listen(&table))
        .collect()
}

/// Where each of a process's file descriptors points; a socket reads as
/// `socket:[<inode>]`.
fn fd_links(pid: u32) -> Vec<PathBuf> {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .map(|fds| {
            fds.flatten()
                .filter_map(|fd| fs::read_link(fd.path()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The listening ports among a process's fd `links`, lowest first.
fn ports(links: Vec<PathBuf>, listening: &HashMap<u64, u16>) -> Vec<u16> {
    let mut ports: Vec<u16> = links
        .iter()
        .filter_map(|link| {
            let inode = link
                .to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')?
                .parse()
                .ok()?;
            listening.get(&inode).copied()
        })
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// The fields of `/proc/<pid>/stat` treetop needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub ppid: u32,
    /// When the process started, in clock ticks since boot: with the pid, it
    /// tells a live process from a later one that reused its pid.
    pub start: u64,
}

/// Parses `/proc/<pid>/stat`. The command name in field 2 may hold spaces and
/// parentheses, so fields are counted from the last `)`: ppid is field 4 and
/// the start time field 22.
// Read on Linux only; Windows asks the system for the same.
#[cfg_attr(windows, allow(dead_code))]
fn parse_stat(text: &str) -> Option<Stat> {
    let fields: Vec<&str> = text
        .get(text.rfind(')')? + 1..)?
        .split_whitespace()
        .collect();
    Some(Stat {
        ppid: fields.get(1)?.parse().ok()?,
        start: fields.get(19)?.parse().ok()?,
    })
}

/// The process's parent and creation time, a FILETIME in 100 ns steps since
/// 1601 as Claude Code records it in `procStart`; None once it has exited.
#[cfg(windows)]
pub fn stat(pid: u32) -> Option<Stat> {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_BASIC_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain Win32 calls on a handle this function opens and closes,
    // writing only into locals it owns.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let mut code = 0u32;
        let is_running = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE as u32;
        let has_times =
            GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        // The parent, asked of the process itself: a snapshot of every
        // process on the machine, taken for each agent every few seconds, was
        // most of treetop's idle CPU.
        let mut basic: PROCESS_BASIC_INFORMATION = std::mem::zeroed();
        let has_parent = NtQueryInformationProcess(
            process,
            ProcessBasicInformation,
            (&raw mut basic).cast(),
            size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            std::ptr::null_mut(),
        ) >= 0;
        CloseHandle(process);
        if !is_running || !has_times {
            return None;
        }
        let start = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        let ppid = if has_parent {
            basic.InheritedFromUniqueProcessId as u32
        } else {
            0
        };
        Some(Stat { ppid, start })
    }
}

/// The process's parent and start time; None once it has exited.
#[cfg(unix)]
pub fn stat(pid: u32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn work_in(dir: &Path, check: Check) -> Option<Work> {
    let files = match check {
        Check::Full => Work::of_status(&pool::git(dir, &["status", "--porcelain"])?),
        Check::Unpushed(known) => known,
    };
    let unpushed = unpushed(dir)?;
    Some(Work { unpushed, ..files })
}

/// How long a tree's unpushed count is kept while its refs look unchanged.
const UNPUSHED_KEPT: std::time::Duration = std::time::Duration::from_secs(120);

/// A tree's refs mark, its unpushed count and when that was counted.
type Counted = (String, usize, std::time::Instant);

static UNPUSHED: std::sync::Mutex<Option<HashMap<PathBuf, Counted>>> = std::sync::Mutex::new(None);

/// The commits on HEAD that no remote branch has: counted again only once
/// `refs_mark` changes, or after UNPUSHED_KEPT, since `rev-list` was half of
/// what each held tree cost every few seconds.
fn unpushed(dir: &Path) -> Option<usize> {
    let mark = refs_mark(dir);
    let mut kept = UNPUSHED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let kept = kept.get_or_insert_with(HashMap::new);
    if let (Some(mark), Some((was, count, at))) = (&mark, kept.get(dir))
        && mark == was
        && at.elapsed() < UNPUSHED_KEPT
    {
        return Some(*count);
    }
    let count = pool::git(dir, &["rev-list", "--count", "HEAD", "--not", "--remotes"])?
        .trim()
        .parse()
        .ok()?;
    match mark {
        Some(mark) => kept.insert(dir.to_path_buf(), (mark, count, std::time::Instant::now())),
        None => kept.remove(dir),
    };
    Some(count)
}

/// What `rev-list --count HEAD --not --remotes` depends on, read from git's
/// files: HEAD, the commit of its branch, each remote's copy of that branch,
/// and when `packed-refs` and `FETCH_HEAD` last changed. None where it
/// cannot be read, which counts afresh.
fn refs_mark(dir: &Path) -> Option<String> {
    let git_dir = pool::git_dir(dir)?;
    let common = pool::common_dir(&git_dir);
    let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let changed = |path: PathBuf| {
        fs::metadata(path)
            .and_then(|m| m.modified())
            .map(|t| format!("{t:?}"))
            .unwrap_or_default()
    };
    let head = read(git_dir.join("HEAD"));
    let mut mark = format!(
        "{head}|{}|{}",
        changed(common.join("packed-refs")),
        changed(common.join("FETCH_HEAD"))
    );
    if let Some(branch) = head.trim().strip_prefix("ref: refs/heads/") {
        mark.push_str(&read(common.join("refs/heads").join(branch)));
        for remote in fs::read_dir(common.join("refs/remotes"))
            .into_iter()
            .flatten()
            .flatten()
        {
            mark.push_str(&read(remote.path().join(branch)));
        }
    }
    Some(mark)
}

/// Git state for each tree in `checks`, read as far as its check says, in
/// parallel so one slow repository does not hold up the rest. None for a tree
/// git cannot read.
pub fn work(checks: Vec<(PathBuf, Check)>) -> HashMap<PathBuf, Option<Work>> {
    thread::scope(|scope| {
        let checks: Vec<_> = checks
            .into_iter()
            .map(|(path, check)| {
                scope.spawn(move || {
                    let work = work_in(&path, check);
                    (path, work)
                })
            })
            .collect();
        checks
            .into_iter()
            .filter_map(|check| check.join().ok())
            .collect()
    })
}

/// The repository's worktrees and their branches. It changes when a tree is
/// leased onto a branch, returned or destroyed, and costs milliseconds, so it
/// tells treetop when the slow pool listing is worth running.
pub fn worktrees(checkout: &Path) -> Option<String> {
    pool::git(checkout, &["worktree", "list", "--porcelain"]).map(|list| without_heads(&list))
}

/// What `worktrees` would say, read from git's files without running it:
/// each worktree's git dir pointer, the branch its HEAD names (not the commit
/// a detached one is on), and whether it is locked. It changes exactly when a
/// tree is added, removed, moved, locked or put on another branch, so the
/// fast clock runs `worktrees` only then; None outside a repository.
pub fn worktrees_mark(checkout: &Path) -> Option<String> {
    let common = pool::common_dir(&pool::git_dir(checkout)?);
    let branch = |head: &Path| {
        let head = fs::read_to_string(head).unwrap_or_default();
        match head.trim().strip_prefix("ref:") {
            Some(name) => name.trim().to_string(),
            None => "detached".to_string(),
        }
    };
    let mut mark = branch(&common.join("HEAD"));
    let mut trees: Vec<_> = fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    trees.sort();
    for tree in trees {
        let gitdir = fs::read_to_string(tree.join("gitdir")).unwrap_or_default();
        let locked = tree.join("locked").exists();
        mark.push_str(&format!(
            "\n{}|{}|{}|{locked}",
            tree.display(),
            gitdir.trim(),
            branch(&tree.join("HEAD"))
        ));
    }
    Some(mark)
}

/// `git worktree list --porcelain` without its `HEAD <commit>` lines: a commit
/// moves a HEAD but changes nothing about the pool, and would otherwise cost a
/// pool listing every time an agent commits.
fn without_heads(list: &str) -> String {
    list.lines()
        .filter(|line| !line.starts_with("HEAD "))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::parse;

    fn trees() -> Vec<Tree> {
        parse(
            r#"[
          {"name":"4","status":"leased","branch":"b","lease_holder":"me","path":"/p/4/app","leased_at":null,"processes":[]},
          {"name":"40","status":"leased","branch":"c","lease_holder":"me","path":"/p/40/app","leased_at":null,"processes":[]}
        ]"#,
        )
        .unwrap()
    }

    fn process(pid: u32, cwd: &str) -> (PathBuf, u32) {
        (PathBuf::from(cwd), pid)
    }

    #[test]
    fn names_a_live_process_s_parent_and_start_and_nothing_once_it_exits() {
        let mut child = std::process::Command::new("git")
            .args(["hash-object", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let seen = stat(child.id()).unwrap();
        assert_eq!(seen.ppid, std::process::id());
        assert!(seen.start >= stat(std::process::id()).unwrap().start);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(stat(child.id()), None);
    }

    #[test]
    fn assigns_processes_by_cwd_to_the_tree_they_stand_in() {
        let running = [
            process(9, "/p/4/app/ui"),
            process(3, "/p/4/app"),
            process(5, "/p/40/app/src"),
            process(7, "/home/me"),
        ];
        let by_tree = assign(&trees(), &running);
        let pids = |path: &str| by_tree[Path::new(path)].clone();
        assert_eq!(pids("/p/4/app"), [3, 9]);
        assert_eq!(pids("/p/40/app"), [5]);
        assert_eq!(by_tree.len(), 2);
    }

    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1 0 100 0 0 10 0
   1: 0100007F:9C40 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 222 1 0 20 4 30 10 -1
";
    const TCP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1467 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 497207588 1 0 100 0 0 10 0
";

    #[test]
    fn keeps_only_listening_sockets_by_inode() {
        assert_eq!(parse_listen(TCP), HashMap::from([(111, 8080)]));
        assert_eq!(parse_listen(TCP6), HashMap::from([(497207588, 5223)]));
    }

    #[test]
    fn matches_fd_links_to_listening_inodes() {
        let listening = HashMap::from([(111, 8080), (497207588, 5223), (5, 5223)]);
        let links = [
            "socket:[497207588]",
            "/dev/null",
            "socket:[999]",
            "socket:[111]",
            "socket:[5]",
        ]
        .map(PathBuf::from)
        .to_vec();
        assert_eq!(ports(links, &listening), [5223, 8080]);
    }

    #[test]
    fn the_worktree_mark_moves_with_a_new_tree_or_branch_but_not_a_commit() {
        let repo = std::env::temp_dir().join(format!("treetop-mark-{}", std::process::id()));
        let _ = fs::remove_dir_all(&repo);
        fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        let first = worktrees_mark(&repo).unwrap();
        git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        assert_eq!(worktrees_mark(&repo).unwrap(), first, "a commit");
        let tree = repo.with_extension("tree");
        let _ = fs::remove_dir_all(&tree);
        git(&["worktree", "add", "-q", "-b", "x", tree.to_str().unwrap()]);
        let added = worktrees_mark(&repo).unwrap();
        assert_ne!(added, first, "a new tree");
        git(&["-C", tree.to_str().unwrap(), "switch", "-q", "-c", "y"]);
        assert_ne!(worktrees_mark(&repo).unwrap(), added, "a new branch");
        let _ = fs::remove_dir_all(&tree);
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn a_commit_leaves_the_worktree_list_unchanged_and_a_new_branch_does_not() {
        let before =
            "worktree /p/4\nHEAD aaa\nbranch refs/heads/x\n\nworktree /p/7\nHEAD bbb\ndetached\n";
        let commit =
            "worktree /p/4\nHEAD ccc\nbranch refs/heads/x\n\nworktree /p/7\nHEAD bbb\ndetached\n";
        let branch = "worktree /p/4\nHEAD aaa\nbranch refs/heads/x\n\nworktree /p/7\nHEAD bbb\nbranch refs/heads/y\n";
        assert_eq!(without_heads(before), without_heads(commit));
        assert_ne!(without_heads(before), without_heads(branch));
    }

    #[test]
    fn reads_stat_fields_after_a_command_name_with_spaces() {
        let text = "1245653 (node (Main) x) S 1245642 1215215 1215215 0 -1 4194560 1 0 0 0 5 1 0 0 20 0 11 0 163482243 1 2 3";
        assert_eq!(
            parse_stat(text),
            Some(Stat {
                ppid: 1245642,
                start: 163482243
            })
        );
        assert_eq!(parse_stat("garbage"), None);
    }
}
