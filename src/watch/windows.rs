//! The watches on Windows, from ReadDirectoryChangesW. One watch covers a
//! directory and everything under it, so a tree needs one where inotify needs
//! one per directory, and each change names its file, so what git ignores is
//! dropped here by name. An open watch neither locks its directory nor stands
//! in it: the tree can still be returned or deleted.

use std::collections::HashSet;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicI32, Ordering};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_INCOMPLETE, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACTION_MODIFIED, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::{Watched, Watcher, tracked_dirs};
use crate::pool::{self, Tree};

/// Writes, creations, deletions and renames: what can change `git status`.
const MASK: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
    | FILE_NOTIFY_CHANGE_DIR_NAME
    | FILE_NOTIFY_CHANGE_SIZE
    | FILE_NOTIFY_CHANGE_LAST_WRITE;

/// Room for the changes between two drains, in `u32`s, which the call wants
/// it aligned to. More changes than fit, as an `npm ci` makes, read as one
/// change to the whole directory.
const BUFFER: usize = 16 * 1024;

/// Which changes under a watched directory count.
enum Keep {
    /// Those to a file directly in one of these directories, named relative
    /// to the watched one as `key` spells them.
    In(HashSet<String>),
    /// Those to these files.
    Named(&'static [&'static str]),
    All,
}

/// A path as changes are matched: Windows ignores case and git writes `/`.
fn key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// What a watch has seen since it was last asked.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Nothing,
    Change,
    /// The directory is gone or can no longer be watched.
    Lost,
}

/// What the system writes to while a read is pending, so it never moves.
struct Pending {
    overlapped: OVERLAPPED,
    buffer: [u32; BUFFER],
}

pub struct DirWatch {
    handle: HANDLE,
    dir: PathBuf,
    is_recursive: bool,
    keep: Keep,
    pending: *mut Pending,
    /// Whether a read is under way. A refused one still reads as pending in
    /// its `overlapped`, and waiting for it to end would never return.
    is_reading: bool,
}

// SAFETY: the handle and the allocation belong to this watch alone, and the
// system lets any thread use them.
unsafe impl Send for DirWatch {}

impl DirWatch {
    fn open(dir: &Path, is_recursive: bool, keep: Keep) -> Option<Self> {
        let name: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `name` is NUL-terminated and outlives the call.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let pending = Box::into_raw(Box::new(Pending {
            overlapped: OVERLAPPED::default(),
            buffer: [0; BUFFER],
        }));
        let mut watch = DirWatch {
            handle,
            dir: dir.to_path_buf(),
            is_recursive,
            keep,
            pending,
            is_reading: false,
        };
        watch.listen().then_some(watch)
    }

    /// Asks for the next changes. The system keeps those that come between
    /// two asks.
    fn listen(&mut self) -> bool {
        // SAFETY: no read is under way, so `pending` is this watch's to reset,
        // and it stays allocated until `drop` has seen the read end.
        self.is_reading = unsafe {
            (*self.pending).overlapped = OVERLAPPED::default();
            ReadDirectoryChangesW(
                self.handle,
                (&raw mut (*self.pending).buffer).cast::<c_void>(),
                size_of::<[u32; BUFFER]>() as u32,
                i32::from(self.is_recursive),
                MASK,
                null_mut(),
                &raw mut (*self.pending).overlapped,
                None,
            ) != 0
        };
        self.is_reading
    }

    /// Reads what has changed since the last call, without blocking.
    fn seen(&mut self) -> Seen {
        let mut seen = Seen::Nothing;
        loop {
            let mut len = 0;
            // SAFETY: `overlapped` is the one the pending read was given.
            let is_done = unsafe {
                GetOverlappedResult(
                    self.handle,
                    &raw const (*self.pending).overlapped,
                    &mut len,
                    0,
                )
            } != 0;
            if !is_done {
                // SAFETY: reads this thread's last error.
                self.is_reading = unsafe { GetLastError() } == ERROR_IO_INCOMPLETE;
                return if self.is_reading { seen } else { Seen::Lost };
            }
            // No length means more changed than the buffer holds.
            if len == 0 || (seen == Seen::Nothing && self.is_kept(len as usize)) {
                seen = Seen::Change;
            }
            if !self.listen() {
                return Seen::Lost;
            }
        }
    }

    /// Whether any of the changes in the first `len` bytes of the buffer
    /// counts.
    fn is_kept(&self, len: usize) -> bool {
        // SAFETY: the read has ended, so the buffer is this watch's to read.
        let buffer = unsafe { &(*self.pending).buffer };
        changes(&buffer[..len.div_ceil(4).min(BUFFER)])
            .iter()
            .any(|(action, name)| self.keep.has(&self.dir, *action, name))
    }
}

impl Drop for DirWatch {
    fn drop(&mut self) {
        let mut len = 0;
        // SAFETY: the read is cancelled and waited for, after which the system
        // no longer writes to `pending`, and nothing else holds it or the
        // handle.
        unsafe {
            if self.is_reading {
                let overlapped = &raw const (*self.pending).overlapped;
                CancelIoEx(self.handle, overlapped);
                GetOverlappedResult(self.handle, overlapped, &mut len, 1);
            }
            CloseHandle(self.handle);
            drop(Box::from_raw(self.pending));
        }
    }
}

impl Keep {
    fn has(&self, dir: &Path, action: u32, name: &str) -> bool {
        let path = Path::new(name);
        match self {
            Keep::All => true,
            Keep::Named(names) => names.contains(&name),
            // A directory reads as modified when something in it was added or
            // removed. That is its own change, or one git ignores.
            Keep::In(dirs) => {
                path.parent().is_some_and(|dir| dirs.contains(&key(dir)))
                    && !(action == FILE_ACTION_MODIFIED && dir.join(path).is_dir())
            }
        }
    }
}

/// Each change's action and file, from a FILE_NOTIFY_INFORMATION list: the
/// bytes to the next entry (0 in the last), the action, the bytes of the
/// name, then the name in UTF-16.
fn changes(buffer: &[u32]) -> Vec<(u32, String)> {
    let mut changes = Vec::new();
    let mut rest = buffer;
    while let [next, action, len, name @ ..] = rest {
        let units: Vec<u16> = name
            .iter()
            .flat_map(|two| [*two as u16, (*two >> 16) as u16])
            .take(*len as usize / 2)
            .collect();
        changes.push((*action, String::from_utf16_lossy(&units)));
        match rest.get(*next as usize / 4..) {
            Some(after) if *next != 0 => rest = after,
            _ => break,
        }
    }
    changes
}

impl Watcher {
    fn add(&mut self, watch: DirWatch, watched: Watched) -> i32 {
        // Never reused: a lost watch's number stays in its tree's list until
        // the tree is watched again.
        static NEXT: AtomicI32 = AtomicI32::new(0);
        let wd = NEXT.fetch_add(1, Ordering::Relaxed);
        self.dirs.insert(wd, watch);
        self.watches.insert(wd, watched);
        wd
    }

    /// Notes what changed since the last drain, without blocking.
    pub fn drain(&mut self) {
        let seen: Vec<(i32, Seen)> = self
            .dirs
            .iter_mut()
            .map(|(wd, watch)| (*wd, watch.seen()))
            .filter(|(_, seen)| *seen != Seen::Nothing)
            .collect();
        for (wd, seen) in seen {
            let is_lost = seen == Seen::Lost;
            match self.watches.get(&wd).cloned() {
                Some(Watched::Tree(tree)) => {
                    self.changed.insert(tree.clone());
                    // Watched afresh, or polled if that fails.
                    if is_lost {
                        self.relist.insert(tree);
                    }
                }
                Some(Watched::GitDir(tree)) => {
                    self.changed.insert(tree.clone());
                    self.relist.insert(tree);
                }
                Some(Watched::Refs) => {
                    self.is_refs_changed = true;
                    self.refs_watched &= !is_lost;
                }
                None => {}
            }
            if is_lost {
                self.unwatch(&[wd]);
            }
        }
    }

    pub(super) fn unwatch(&mut self, wds: &[i32]) {
        for wd in wds {
            self.watches.remove(wd);
            self.dirs.remove(wd);
        }
    }

    /// Watches the tree and its git dir, replacing any watches it had. A tree
    /// that cannot be watched in full is polled.
    pub(super) fn watch_tree(&mut self, tree: &Tree) {
        if let Some(old) = self.trees.remove(&tree.path) {
            self.unwatch(&old);
        }
        let watches = tracked_dirs(&tree.path)
            .zip(pool::git_dir(&tree.path))
            .and_then(|(dirs, git_dir)| {
                let dirs = dirs
                    .iter()
                    .filter_map(|dir| Some(key(dir.strip_prefix(&tree.path).ok()?)))
                    .collect();
                Some((
                    DirWatch::open(&tree.path, true, Keep::In(dirs))?,
                    DirWatch::open(&git_dir, false, Keep::Named(&["HEAD", "index"]))?,
                ))
            });
        let Some((files, git)) = watches else {
            self.polled.insert(tree.path.clone());
            return;
        };
        let wds = vec![
            self.add(files, Watched::Tree(tree.path.clone())),
            self.add(git, Watched::GitDir(tree.path.clone())),
        ];
        self.polled.remove(&tree.path);
        self.trees.insert(tree.path.clone(), wds);
    }

    /// Watches the repository's shared refs once: `packed-refs` and
    /// `FETCH_HEAD` in its common dir, and everything under `refs`.
    pub(super) fn watch_refs(&mut self, trees: &[Tree]) {
        if self.refs_watched {
            return;
        }
        let Some(git_dir) = trees.iter().find_map(|t| pool::git_dir(&t.path)) else {
            return;
        };
        let common = pool::common_dir(&git_dir);
        let old: Vec<i32> = self
            .watches
            .iter()
            .filter(|(_, watched)| **watched == Watched::Refs)
            .map(|(wd, _)| *wd)
            .collect();
        self.unwatch(&old);
        let packed = DirWatch::open(&common, false, Keep::Named(&["packed-refs", "FETCH_HEAD"]));
        let refs = DirWatch::open(&common.join("refs"), true, Keep::All);
        self.refs_watched = packed.is_some() && refs.is_some();
        for watch in packed.into_iter().chain(refs) {
            self.add(watch, Watched::Refs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::thread::sleep;
    use std::time::Duration;

    /// Long enough for the system to report a change just made.
    const SETTLE: Duration = Duration::from_millis(300);

    fn git(dir: &Path, args: &[&str]) {
        let is_ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-C"])
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(is_ok, "git {args:?}");
    }

    /// A repository with `src/a.rs` tracked and `out/` ignored, held as a
    /// tree and watched.
    fn watched(name: &str) -> (PathBuf, Watcher) {
        let dir = std::env::temp_dir().join(format!("treetop-watch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("out")).unwrap();
        fs::write(dir.join("src/a.rs"), "a").unwrap();
        fs::write(dir.join(".gitignore"), "out/\n").unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "a"]);
        let mut trees = pool::parse(
            r#"[{"name":"1","status":"leased","branch":"a","lease_holder":"me","path":"/p","leased_at":null,"processes":[]}]"#,
        )
        .unwrap();
        trees[0].path.clone_from(&dir);
        let mut watcher = Watcher::new();
        watcher.watch_tree(&trees[0]);
        watcher.watch_refs(&trees);
        assert!(watcher.polled.is_empty() && watcher.refs_watched);
        sleep(SETTLE);
        watcher.drain();
        watcher.changed.clear();
        watcher.relist.clear();
        watcher.is_refs_changed = false;
        (dir, watcher)
    }

    #[test]
    fn a_tracked_directory_counts_and_an_ignored_one_does_not() {
        let (dir, mut watcher) = watched("files");
        fs::write(dir.join("out/log"), "x").unwrap();
        fs::create_dir_all(dir.join("out/deep")).unwrap();
        fs::write(dir.join("out/deep/log"), "x").unwrap();
        sleep(SETTLE);
        watcher.drain();
        assert!(watcher.changed.is_empty(), "an ignored write");
        fs::write(dir.join("src/a.rs"), "changed").unwrap();
        sleep(SETTLE);
        watcher.drain();
        assert!(watcher.changed.remove(&dir), "a tracked write");
        fs::write(dir.join("src/new.rs"), "new").unwrap();
        sleep(SETTLE);
        watcher.drain();
        assert!(watcher.changed.contains(&dir), "a new file");
        assert!(watcher.relist.is_empty() && !watcher.is_refs_changed);
        drop(watcher);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_commit_changes_the_refs_and_lists_the_tree_again() {
        let (dir, mut watcher) = watched("commit");
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "b"]);
        sleep(SETTLE);
        watcher.drain();
        assert!(watcher.is_refs_changed);
        fs::write(dir.join("src/a.rs"), "changed").unwrap();
        git(&dir, &["add", "."]);
        sleep(SETTLE);
        watcher.drain();
        assert!(watcher.relist.contains(&dir), "the index moved");
        drop(watcher);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn more_changes_than_the_buffer_holds_read_as_a_change() {
        let (dir, mut watcher) = watched("overflow");
        for n in 0..3000 {
            fs::write(dir.join(format!("out/a-file-with-a-long-name-{n}")), "x").unwrap();
        }
        sleep(SETTLE);
        watcher.drain();
        assert!(watcher.changed.contains(&dir));
        drop(watcher);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_watched_tree_can_be_deleted_and_is_then_polled() {
        let (dir, mut watcher) = watched("deleted");
        fs::remove_dir_all(&dir).unwrap();
        assert!(!dir.exists(), "the watch holds nothing open");
        sleep(SETTLE);
        watcher.drain();
        assert!(watcher.changed.contains(&dir) && watcher.relist.contains(&dir));
        assert!(watcher.dirs.is_empty());
    }
}
