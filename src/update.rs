//! `treetop update`: installs a release over the running binary in one step,
//! checked against its published SHA-256 as `install.sh` checks it, then
//! restarts `treetop serve`'s service so the phone gets it too. A treetop
//! already open notices its binary was replaced and offers to restart in
//! place (see `is_replaced`).

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use ureq::ResponseExt as _;

/// The fork whose releases carry the Windows build.
const REPO: &str = "peyton-endo/treetop";

/// How long one download may take.
const LIMIT: Duration = Duration::from_secs(120);

/// The largest archive accepted; a release is a few megabytes.
const LARGEST: u64 = 64 * 1024 * 1024;

/// Installs `version`, such as `v0.1.52`, else the latest release, over the
/// binary that is running, saying what it does as it goes.
pub fn run(version: Option<&str>) -> Result<()> {
    println!("{}", install(version, &mut |line| println!("{line}"))?);
    Ok(())
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(LIMIT))
        .build()
        .into()
}

/// The running version, as its tag is written.
pub fn current() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

/// The latest release's tag, or why it could not be read.
pub fn latest_release() -> Result<String> {
    latest(&agent())
}

/// Whether release `tag` is newer than the one running, comparing their
/// numbers, so an older or unreadable tag never reads as an update.
pub fn is_newer(tag: &str) -> bool {
    let numbers = |tag: &str| -> Option<Vec<u64>> {
        tag.strip_prefix('v')?
            .split('.')
            .map(|part| part.parse().ok())
            .collect()
    };
    numbers(tag)
        .zip(numbers(&current()))
        .is_some_and(|(theirs, ours)| theirs > ours)
}

/// `run` without printing: `say` hears each step, and the result says what
/// was installed and whether the service was restarted on it.
pub fn install(version: Option<&str>, say: &mut dyn FnMut(&str)) -> Result<String> {
    let current = current();
    let agent = agent();
    let version = match version {
        Some(v) if v.starts_with('v') => v.to_string(),
        Some(v) => format!("v{v}"),
        None => latest(&agent)?,
    };
    let target = installed()?;
    let mut done = if version == current {
        format!(
            "treetop {current} is already installed at {}",
            target.display()
        )
    } else {
        let name = format!(
            "treetop-{version}-{}-{}.tar.gz",
            std::env::consts::OS,
            arch()?
        );
        let url = format!("https://github.com/{REPO}/releases/download/{version}/{name}");
        say(&format!("Downloading treetop {version}..."));
        let archive = download(&agent, &url)?;
        let sum = String::from_utf8(download(&agent, &format!("{url}.sha256"))?)
            .context("the checksum file is not text")?;
        verify(&archive, &sum).with_context(|| format!("{name}: nothing was installed"))?;
        replace(&target, &unpack(&archive)?)?;
        format!(
            "treetop {current} -> {version} installed at {}",
            target.display()
        )
    };
    // Restarted even when the binary was already current, since a service
    // started before an earlier install still runs the old one.
    if crate::serve::restart_service()? {
        done.push_str("\ntreetop-serve restarted on it");
    }
    Ok(done)
}

/// The latest release's tag, read from the redirect GitHub serves for it
/// rather than the API, which rate-limits anonymous callers.
fn latest(agent: &ureq::Agent) -> Result<String> {
    let url = format!("https://github.com/{REPO}/releases/latest");
    let response = agent.head(&url).call().with_context(|| url.clone())?;
    let landed = response.get_uri().path().to_string();
    tag_of(&landed).with_context(|| format!("{url} led to {landed}, which names no release"))
}

/// The tag a release page's path ends in, `/o/r/releases/tag/v0.1.52`.
fn tag_of(path: &str) -> Option<String> {
    let tag = path.strip_prefix(&format!("/{REPO}/releases/tag/"))?;
    (tag.starts_with('v') && !tag.contains('/')).then(|| tag.to_string())
}

fn arch() -> Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("amd64"),
        "aarch64" => Ok("arm64"),
        other => bail!("treetop ships no build for {other}"),
    }
}

fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>> {
    agent
        .get(url)
        .call()
        .with_context(|| url.to_string())?
        .body_mut()
        .with_config()
        .limit(LARGEST)
        .read_to_vec()
        .with_context(|| url.to_string())
}

/// Checks `bytes` against a `sha256sum` line, `<hex>  <name>`.
fn verify(bytes: &[u8], sum: &str) -> Result<()> {
    let want = sum
        .split_whitespace()
        .next()
        .context("the checksum file is empty")?;
    let got: String = ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !got.eq_ignore_ascii_case(want) {
        bail!("checksum mismatch: expected {want}, got {got}");
    }
    Ok(())
}

/// The `treetop` binary inside a release archive, unpacked with the
/// system's `tar`.
fn unpack(archive: &[u8]) -> Result<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("treetop-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let unpacked = (|| {
        let file = dir.join("treetop.tar.gz");
        fs::write(&file, archive)?;
        let status = Command::new("tar")
            .arg("xzf")
            .arg(&file)
            .arg("-C")
            .arg(&dir)
            .status()
            .context("running tar")?;
        if !status.success() {
            bail!("tar could not unpack the release: {status}");
        }
        fs::read(dir.join(format!("treetop{}", std::env::consts::EXE_SUFFIX)))
            .context("the release holds no treetop binary")
    })();
    let _ = fs::remove_dir_all(&dir);
    unpacked
}

/// Writes `binary` beside `target` and renames it over, so the swap is
/// atomic and a treetop already running keeps the file it opened.
#[cfg(unix)]
fn replace(target: &Path, binary: &[u8]) -> Result<()> {
    let partial = target.with_extension("new");
    let write = || -> std::io::Result<()> {
        fs::write(&partial, binary)?;
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o755))?;
        fs::rename(&partial, target)
    };
    write().map_err(|err| {
        let _ = fs::remove_file(&partial);
        anyhow::anyhow!(
            "could not write {}: {err}; rerun as a user who can, or with install.sh",
            target.display()
        )
    })
}

/// A running exe cannot be written over on Windows, but it can be renamed:
/// it is moved aside, to be removed by a later update once it has ended,
/// and `binary` written in its place. A failed write puts it back.
#[cfg(windows)]
fn replace(target: &Path, binary: &[u8]) -> Result<()> {
    let dir = target.parent().context("finding the binary's folder")?;
    sweep(dir, "treetop-old");
    let aside = dir.join(format!("treetop-old-{}.exe", std::process::id()));
    fs::rename(target, &aside).with_context(|| format!("moving {} aside", target.display()))?;
    if let Err(err) = fs::write(target, binary) {
        let _ = fs::rename(&aside, target);
        bail!("could not write {}: {err}", target.display());
    }
    Ok(())
}

/// Removes the `<prefix>*.exe` files in `dir` no process holds; locked
/// ones stay.
#[cfg(windows)]
fn sweep(dir: &Path, prefix: &str) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.starts_with(prefix) && name.ends_with(".exe") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The installed build: `TREETOP_BUILD` where set, else the running exe,
/// or the build beside it when it is a restart's `treetop-next-<pid>.exe`
/// copy.
#[cfg(windows)]
fn installed() -> Result<PathBuf> {
    if let Some(build) = std::env::var_os("TREETOP_BUILD") {
        return Ok(build.into());
    }
    let exe = std::env::current_exe().context("finding the running binary")?;
    Ok(build_of(&exe))
}

#[cfg(windows)]
fn build_of(exe: &Path) -> PathBuf {
    let is_copy = exe.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .to_lowercase()
            .starts_with("treetop-next")
    });
    if is_copy {
        exe.with_file_name("treetop.exe")
    } else {
        exe.to_path_buf()
    }
}

/// The path of the running binary, as installed: what `/proc/self/exe`
/// names, without the ` (deleted)` Linux adds once the file was replaced.
#[cfg(unix)]
fn installed() -> Result<PathBuf> {
    let exe = fs::read_link("/proc/self/exe")
        .or_else(|_| std::env::current_exe())
        .context("finding the running binary")?;
    Ok(without_deleted(&exe).0)
}

#[cfg(unix)]
fn without_deleted(exe: &Path) -> (PathBuf, bool) {
    let text = exe.to_string_lossy();
    match text.strip_suffix(" (deleted)") {
        Some(path) => (PathBuf::from(path), true),
        None => (exe.to_path_buf(), false),
    }
}

/// On Windows a running binary cannot be replaced: an update or install
/// writes a new build, which is one to restart on once it is newer than the
/// build was when this treetop first looked; then its path.
#[cfg(windows)]
pub fn is_replaced() -> Option<PathBuf> {
    static FIRST: std::sync::OnceLock<Option<std::time::SystemTime>> = std::sync::OnceLock::new();
    let build = installed().ok()?;
    let built = fs::metadata(&build).and_then(|m| m.modified()).ok();
    let first = (*FIRST.get_or_init(|| built))?;
    built.is_some_and(|built| built > first).then_some(build)
}

/// Copies `build` beside the running binary, so the build is not locked,
/// and keeps the build's time so it does not read as replaced again.
#[cfg(windows)]
pub fn stage(build: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe().context("finding the running binary")?;
    let dir = exe
        .parent()
        .context("finding the running binary's folder")?;
    stage_in(build, dir, std::process::id())
}

/// Each restart's copy takes a name of its own, by the process staging it:
/// every treetop before it in this console still runs, waiting on the one
/// it started, so its file is locked and cannot be copied over. Copies left
/// by treetops that have ended are removed; locked ones stay.
#[cfg(windows)]
fn stage_in(build: &Path, dir: &Path, pid: u32) -> Result<PathBuf> {
    sweep(dir, "treetop-next");
    let to = dir.join(format!("treetop-next-{pid}.exe"));
    fs::copy(build, &to)
        .with_context(|| format!("copying {} to {}", build.display(), to.display()))?;
    let built = fs::metadata(build).and_then(|m| m.modified())?;
    fs::File::options()
        .write(true)
        .open(&to)?
        .set_modified(built)?;
    Ok(to)
}

/// Whether the running binary has been replaced on disk since it started,
/// as an update or a release install does; then the path to start instead.
#[cfg(unix)]
pub fn is_replaced() -> Option<PathBuf> {
    let exe = fs::read_link("/proc/self/exe").ok()?;
    let (path, is_deleted) = without_deleted(&exe);
    (is_deleted && path.exists()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An update swaps the build while the old one may still be running:
    /// the old moves aside, the new takes its name, and a restart's copy
    /// finds the build beside it.
    #[cfg(windows)]
    #[test]
    fn an_update_moves_the_running_build_aside_and_writes_the_new_one() {
        let dir = std::env::temp_dir().join(format!("treetop-swap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let build = dir.join("treetop.exe");
        fs::write(&build, b"old").unwrap();
        replace(&build, b"new").unwrap();
        assert_eq!(fs::read(&build).unwrap(), b"new");
        let aside = dir.join(format!("treetop-old-{}.exe", std::process::id()));
        assert_eq!(fs::read(&aside).unwrap(), b"old");
        replace(&build, b"newer").unwrap();
        assert_eq!(fs::read(&build).unwrap(), b"newer");
        assert_eq!(build_of(&dir.join("treetop-next-7.exe")), build);
        assert_eq!(build_of(&build), build);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_second_restart_stages_beside_a_copy_still_running() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = std::env::temp_dir().join(format!("treetop-restage-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let build = dir.join("build.exe");
        fs::write(&build, b"new").unwrap();
        fs::write(dir.join("treetop-next-1.exe"), b"ended").unwrap();
        // A running copy is locked: a handle shared with nobody stands in.
        let running = dir.join("treetop-next-2.exe");
        fs::write(&running, b"running").unwrap();
        let lock = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&running)
            .unwrap();
        let staged = stage_in(&build, &dir, 3).unwrap();
        assert_eq!(staged, dir.join("treetop-next-3.exe"));
        assert_eq!(fs::read(&staged).unwrap(), b"new");
        assert!(
            !dir.join("treetop-next-1.exe").exists(),
            "an ended copy goes"
        );
        assert!(running.exists(), "a running copy stays");
        drop(lock);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_latest_release_is_the_tag_its_page_lands_on() {
        assert_eq!(
            tag_of("/peyton-endo/treetop/releases/tag/v0.1.52").as_deref(),
            Some("v0.1.52")
        );
        assert_eq!(
            tag_of("/peyton-endo/treetop/releases"),
            None,
            "no release yet"
        );
    }

    #[test]
    fn only_a_higher_release_reads_as_newer() {
        let current = current();
        let mut parts: Vec<u64> = current[1..]
            .split('.')
            .map(|p| p.parse().unwrap())
            .collect();
        assert!(!is_newer(&current), "the running one");
        parts[2] += 1;
        let next = format!("v{}.{}.{}", parts[0], parts[1], parts[2]);
        assert!(is_newer(&next));
        assert!(is_newer(&format!("v{}.{}.0", parts[0], parts[1] + 1)));
        assert!(!is_newer("v0.0.1"), "an older one");
        assert!(!is_newer("nightly"), "not a version");
    }

    #[test]
    fn an_archive_is_installed_only_when_its_checksum_matches() {
        let sum = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824  hello";
        assert!(verify(b"hello", sum).is_ok());
        assert!(verify(b"hellO", sum).is_err());
        assert!(verify(b"hello", "").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_binary_is_told_by_the_suffix_linux_gives_it() {
        let (path, is_deleted) =
            without_deleted(Path::new("/home/me/.local/bin/treetop (deleted)"));
        assert_eq!(path, Path::new("/home/me/.local/bin/treetop"));
        assert!(is_deleted);
        assert!(!without_deleted(Path::new("/usr/bin/treetop")).1);
    }
}
