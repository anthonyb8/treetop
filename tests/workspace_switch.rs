//! A shell opened in a tree keeps running while `w` is on another workspace,
//! the way a user leaves a repository for another and comes back: treetop
//! runs in a terminal of its own against two pooled repositories, a
//! stand-in `treehouse` that lists each one's tree, and a stand-in `$SHELL`
//! that writes down its process id.
// These tests drive fake programs written as sh scripts.
#![cfg(unix)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ROWS: u16 = 50;
const COLS: u16 = 200;

/// Writes a stand-in tool, put in place whole: treetop may be running the
/// one it replaces.
fn write_script(path: &Path, body: &str) {
    let new = path.with_extension("new");
    fs::write(&new, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&new, path).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-C"])
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository at `root/<name>` with tree 1 of its pool leased at
/// `root/<name>-trees/1`, as `treehouse status --json` lists it.
fn repository(root: &Path, name: &str) -> (PathBuf, String) {
    let checkout = root.join(name);
    fs::create_dir_all(&checkout).unwrap();
    git(&checkout, &["init", "-q", "-b", "main"]);
    git(&checkout, &["commit", "-q", "--allow-empty", "-m", "start"]);
    let tree = root.join(format!("{name}-trees/1"));
    git(
        &checkout,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("{name}-work"),
            tree.to_str().unwrap(),
        ],
    );
    let status = serde_json::json!([{
        "name": "1",
        "status": "leased",
        "branch": format!("{name}-work"),
        "lease_holder": "me",
        "path": tree,
        "leased_at": null,
        "processes": [],
    }]);
    (checkout, status.to_string())
}

/// The name treetop's cache gives a checkout's listing: its path's FNV-1a.
fn cache_key(checkout: &Path) -> String {
    let hash = checkout
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{hash:016x}")
}

/// treetop in a pseudo-terminal, its screen parsed as it draws.
struct Screen {
    child: Child,
    input: File,
    parser: Arc<Mutex<vt100::Parser>>,
}

impl Screen {
    fn start(command: &mut Command) -> Screen {
        let (mut master, mut slave) = (0, 0);
        let size = libc::winsize {
            ws_row: ROWS,
            ws_col: COLS,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: openpty writes two fresh descriptors into the out-pointers.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                &size,
            )
        };
        assert_eq!(opened, 0, "openpty");
        // SAFETY: both are fresh descriptors nobody else owns.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let slave = File::from(slave);
        command
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave));
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().unwrap();
        let master = File::from(master);
        let parser = Arc::new(Mutex::new(vt100::Parser::new(ROWS, COLS, 0)));
        let mut reader = master.try_clone().unwrap();
        let screen = Arc::clone(&parser);
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            while let Ok(read) = reader.read(&mut buffer) {
                if read == 0 {
                    return;
                }
                screen.lock().unwrap().process(&buffer[..read]);
            }
        });
        Screen {
            child,
            input: master,
            parser,
        }
    }

    fn text(&self) -> String {
        self.parser.lock().unwrap().screen().contents()
    }

    fn press(&mut self, keys: &str) {
        self.input.write_all(keys.as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }

    /// Waits until `is_there` holds of the screen, failing with what it shows.
    fn wait_for(&self, what: &str, is_there: impl Fn(&str) -> bool) {
        let started = Instant::now();
        loop {
            let text = self.text();
            if is_there(&text) {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "waited for {what}:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Makes the terminal `cols` by `rows`, as a user dragging its window
    /// does: treetop hears of it as SIGWINCH.
    fn resize(&mut self, cols: u16, rows: u16) {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        self.parser
            .lock()
            .unwrap()
            .screen_mut()
            .set_size(rows, cols);
        // SAFETY: TIOCSWINSZ reads the winsize it is given on a descriptor
        // this owns.
        let set = unsafe { libc::ioctl(self.input.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        assert_eq!(set, 0, "TIOCSWINSZ");
    }

    /// Waits until the bottom bar's badge names `workspace`.
    fn wait_on(&self, workspace: &str) {
        let badge = format!("treetop · {workspace}");
        self.wait_for(&badge, |text| {
            text.lines().last().is_some_and(|bar| bar.contains(&badge))
        });
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_running(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// The process ids the stand-in shell wrote down, one per start.
fn shells(file: &Path) -> Vec<i32> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

/// Two pooled repositories, `here` and `there`, each with tree 1 leased,
/// both workspaces with `here` opened last, and treetop started on `here`
/// in a terminal of its own, against stand-ins for everything it reads,
/// with `config` as its config file.
struct Workspaces {
    root: PathBuf,
    /// Where the stand-in shell writes down each one it starts.
    started: PathBuf,
    screen: Screen,
}

fn two_workspaces(name: &str, config: &str) -> Workspaces {
    two_workspaces_with(name, config, |_| {})
}

/// `two_workspaces`, once `prepare` has had its root, before treetop starts:
/// a pool changed after that races treetop's own first listing of it.
fn two_workspaces_with(name: &str, config: &str, prepare: impl FnOnce(&Path)) -> Workspaces {
    let root = std::env::temp_dir().join(format!("treetop-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let bin = root.join("bin");
    let cache = root.join("cache/treetop");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&cache).unwrap();
    fs::create_dir_all(root.join("home")).unwrap();
    let (here, here_status) = repository(&root, "here");
    let (there, there_status) = repository(&root, "there");
    // Each pool as an earlier run's listing left it, so the other
    // workspace is known before it is opened.
    for (checkout, status) in [(&here, &here_status), (&there, &there_status)] {
        fs::write(cache.join(format!("{}.json", cache_key(checkout))), status).unwrap();
    }

    write_script(
        &bin.join("treehouse"),
        &format!(
            "case \"$(git rev-parse --path-format=absolute --git-common-dir)\" in\n\
             {here}/*) echo '{here_status}' ;;\n\
             {there}/*) echo '{there_status}' ;;\n\
             *) exit 1 ;;\nesac\n",
            here = here.display(),
            there = there.display(),
        ),
    );
    // What treetop reads besides the pool finds nothing, rather than the
    // machine's own agents, PRs and runs.
    for tool in ["claude", "gh", "tether", "tmux", "no-mistakes"] {
        write_script(&bin.join(tool), "exit 1\n");
    }
    // keel has no runs, and its repo config names no team, as for a
    // repository keel has no config for; one that fails is a broken
    // config, which the Issues screen says.
    write_script(
        &bin.join("keel"),
        "[ \"$1\" = config ] && echo '{\"value\":{},\"sources\":{}}' && exit 0\nexit 1\n",
    );
    let started = root.join("shells");
    let shell = bin.join("shell");
    write_script(
        &shell,
        &format!("echo $$ >> {}\nexec sleep 600\n", started.display()),
    );
    // Both are workspaces, here opened last.
    // Opened this past minute, so each is recent enough to be read.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fs::write(
        cache.join("workspaces.json"),
        serde_json::json!([
            { "checkout": here, "opened": now },
            { "checkout": there, "opened": now - 1 },
        ])
        .to_string(),
    )
    .unwrap();

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    fs::create_dir_all(root.join("config/treetop")).unwrap();
    fs::write(root.join("config/treetop/config.toml"), config).unwrap();
    prepare(&root);
    let screen = Screen::start(
        Command::new(env!("CARGO_BIN_EXE_treetop"))
            .current_dir(root.join("here-trees/1"))
            .env_clear()
            .env("PATH", path)
            .env("HOME", root.join("home"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("TERM", "xterm-256color")
            .env("SHELL", &shell)
            // A display, so a paste reads the clipboard through `wl-paste`,
            // which a test stands in for in `bin`.
            .env("WAYLAND_DISPLAY", "wayland-test"),
    );
    Workspaces {
        root,
        started,
        screen,
    }
}

#[test]
fn a_shell_left_for_another_workspace_is_the_same_shell_on_coming_back() {
    let Workspaces {
        root,
        started,
        mut screen,
        ..
    } = two_workspaces("switch", "layout = \"table\"\n");
    screen.wait_on("here");
    screen.wait_for("tree 1's window", |text| {
        text.contains("Tree 1 · here-work")
    });

    // The window on tree 1 steps to its shell tab, which starts its shell.
    let opened = Instant::now();
    while shells(&started).is_empty() {
        assert!(
            opened.elapsed() < Duration::from_secs(20),
            "{}",
            screen.text()
        );
        screen.press("]");
        std::thread::sleep(Duration::from_millis(700));
    }
    let [first] = shells(&started)[..] else {
        panic!("one shell: {:?}", shells(&started));
    };

    // `w`, then the other workspace in the list, and back.
    screen.press("w");
    screen.press("j\r");
    screen.wait_on("there");
    screen.wait_for("there's tree 1", |text| {
        text.contains("Tree 1 · there-work")
    });
    assert!(is_running(first), "the shell ran on while away");
    screen.press("w");
    screen.press("j\r");
    screen.wait_on("here");
    screen.wait_for("tree 1's window", |text| {
        text.contains("Tree 1 · here-work")
    });

    // Round every tab once, the shell's among them, which shows the shell
    // left running or starts another in its place.
    for _ in 0..6 {
        screen.press("]");
        std::thread::sleep(Duration::from_millis(700));
    }
    assert!(is_running(first), "the shell runs on after coming back");
    assert_eq!(shells(&started), [first], "no shell started in its place");

    // Quitting treetop ends it.
    screen.press("\x03");
    let quit = Instant::now();
    while is_running(first) {
        assert!(
            quit.elapsed() < Duration::from_secs(10),
            "{first} still runs"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-102, ANB-108: with no `layout` in the config, treetop opens on its
/// numbered panels with the tree under the cursor in the window, and the
/// number keys move the keys between them, the bar saying which has them.
#[test]
fn with_no_layout_set_treetop_opens_on_numbered_panels_and_number_keys_move_the_keys() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("panels", "");
    screen.wait_for("the numbered panels and the window", |text| {
        [
            "[2] Trees",
            "[3] Issues",
            "[4] Info",
            "[1] Tree 1 · here-work",
        ]
        .iter()
        .all(|title| text.contains(title))
    });
    let bar = |text: &str| text.lines().last().unwrap_or_default().to_string();
    // Waited for too: the bar is the last row drawn.
    screen.wait_for("panel 2 with the keys", |text| {
        bar(text).starts_with(" PANEL 2 ")
    });
    screen.press("3");
    screen.wait_for("panel 3 with the keys", |text| {
        bar(text).starts_with(" PANEL 3 ")
    });
    // The window's tree has no agent, so its info tab has the keys.
    screen.press("]");
    screen.press("1");
    screen.wait_for("the window with the keys", |text| {
        bar(text).starts_with(" NORMAL ")
    });
    screen.press("2");
    screen.wait_for("panel 2 with the keys", |text| {
        bar(text).starts_with(" PANEL 2 ") && bar(text).contains("^P menu")
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-112, ANB-163, ANB-172: [3] Issues shows the issue of the tree under
/// the cursor, and the next tree's as the cursor moves, with no Enter; a
/// tree with no run and nothing recorded has none, whatever its branch
/// names, until `I` picks one; Enter reads it in the window and Esc gives
/// the keys back. Once a keel run builds the tree's issues, [3] says the
/// stage and step it is on, and Enter on the next issue reads that one.
#[test]
fn the_issues_panel_follows_the_cursor_and_its_issue_is_read_in_the_window() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("linear", "", |root| {
        add_tree(root, "here", "2", Some("me/anb-91-second"));
        add_tree(root, "here", "3", Some("me/anb-41-inbox"));
        // keel has no runs until one starts on tree 1.
        fs::write(root.join("runs.json"), "[]").unwrap();
        write_script(
            &root.join("bin/keel"),
            &format!(
                "case \"$1\" in\nconfig) echo '{{\"value\":{{}},\"sources\":{{}}}}' ;;\n\
                 status) cat {} ;;\n*) exit 1 ;;\nesac\n",
                root.join("runs.json").display()
            ),
        );
        // Linear as a ticket plugin, which can be read and not changed.
        let plugins = root.join("config/treetop/plugins");
        fs::create_dir_all(&plugins).unwrap();
        write_script(
            &plugins.join("tix"),
            r#"read -r request
case "$request" in
*'"describe"'*) echo '{"ok":true,"result":{"protocol":1,"name":"tix","kind":"tickets","ops":["list","get"]}}' ;;
*'"ANB-90"'*) echo '{"ok":true,"result":{"id":"ANB-90","title":"Show the rail","state":"In Progress","project":"Inbox","labels":["Bug"],"description":"Draw it as a rail."}}' ;;
*'"ANB-91"'*) echo '{"ok":true,"result":{"id":"ANB-91","title":"Keep the rail","state":"Todo","description":"Keep it where it was."}}' ;;
*'"ANB-41"'*) echo '{"ok":true,"result":{"id":"ANB-41","title":"Fold the inbox","state":"Todo"}}' ;;
*) echo '{"ok":true,"result":{"tickets":[{"id":"ANB-41","title":"Fold the inbox","state":"Todo"}]}}' ;;
esac
"#,
        );
        let here = root.join("here").canonicalize().unwrap();
        fs::write(
            root.join("config/treetop/config.toml"),
            format!(
                "[issues.tix]\nplugin = \"tix\"\nteam = \"ANB\"\n[repos.\"{}\"]\nissues = \"tix\"\n",
                here.display()
            ),
        )
        .unwrap();
        // Trees 1 and 2 were each picked up from an issue; tree 3 was not,
        // though its branch names ANB-41, which Linear has.
        for (tree, ticket) in [("1", "ANB-90"), ("2", "ANB-91")] {
            let git_dir = Command::new("git")
                .args(["rev-parse", "--path-format=absolute", "--git-dir"])
                .current_dir(root.join(format!("here-trees/{tree}")))
                .output()
                .unwrap();
            let git_dir = PathBuf::from(String::from_utf8(git_dir.stdout).unwrap().trim());
            fs::write(
                git_dir.join("treetop.json"),
                serde_json::json!({ "version": 1, "ticket": ticket, "source": "tix", "leased_at": 1 })
                    .to_string(),
            )
            .unwrap();
        }
    });
    let linear = |text: &str| -> String {
        let rows = text.lines().skip_while(|l| !l.contains("[3] Issues"));
        rows.take(7)
            .map(|l| l.chars().take(72).collect::<String>() + "\n")
            .collect()
    };
    let bar_is =
        |mode: &'static str| move |text: &str| text.lines().last().unwrap_or("").starts_with(mode);
    screen.wait_for("tree 1's issue", |text| {
        let rows = linear(text);
        rows.contains("○ ANB-90   Show the rail")
            && rows.contains("In Progress")
            && rows.contains("No keel run.")
    });
    // Back and forth, each at once: no key but the cursor's.
    for (tree, has) in [
        ("2", "Keep the rail"),
        ("3", "No issue on this tree. I picks one."),
    ] {
        screen.press("j");
        screen.wait_for(tree, |text| {
            text.contains(&format!("[1] Tree {tree} ·")) && linear(text).contains(has)
        });
    }
    // Tree 3's branch names ANB-41, which is not its issue.
    let shown = screen.text();
    assert!(
        linear(&shown).contains("No issue on this tree. I picks one.")
            && !linear(&shown).contains("41"),
        "{shown}"
    );
    // I picks one from the Issues list, and [3] shows it at once.
    screen.press("I");
    screen.wait_for("the Issues list to choose tree 3's issue from", |text| {
        text.contains("the issue tree 3 works on") && text.contains("Fold the inbox")
    });
    screen.press("\r");
    screen.wait_for("ANB-41 on tree 3", |text| {
        let rows = linear(text);
        text.contains("[1] Tree 3 ·") && rows.contains("○ ANB-41   Fold the inbox")
    });
    screen.press("kk");
    // 3 opens In flight; r goes on to Ranked, then the tree's issues.
    screen.press("3");
    screen.press("rr");
    screen.press("\r");
    screen.wait_for("it in the window, with the keys", |text| {
        text.contains("[1] ANB-90 Show the rail")
            && text.contains("Draw it as a rail.")
            && bar_is(" NORMAL ")(text)
    });
    screen.press("l");
    screen.wait_for("its project", |text| {
        text.contains("this source's plugin cannot read projects")
    });
    screen.press("\x1b");
    screen.wait_for("the keys back on [3]", bar_is(" PANEL 3 "));
    screen.press("s");
    screen.wait_for("why not", |text| {
        text.lines()
            .last()
            .is_some_and(|bar| bar.contains("can list and read issues, not change them"))
    });
    // A keel run starts on tree 1, building ANB-90 then ANB-91, checking at
    // step 8 of 12.
    let steps: Vec<_> = (1..=12)
        .map(|n| {
            let title = match n {
                8 => "Write its tests, then audit them".to_string(),
                n => format!("Step number {n}"),
            };
            let state = match n {
                ..8 => "done",
                8 => "doing",
                _ => "pending",
            };
            serde_json::json!({ "title": title, "state": state })
        })
        .collect();
    let runs = serde_json::json!([{ "tree": root.join("here-trees/1"), "playbook": "issue",
        "state": "active", "steps": steps, "current": 8, "stage": "checking",
        "issues": ["ANB-90", "ANB-91"] }]);
    let file = root.join("runs.json");
    fs::write(file.with_extension("new"), runs.to_string()).unwrap();
    fs::rename(file.with_extension("new"), &file).unwrap();
    screen.wait_for("the run's stage and step on ANB-90", |text| {
        let rows: Vec<String> = linear(text).lines().map(str::to_string).collect();
        rows.len() > 2
            && rows[1].starts_with("│ ● ANB-90   Check · write its tests ")
            && rows[1].ends_with(" 8/12 │")
            && rows[2].starts_with("│ ○ ANB-91   next ")
    });
    let shown = screen.text();
    println!("[3] with the run:\n{shown}");
    assert!(!linear(&shown).contains("No keel run."), "{shown}");
    // 3, then j onto ANB-91 and Enter reads it in the window.
    for key in ["3", "j", "\r"] {
        screen.press(key);
    }
    screen.wait_for("ANB-91 in the issue tab", |text| {
        text.contains("[1] ANB-91 Keep the rail")
            && text.contains("Keep it where it was.")
            && bar_is(" NORMAL ")(text)
    });
    println!("Enter on ANB-91:\n{}", screen.text());
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-111, ANB-164: the Info panel shows the run of the tree under the
/// cursor, and the next tree's as the cursor moves, with no Enter; a tree's
/// keys there act on none, and Enter shows the tree's info in the window.
#[test]
fn the_info_panel_follows_the_cursor_from_tree_to_tree() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("keel", "", |root| {
        add_tree(root, "here", "2", Some("here-second"));
        let steps: Vec<_> = (1..12)
            .map(|n| {
                let state = match n {
                    1..5 => "done",
                    5 => "doing",
                    _ => "pending",
                };
                serde_json::json!({ "title": format!("Step number {n}"), "state": state })
            })
            .collect();
        let runs = serde_json::json!([{ "version": 1, "tree": root.join("here-trees/1"),
            "playbook": "issue", "goal": "ANB-41", "state": "active", "steps": steps,
            "current": 5, "attention": 1, "stale": false }]);
        write_script(&root.join("bin/keel"), &format!("echo '{runs}'\n"));
    });
    let info = |text: &str| -> String {
        let rows = text.lines().skip_while(|l| !l.contains("[4] Info"));
        rows.map(|l| l.chars().take(72).collect::<String>() + "\n")
            .collect()
    };
    screen.wait_for("tree 1's run", |text| {
        let rows = info(text);
        text.contains("[1] Tree 1 · here-work")
            && rows.contains("tree     1 · ")
            && rows.contains("run      issue playbook · 1 flagged")
    });
    screen.press("j");
    screen.wait_for("tree 2, with none", |text| {
        let rows = info(text);
        rows.contains("tree     2 · ") && rows.contains("run      none")
    });
    screen.press("k");
    screen.press("4");
    // Enter is taken after the rest, so what they did shows by then.
    for key in ["r", "F", "x", "\r"] {
        screen.press(key);
    }
    screen.wait_for("the info in the window", |text| {
        text.contains("processes ") && text.lines().last().unwrap_or("").starts_with(" NORMAL ")
    });
    let shown = screen.text();
    assert!(!shown.contains("Parked"), "x put it there:\n{shown}");
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-171: a tree shows under the stage its run is at, and when the run
/// moves on, the tree moves group on the next read with the cursor still on
/// it, though the row it moves to was another tree's.
#[test]
fn a_tree_moves_from_check_to_ship_as_its_run_does_with_the_cursor_on_it() {
    let runs = |root: &Path, stage: &str| {
        let run = |tree: &str, stage: &str| {
            serde_json::json!({ "tree": root.join(tree), "playbook": "issue",
                "state": "active", "steps": [{ "title": "Step", "state": "doing" }],
                "current": 1, "stage": stage })
        };
        let runs = serde_json::json!([run("here-trees/1", stage), run("here-trees/0", "shipping")]);
        let file = root.join("runs.json");
        let new = file.with_extension("new");
        fs::write(&new, runs.to_string()).unwrap();
        fs::rename(&new, &file).unwrap();
    };
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("stages", "", |root| {
        // Tree 0 goes before tree 1 in the pool, so it leads Ship once tree
        // 1 joins it, on the row the cursor was on.
        add_tree(root, "here", "0", Some("here-zero"));
        runs(root, "checking");
        write_script(
            &root.join("bin/keel"),
            &format!(
                "case \"$1\" in\nconfig) echo '{{\"value\":{{}},\"sources\":{{}}}}' ;;\n\
                 status) cat {} ;;\n*) exit 1 ;;\nesac\n",
                root.join("runs.json").display()
            ),
        );
    });
    // The board's rows, heading or tree, from the top of [2] down.
    let board = |text: &str| -> Vec<String> {
        text.lines()
            .skip_while(|l| !l.contains("[2] Trees"))
            .skip(2)
            .take_while(|l| !l.contains("──"))
            .map(|l| l.split('│').nth(1).unwrap_or("").trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    };
    // Each group's heading and the branches under it, top to bottom.
    let groups = |text: &str| -> Vec<String> {
        board(text)
            .iter()
            .map(|row| match row.strip_prefix('▾') {
                Some(heading) => heading.trim().to_string(),
                None if row.starts_with("Free · ") => row.clone(),
                None => row.rsplit(' ').next().unwrap_or("").to_string(),
            })
            .collect()
    };
    screen.wait_for("tree 1 under Check, tree 0 under Ship", |text| {
        groups(text)
            == [
                "Check · 1",
                "here-work",
                "Ship · 1",
                "here-zero",
                "Free · 0",
            ]
    });
    // The last tree, above the free trees' line.
    screen.press("Gk");
    screen.wait_for("the cursor on tree 0", |text| {
        text.contains("[1] Tree 0 · here-zero")
    });
    screen.press("gj");
    screen.wait_for("the cursor on tree 1", |text| {
        text.contains("[1] Tree 1 · here-work")
    });
    runs(&root, "shipping");
    screen.wait_for("tree 1 under Ship, below tree 0", |text| {
        groups(text) == ["Ship · 2", "here-zero", "here-work", "Free · 0"]
    });
    let shown = screen.text();
    assert!(
        shown.contains("[1] Tree 1 · here-work"),
        "the cursor left it:\n{shown}"
    );
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-110: `w` lists the workspaces from the panels and from a window in
/// Normal, `/` narrows them, Enter switches, and the next key acts on the tree
/// under the cursor there.
#[test]
fn w_lists_the_workspaces_and_enter_switches_to_the_one_picked() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("list", "", |root| {
        add_tree(root, "there", "2", None);
    });
    screen.wait_for("here's project in the title", |text| {
        text.contains("[2] Trees · here ─") && text.contains("[1] Tree 1 · here-work")
    });
    // From a window in Normal, and Esc closes it.
    screen.press("]");
    screen.press("1");
    screen.wait_for("the window with the keys", |text| {
        text.lines().last().unwrap_or("").starts_with(" NORMAL ")
    });
    screen.press("w");
    screen.wait_for("both workspaces", |text| {
        text.contains(" Workspaces ") && text.contains("1 held · 1 free")
    });
    screen.press("\x1b");
    screen.wait_for("it closed", |text| !text.contains(" Workspaces "));
    // From another panel, whose keys are not what the next workspace opens on.
    screen.press("4");
    screen.wait_for("Info with the keys", |text| text.contains("PANEL 4"));
    screen.press("w");
    screen.wait_for("both again", |text| text.contains(" Workspaces "));
    screen.press("/the");
    screen.wait_for("there alone", |text| text.contains(" Workspaces /the "));
    screen.press("\r");
    screen.wait_on("there");
    screen.wait_for("there's tree in the window", |text| {
        text.contains("[2] Trees · there ─") && text.contains("[1] Tree 1 · there-work")
    });
    screen.press("r");
    screen.wait_for("the box to return there's tree", |text| {
        text.contains("there-work") && text.contains("Return")
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-106, ANB-166: the palette's "New planning chat" starts a planning chat
/// for this workspace in no tree, able to read the repository; one Claude
/// Code will not start says so on the bar.
#[test]
fn the_palette_starts_a_planning_chat_that_can_read_the_repository() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("plan", "layout = \"panels\"\n");
    screen.wait_on("here");
    // Claude Code as a stand-in that writes down what it was asked, then
    // will not start.
    let asked = root.join("claude-asked");
    write_script(
        &root.join("bin/claude"),
        &format!(
            "echo \"$@\" >> {}\necho 'no session' >&2\nexit 1\n",
            asked.display()
        ),
    );
    screen.press("\x10");
    screen.wait_for("the menu", |text| text.contains("┌ Menu"));
    screen.press("new planning\r");
    screen.wait_for("the start's failure in its popup", |text| {
        text.contains("could not start a planning chat: claude: no session")
    });
    let said = fs::read_to_string(&asked).unwrap();
    let here = root.join("here").canonicalize().unwrap();
    assert!(
        said.contains("--bg --name plan ")
            && said.contains(&format!("--add-dir {}", here.display())),
        "{said}"
    );
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_dialog_open_over_the_panels_has_a_bar_of_its_mode_alone() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("dialog", "");
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    // The last tree, above the free trees' line.
    screen.press("Gk");
    screen.press("n");
    screen.wait_for("the new agent dialog", |text| {
        text.lines()
            .last()
            .is_some_and(|bar| bar.starts_with(" INSERT "))
    });
    // What the bar would offer, [2] Trees' keys, would only type into it.
    let bar = screen.text().lines().last().unwrap_or("").to_string();
    assert!(!bar.contains("^P menu") && !bar.contains("? keys"), "{bar}");
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-122: on the panels Issues is drawn as Trees is, the list in
/// [2] and the issue under the cursor whole in [1]; `1` gives [1] the keys
/// and `2` gives them back, the other digits pick no view,
/// and p still picks the issue up. ANB-123: [3] under [2] names the project
/// of the issue in [1], and `3` gives it the keys. ANB-125: `?` shows
/// treetop's help with an Issues group, and the key that closes it does
/// nothing else. On a terminal too small
/// for the panels it is the screen it was, its digits picking views.
#[test]
fn issues_on_the_panels_read_the_issue_beside_the_list_and_digits_move_the_keys() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("issues-panels", "", |root| {
        let plugins = root.join("config/treetop/plugins");
        fs::create_dir_all(&plugins).unwrap();
        write_script(
            &plugins.join("tix"),
            r#"read -r request
case "$request" in
*'"describe"'*) echo '{"ok":true,"result":{"protocol":1,"name":"tix","kind":"tickets","ops":["list","get"]}}' ;;
*'"ANB-90"'*) echo '{"ok":true,"result":{"id":"ANB-90","title":"Show the rail","state":"Todo","project":"Inbox","labels":["Bug"],"description":"Draw it as a rail."}}' ;;
*'"ANB-91"'*) echo '{"ok":true,"result":{"id":"ANB-91","title":"Keep the rail","state":"Todo","description":"Keep it drawn."}}' ;;
*) echo '{"ok":true,"result":{"tickets":[{"id":"ANB-90","title":"Show the rail","state":"Todo","project":"Inbox","labels":["Bug"]},{"id":"ANB-91","title":"Keep the rail","state":"Todo"}]}}' ;;
esac
"#,
        );
        let here = root.join("here").canonicalize().unwrap();
        fs::write(
            root.join("config/treetop/config.toml"),
            format!(
                "[issues.tix]\nplugin = \"tix\"\nteam = \"ANB\"\n[repos.\"{}\"]\nissues = \"tix\"\n",
                here.display()
            ),
        )
        .unwrap();
    });
    let bar_is =
        |mode: &'static str| move |text: &str| text.lines().last().unwrap_or("").starts_with(mode);
    // The row [2]'s and [1]'s titles share.
    let titles = |text: &str| -> String {
        text.lines()
            .find(|l| l.contains("[2] Issues"))
            .unwrap_or("")
            .to_string()
    };
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.press("\t");
    screen.wait_for("Issues on the panels, the first issue in [1]", |text| {
        let row = titles(text);
        text.starts_with("  Trees   Issues ")
            && row.contains("┌ [2] Issues  tix  · 2 issues ")
            && row.find("[1] ANB-90 Show the rail") > row.find("[2] Issues")
            && text.contains("Draw it as a rail.")
            && text.contains("labels    Bug")
            && text.contains("project   Inbox")
            && bar_is(" PANEL 2 ")(text)
    });
    let list = screen.text();
    assert!(
        list.lines().any(|l| l.contains("ID")
            && l.contains("PRI")
            && l.contains("TITLE")
            && l.contains("WORK")),
        "{list}"
    );
    // [3] under [2] names the issue's project; a plugin has no project ids,
    // so it says it cannot read the project rather than reading forever.
    let project = |text: &str| -> String {
        text.lines()
            .skip_while(|l| !l.contains("[3] Project"))
            .take(2)
            .collect::<Vec<_>>()
            .join("\n")
    };
    screen.wait_for("[3] on ANB-90's project", |text| {
        project(text).contains("┌ [3] Project · Inbox ")
            && project(text).contains("this source's plugin cannot read projects")
    });
    // ANB-125: `?` lists treetop's keys with an Issues group, and the key
    // that closes it does only that: j leaves the cursor where it was.
    screen.press("?");
    screen.wait_for("treetop's help with the Issues keys", |text| {
        text.contains(" n e c   new, edit, comment")
            && text.contains(" s l a P status, labels, who, project")
            && text.contains(" f       filters, in place of views")
    });
    screen.press("j");
    screen.wait_for("the help closed", |text| {
        !text.contains("new, edit, comment")
    });
    let shown = screen.text();
    assert!(
        titles(&shown).contains("[1] ANB-90 Show the rail") && bar_is(" PANEL 2 ")(&shown),
        "{shown}"
    );
    // A search that keeps nothing leaves no issue under the cursor, and [3]
    // goes with it rather than keep the last project for `p` to act on.
    screen.press("/");
    screen.press("qqzzxx\r");
    screen.wait_for("no issue under the cursor and no project", |text| {
        titles(text).contains("· 0 issues")
            && text.contains("no issue under the cursor")
            && text.contains("[3] Project")
            && !project(text).contains("Inbox")
    });
    screen.press("/");
    screen.press("\x1b");
    screen.wait_for(
        "the search cleared, [3] on ANB-90's project again",
        |text| {
            titles(text).contains("· 2 issues") && project(text).contains("┌ [3] Project · Inbox ")
        },
    );
    screen.press("j");
    screen.wait_for("[1] on the next issue, in no project", |text| {
        titles(text).contains("[1] ANB-91 Keep the rail")
            && text.contains("Keep it drawn.")
            && project(text).contains("┌ [3] Project · none ")
            && project(text).contains("not in a project")
    });
    // `3` gives [3] the keys and its own on the bar; Esc gives them back.
    screen.press("3");
    screen.wait_for("[3] with the keys", |text| {
        bar_is(" PANEL 3 ")(text) && text.lines().last().unwrap_or("").contains("show it")
    });
    screen.press("\x1b");
    screen.wait_for("[2] with the keys from [3]", bar_is(" PANEL 2 "));
    // The digits past 3 pick no view on the panels.
    screen.press("4");
    let shown = screen.text();
    assert!(
        titles(&shown).contains("[1] ANB-91 Keep the rail")
            && bar_is(" PANEL 2 ")(&shown)
            && !shown.contains("by project"),
        "{shown}"
    );
    // Enter and Esc doing the same are the crate's own tests'.
    screen.press("1");
    screen.wait_for("[1] with the keys", |text| {
        bar_is(" PANEL 1 ")(text) && text.lines().last().unwrap_or("").contains("2 list")
    });
    screen.press("2");
    screen.wait_for("[2] with the keys again", bar_is(" PANEL 2 "));
    // Too small for the panels it is the screen of its own, and its digits
    // pick views again.
    screen.resize(100, 30);
    screen.wait_for("Issues on its own", |text| {
        !text.contains("[2] Issues") && text.lines().last().unwrap_or("").contains("mine")
    });
    screen.press("3");
    screen.wait_for("the view by project", |text| {
        text.lines().last().unwrap_or("").contains("by project")
    });
    screen.resize(200, 50);
    screen.wait_for("the panels again", |text| {
        titles(text).contains("[2] Issues")
    });
    // p still picks the issue under the cursor up, on Trees: the stand-in
    // treehouse leases no tree, so the bar says so once it has tried.
    screen.press("p");
    screen.wait_for("ANB-90 being picked up on Trees", |text| {
        let bar = text.lines().last().unwrap_or("");
        text.contains("[2] Trees")
            && (bar.contains("picking up ANB-90 in a new tree")
                || bar.contains("start of tree new failed: lease"))
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-106, ANB-166: the chat the palette starts is the one that opens,
/// whichever planning chat the cursor is on, and what is typed next goes to
/// it.
#[test]
fn the_palette_opens_the_planning_chat_it_started_not_the_one_under_the_cursor() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("plan-new", "");
    let here = root.join("here").canonicalize().unwrap();
    let records = root.join("state/treetop/scratch");
    fs::create_dir_all(&records).unwrap();
    for n in [1, 2, 3] {
        fs::write(
            records.join(format!("{n}.json")),
            serde_json::json!({"job": format!("j{n}"), "name": format!("plan {n}"),
                "created": n, "checkout": here})
            .to_string(),
        )
        .unwrap();
    }
    write_script(
        &root.join("bin/claude"),
        "case \"$1\" in\n--bg) echo 'claude attach new4' ;;\n\
         agents) echo '[{\"id\":\"new4\"}]' ;;\n\
         attach) echo \"chat $2 is open\"; while read -r l; do echo \"$2 heard $l\"; done ;;\n\
         *) exit 1 ;;\nesac\n",
    );
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.wait_for("the planning chats", |text| {
        text.contains("plan 1") && text.contains("Understand · 3")
    });
    // Down to the last of them, the oldest, under Understand's heading at
    // the top.
    screen.press("gjjj");
    screen.press("\x10");
    screen.wait_for("the menu", |text| text.contains("┌ Menu"));
    screen.press("new planning\r");
    screen.wait_for("the new chat", |text| text.contains("chat new4 is open"));
    screen.press("hello\r");
    screen.wait_for("the new chat hearing it", |text| {
        text.contains("new4 heard hello")
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// Another tree, `number`, in the pool of the workspace `name`, in its cached
/// listing and what the stand-in treehouse says: held on `branch`, or free.
fn add_tree(root: &Path, name: &str, number: &str, branch: Option<&str>) {
    let checkout = root.join(name);
    let tree = root.join(format!("{name}-trees/{number}"));
    let path = tree.to_str().unwrap();
    match branch {
        Some(branch) => git(&checkout, &["worktree", "add", "-q", "-b", branch, path]),
        None => git(&checkout, &["worktree", "add", "-q", "--detach", path]),
    }
    relist(root, name, |trees| {
        let mut added = trees[0].clone();
        added["name"] = number.into();
        added["branch"] = branch.into();
        added["path"] = path.into();
        if branch.is_none() {
            added["status"] = "available".into();
            added["lease_holder"] = serde_json::Value::Null;
        }
        trees.as_array_mut().unwrap().push(added);
    });
}

/// The pool of the workspace `name` as `edit` changes it, in its cached
/// listing and what the stand-in treehouse says.
fn relist(root: &Path, name: &str, edit: impl FnOnce(&mut serde_json::Value)) {
    let checkout = root.join(name);
    let cache = root.join(format!("cache/treetop/{}.json", cache_key(&checkout)));
    let before = fs::read_to_string(&cache).unwrap();
    let mut trees: serde_json::Value = serde_json::from_str(&before).unwrap();
    edit(&mut trees);
    fs::write(&cache, trees.to_string()).unwrap();
    let stub = root.join("bin/treehouse");
    let said = fs::read_to_string(&stub).unwrap();
    assert!(said.contains(&before), "{said}\n{before}");
    write_script(
        &stub,
        &said
            .replace("#!/bin/sh\n", "")
            .replace(&before, &trees.to_string()),
    );
}

/// ANB-102: the next key clears what the bar says, so it shows the keys of
/// what has them again.
#[test]
fn a_message_on_the_bar_gives_way_to_the_keys_at_the_next_one() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("message", "");
    let bar_has =
        |what: &'static str| move |text: &str| text.lines().last().unwrap_or("").contains(what);
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    // Tree 1 has no PR whose failure F could send.
    screen.press("F");
    screen.wait_for("why not", bar_has("nothing has failed on tree 1's PR"));
    screen.press("4");
    screen.wait_for("[4]'s keys", |text| {
        let bar = text.lines().last().unwrap_or("");
        bar.starts_with(" PANEL 4 ") && bar.contains("^P menu") && !bar.contains("failed")
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-200: N on [3] opens the issue box; a screenshot copied to the
/// clipboard pastes into it with Ctrl+V, and Enter starts an issue chat,
/// "issue 1" among the planning chats, on a brief that carries the line and
/// the image and reaches the tickets through `treetop -C`.
#[test]
fn n_on_3_starts_an_issue_chat_on_the_line_and_the_pasted_image() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("issue-chat", "");
    // A 64 by 32 PNG on the clipboard, as `wl-paste` gives it.
    let png = root.join("shot.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend(64u32.to_be_bytes());
    bytes.extend(32u32.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0]);
    fs::write(&png, bytes).unwrap();
    write_script(
        &root.join("bin/wl-paste"),
        &format!("cat {}\n", png.display()),
    );
    let asked = root.join("claude-asked");
    write_script(
        &root.join("bin/claude"),
        &format!(
            "case \"$1\" in\n--bg) echo \"$@\" >> {}; echo 'claude attach new1' ;;\n\
             agents) echo '[{{\"id\":\"new1\"}}]' ;;\n\
             attach) echo \"chat $2 is open\"; exec sleep 600 ;;\n*) exit 1 ;;\nesac\n",
            asked.display()
        ),
    );
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.press("3");
    screen.press("N");
    screen.wait_for("the issue box", |text| {
        text.contains("New issue from what you found") && text.contains("Ctrl+V  paste image")
    });
    screen.press("blank after a switch");
    screen.press("\x16");
    screen.wait_for("the image in the box", |text| {
        text.contains("blank after a switch [image 1]")
            && text.contains("▣ image 1 · 64×32 png, from the clipboard")
    });
    screen.press("\r");
    screen.wait_for("its chat, listed as issue 1", |text| {
        text.contains("chat new1 is open") && text.contains("issue 1")
    });
    let said = fs::read_to_string(&asked).unwrap();
    let here = root.join("here").canonicalize().unwrap();
    for part in [
        "--bg --name issue 1".to_string(),
        format!("--add-dir {}", here.display()),
        "blank after a switch [image 1]".to_string(),
        "- [image 1] -> ".to_string(),
        format!("-C {} tickets", here.display()),
        "Only after I reply yes".to_string(),
    ] {
        assert!(said.contains(&part), "{part}:\n{said}");
    }
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// An issue chat whose folder Claude Code does not trust yet asks right
/// there, in Claude Code's own prompt, and starts once you say yes.
#[test]
fn n_on_3_in_an_untrusted_folder_asks_to_trust_it_then_starts_the_chat() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("issue-trust", "");
    let trusted = root.join("trusted");
    write_script(
        &root.join("bin/claude"),
        &format!(
            "case \"$1\" in\n\
             --bg) [ -e {trusted} ] || {{ echo 'Workspace not trusted. Run `claude` in '\"$PWD\"' once' >&2; exit 1; }}\n\
             echo 'claude attach new1' ;;\n\
             /exit) echo 'Trust this folder?'; read answer; [ \"$answer\" = y ] || exit 1; pwd > {trusted} ;;\n\
             agents) echo '[{{\"id\":\"new1\"}}]' ;;\n\
             attach) echo \"chat $2 is open\"; exec sleep 600 ;;\n*) exit 1 ;;\nesac\n",
            trusted = trusted.display()
        ),
    );
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.press("3");
    screen.press("N");
    screen.wait_for("the issue box", |text| {
        text.contains("New issue from what you found")
    });
    screen.press("blank after a switch\r");
    screen.wait_for("Claude Code's trust prompt", |text| {
        text.contains("Trust this folder?")
    });
    screen.press("y\r");
    screen.wait_for("its chat, listed as issue 1", |text| {
        text.contains("chat new1 is open") && text.contains("issue 1")
    });
    assert_eq!(
        fs::read_to_string(&trusted).unwrap().trim(),
        root.join("state/treetop/scratch").display().to_string(),
        "trusted where the chats run"
    );
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// A chat that cannot start says why in its popup, whole, until Esc,
/// rather than on the bar where the next key clears it.
#[test]
fn an_issue_chat_that_cannot_start_says_why_until_esc() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("issue-refused", "");
    write_script(
        &root.join("bin/claude"),
        "case \"$1\" in\n\
         --bg) echo 'Workspace not trusted.' >&2; exit 1 ;;\n\
         /exit) echo 'Trust this folder?'; read answer; exit 1 ;;\n*) exit 1 ;;\nesac\n",
    );
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.press("3");
    screen.press("N");
    screen.wait_for("the issue box", |text| {
        text.contains("New issue from what you found")
    });
    screen.press("blank after a switch\r");
    screen.wait_for("Claude Code's trust prompt", |text| {
        text.contains("Trust this folder?")
    });
    screen.press("n\r");
    let why = "could not start an issue chat: Claude Code does not trust";
    screen.wait_for("why, in the popup", |text| text.contains(why));
    // A key that is not Esc leaves it up.
    screen.press("j");
    std::thread::sleep(Duration::from_millis(300));
    assert!(screen.text().contains(why), "{}", screen.text());
    screen.press("\x1b");
    screen.wait_for("it gone", |text| !text.contains(why));
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-106, ANB-166: a planning chat left starting with Esc is on the board
/// under Understand once it is up, to open from there.
#[test]
fn a_planning_chat_left_starting_joins_the_board() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("plan-esc", "");
    write_script(
        &root.join("bin/claude"),
        "case \"$1\" in\n--bg) sleep 2; echo 'claude attach new1' ;;\n\
         agents) echo '[{\"id\":\"new1\"}]' ;;\n\
         attach) echo \"chat $2 is open\"; exec sleep 600 ;;\n*) exit 1 ;;\nesac\n",
    );
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.press("\x10");
    screen.wait_for("the menu", |text| text.contains("┌ Menu"));
    screen.press("new planning\r");
    screen.wait_for("it starting", |text| {
        text.contains("starting") || text.contains("opening")
    });
    screen.press("\x1b");
    screen.wait_for("it on the board, said so", |text| {
        text.contains("Understand · 1")
            && text.contains("plan 1")
            && text
                .lines()
                .last()
                .is_some_and(|bar| bar.contains("plan 1 is ready; it is on the board"))
    });
    // Under Understand's heading at the top.
    screen.press("gj");
    screen.press("\r");
    screen.wait_for("its chat", |text| text.contains("chat new1 is open"));
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-108: a palette command is on the tree it names, whichever panel has
/// the keys. A rename, since treetop returns no tree it was started in.
#[test]
fn the_palettes_rename_is_of_the_tree_it_names_from_any_panel() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("palette", "");
    screen.wait_for("tree 1 in the window", |text| {
        text.contains("[1] Tree 1 · here-work")
    });
    let bar_is =
        |mode: String| move |text: &str| text.lines().last().unwrap_or("").starts_with(&mode);
    for panel in ["4", "3", "2"] {
        screen.press(panel);
        screen.press("\x10");
        screen.wait_for("the menu", |text| {
            text.contains("│ Tree 1 · ") && text.contains("Rename the branch")
        });
        screen.press("rename");
        screen.press("\r");
        screen.wait_for("the box to rename it", bar_is(" INSERT ".into()));
        screen.press("\x1b");
        screen.wait_for("the panel's keys again", bar_is(format!(" PANEL {panel} ")));
    }
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-133: `to_window` rebound in `[keys]` is the key that leaves Insert,
/// the bar says so, and the Ctrl+Q it took from treetop stays in the
/// terminal as any other key does, as does a window key such as a rebound
/// `next_tab`. On tree 1's shell, a terminal in the window as a chat is.
#[test]
fn a_rebound_to_window_leaves_insert_and_ctrl_q_stays_in_the_chat() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces(
        "rebound-insert",
        "[keys]\nto_window = \"f18\"\nnext_tab = \"L\"\n",
    );
    write_script(
        &root.join("bin/shell"),
        "echo \"shell is open\"\nwhile read -r line; do echo \"shell heard $line\"; done\n",
    );
    let bar_is =
        |mode: &'static str| move |text: &str| text.lines().last().unwrap_or("").starts_with(mode);
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    // The window on tree 1 steps to its shell tab, which starts its shell.
    let opened = Instant::now();
    while !screen.text().contains("shell is open") {
        assert!(
            opened.elapsed() < Duration::from_secs(20),
            "{}",
            screen.text()
        );
        screen.press("L");
        std::thread::sleep(Duration::from_millis(700));
    }
    screen.press("1");
    screen.press("i");
    screen.wait_for("Insert, naming F18", bar_is(" INSERT   F18 normal"));
    // Ctrl+Q is the chat's now, as a key treetop does not take: it leaves
    // the chat in Insert, and goes on to its terminal, which takes it as
    // flow control rather than a character.
    screen.press("aL\x11b\r");
    screen.wait_for("still Insert, the line heard", |text| {
        text.contains("shell heard aLb") && bar_is(" INSERT ")(text)
    });
    // F18, as xterm sends it, Shift+F6, drops to Normal.
    screen.press("\x1b[17;2~");
    screen.wait_for("Normal", bar_is(" NORMAL "));
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-166: a `[keys]` naming an action the Plan screen had, which stopped
/// treetop before, opens it, the bar saying what it ignores.
#[test]
fn a_retired_action_in_keys_opens_treetop_saying_so_on_the_bar() {
    let Workspaces { root, screen, .. } =
        two_workspaces("retired-keys", "[keys]\nplan_new = \"n\"\n");
    screen.wait_for("the warning on the bar", |text| {
        text.lines()
            .last()
            .is_some_and(|bar| bar.contains("keys.plan_new: treetop no longer has this action"))
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-169: `layout` is retired; one left in the config opens treetop on
/// the panels, the bar saying to delete it.
#[test]
fn a_retired_layout_opens_treetop_on_the_panels_saying_so_on_the_bar() {
    let Workspaces { root, screen, .. } = two_workspaces("retired-layout", "layout = \"table\"\n");
    screen.wait_for("the panels and the warning on the bar", |text| {
        text.contains("[2] Trees")
            && text
                .lines()
                .last()
                .is_some_and(|bar| bar.contains("layout: treetop has only the panels now"))
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-169: on a terminal under 120 columns and 31 rows the panels stack,
/// [2] the whole width on top, [3] and [4] folded to their titles, then the
/// window; `a`, `s`, `d` and `f` no longer move the keys, and `3` opens [3]
/// where it is, the window keeping its rows.
#[test]
fn a_small_terminal_stacks_the_panels_and_only_the_numbers_move_the_keys() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("small", "");
    let bar = |text: &str| text.lines().last().unwrap_or_default().to_string();
    let row = |text: &str, start: &str| text.lines().position(|l| l.starts_with(start));
    screen.wait_for("the panels side by side", |text| {
        text.contains("[1] Tree 1 · here-work") && bar(text).starts_with(" PANEL 2 ")
    });
    screen.resize(100, 30);
    screen.wait_for("the panels stacked", |text| {
        let at = |start| row(text, start).unwrap_or(usize::MAX);
        let trees = at("┌ [2] Trees");
        text.lines().nth(trees).is_some_and(|l| l.ends_with('┐'))
            && trees < at("▸ [3] Issues")
            && at("▸ [3] Issues") < at("▸ [4] Info")
            && at("▸ [4] Info") < at("┌ [1] Tree 1 · here-work")
            && at("┌ [1] Tree 1 · here-work") < usize::MAX
    });
    let stacked = screen.text();
    println!("100x30, stacked:\n{stacked}");
    for key in ["a", "s", "d", "f"] {
        screen.press(key);
        let shown = screen.text();
        assert_eq!(shown, stacked, "{key} moved nothing");
    }
    println!("after a s d f:\n{}", screen.text());
    let window = row(&stacked, "┌ [1] Tree 1").unwrap();
    screen.press("3");
    screen.wait_for("[3] open in place", |text| {
        bar(text).starts_with(" PANEL 3 ")
            && row(text, "┌ [3] In flight").is_some()
            && row(text, "▸ [4] Info").is_some()
            && row(text, "┌ [1] Tree 1") == Some(window)
    });
    println!("after 3:\n{}", screen.text());
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-134: the Issues screen follows `[keys]` as the rest of treetop does,
/// so its bar names a rebound `pick_up`.
#[test]
fn the_issues_screen_follows_a_rebound_key() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces("rebound-issues", "[keys]\npick_up = \"P\"\n");
    let bar_has =
        |what: &'static str| move |text: &str| text.lines().last().unwrap_or("").contains(what);
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.press("\t");
    screen.wait_for("Issues, naming P", bar_has("P pick up"));
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-165: each base branch is a board of its own. A workspace whose pool
/// is cut from `development` opens on that board, named in [2]'s title, and
/// `b` shows the board of a tree cut from `staging` in its place.
#[test]
fn b_switches_trees_to_the_board_of_another_base() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("boards", "", |root| {
        fs::write(
            root.join("here/treehouse.toml"),
            "base_branch = \"development\"\n",
        )
        .unwrap();
        add_tree(root, "here", "2", Some("here-hotfix"));
        let git_dir = Command::new("git")
            .args(["rev-parse", "--path-format=absolute", "--git-dir"])
            .current_dir(root.join("here-trees/2"))
            .output()
            .unwrap();
        let git_dir = PathBuf::from(String::from_utf8(git_dir.stdout).unwrap().trim());
        fs::write(
            git_dir.join("treetop.json"),
            serde_json::json!({ "version": 1, "base": "staging", "leased_at": 1 }).to_string(),
        )
        .unwrap();
    });
    // [2] alone, its title and rows, as the left column draws it.
    let trees = |text: &str| -> String {
        let rows = text.lines().skip_while(|l| !l.contains("[2] Trees"));
        rows.take_while(|l| !l.contains("[3] Issues"))
            .map(|l| l.chars().take(72).collect::<String>() + "\n")
            .collect()
    };
    screen.wait_for("development's board, its tree alone", |text| {
        let shown = trees(text);
        shown.contains("[2] Trees · here · development ─")
            && shown.contains("here-work")
            && !shown.contains("here-hotfix")
    });
    screen.press("b");
    screen.wait_for("staging's board, its tree alone", |text| {
        let shown = trees(text);
        shown.contains("[2] Trees · here · staging ─")
            && shown.contains("here-hotfix")
            && !shown.contains("here-work")
            && text.contains("[1] Tree 2 · here-hotfix")
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-168: a tree a treetop with a Backburner put there shows under Parked
/// at the bottom of its board after the upgrade, and `x` brings it back,
/// its record written as parked alone.
#[test]
fn a_tree_on_the_backburner_before_the_upgrade_is_parked_and_x_brings_it_back() {
    let mut record = PathBuf::new();
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("backburner", "", |root| {
        add_tree(root, "here", "2", Some("here-later"));
        let git_dir = Command::new("git")
            .args(["rev-parse", "--path-format=absolute", "--git-dir"])
            .current_dir(root.join("here-trees/2"))
            .output()
            .unwrap();
        record =
            PathBuf::from(String::from_utf8(git_dir.stdout).unwrap().trim()).join("treetop.json");
        fs::write(
            &record,
            serde_json::json!({ "version": 1, "backburner": true, "leased_at": 1 }).to_string(),
        )
        .unwrap();
    });
    // [2]'s rows, as the left column draws them.
    let trees = |text: &str| -> Vec<String> {
        text.lines()
            .skip_while(|l| !l.contains("[2] Trees"))
            .skip(1)
            .take_while(|l| !l.contains("[3] Issues"))
            .map(|l| l.chars().take(72).collect::<String>())
            .filter(|l| l.chars().any(|c| c.is_alphanumeric()))
            .collect()
    };
    let at = |rows: &[String], what: &str| rows.iter().position(|r| r.contains(what));
    screen.wait_for("tree 2 under Parked, below tree 1", |text| {
        let rows = trees(text);
        let (Some(work), Some(parked), Some(later)) = (
            at(&rows, "here-work"),
            at(&rows, "Parked"),
            at(&rows, "here-later"),
        ) else {
            return false;
        };
        work < parked
            && parked < later
            && later == rows.len() - 2
            && rows[rows.len() - 1].contains("Free · 0")
    });
    // The last tree, above the free trees' line.
    screen.press("Gk");
    screen.wait_for("the cursor on tree 2", |text| {
        text.contains("[1] Tree 2 · here-later")
    });
    screen.press("x");
    screen.wait_for("tree 2 back on the board", |text| {
        let rows = trees(text);
        at(&rows, "Parked").is_none() && at(&rows, "here-later").is_some()
    });
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(written["parked"], false, "{written}");
    assert!(written.get("backburner").is_none(), "{written}");
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// A running background session of Claude Code's, as it leaves files under
/// `~/.claude`: its session file naming a live process (a `sleep` standing in
/// for `claude`), its job's `state.json` and timeline, and its transcript.
struct Job {
    claude: PathBuf,
    process: Child,
    session: serde_json::Value,
    transcript: PathBuf,
}

/// `at` seconds since the epoch as a transcript writes it.
fn timestamp(at: u64) -> String {
    let out = Command::new("date")
        .args(["-u", "-d", &format!("@{at}"), "+%Y-%m-%dT%H:%M:%S.000Z"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A file written with its modification time set to `at`.
fn write_at(path: &Path, text: &str, at: u64) {
    fs::write(path, text).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(at))
        .unwrap();
}

/// Records `job` as the job treetop started in `tree`, as dispatching it does.
fn dispatched(tree: &Path, job: &str) {
    let git_dir = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-dir"])
        .current_dir(tree)
        .output()
        .unwrap();
    let record =
        PathBuf::from(String::from_utf8(git_dir.stdout).unwrap().trim()).join("treetop.json");
    fs::write(
        &record,
        serde_json::json!({ "version": 1, "job": job, "leased_at": 1 }).to_string(),
    )
    .unwrap();
}

impl Job {
    /// Job `id` working in `tree` under `claude`, its session at `status`,
    /// its report `state` written at `wrote` with its timeline, and its
    /// transcript so far.
    fn start(
        claude: &Path,
        id: &str,
        tree: &Path,
        status: &str,
        (state, wrote, timeline): (serde_json::Value, u64, &str),
        transcript: &[serde_json::Value],
    ) -> Job {
        dispatched(tree, id);
        let process = Command::new("sleep").arg("600").spawn().unwrap();
        let pid = process.id();
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        // The process's start time, field 22, the 20th after its name.
        let start = stat
            .rsplit_once(')')
            .unwrap()
            .1
            .split_whitespace()
            .nth(19)
            .unwrap();
        let session_id = format!("{id}0000-0000-0000-0000-000000000000");
        let session = serde_json::json!({"pid": pid, "sessionId": session_id,
            "cwd": tree, "procStart": start, "kind": "bg", "jobId": id,
            "name": id, "status": status});
        let jobs = claude.join("jobs").join(id);
        fs::create_dir_all(&jobs).unwrap();
        fs::create_dir_all(claude.join("sessions")).unwrap();
        fs::create_dir_all(claude.join("projects/p")).unwrap();
        write_at(&jobs.join("state.json"), &state.to_string(), wrote);
        write_at(&jobs.join("timeline.jsonl"), timeline, wrote);
        let job = Job {
            claude: claude.to_path_buf(),
            process,
            session,
            transcript: claude.join(format!("projects/p/{session_id}.jsonl")),
        };
        fs::write(&job.transcript, "").unwrap();
        for entry in transcript {
            job.say(entry);
        }
        job.set_status(status);
        job
    }

    /// Its session's status as Claude Code sets it, the file put in place
    /// whole.
    fn set_status(&self, status: &str) {
        let mut session = self.session.clone();
        session["status"] = status.into();
        let path = self
            .claude
            .join(format!("sessions/{}.json", self.process.id()));
        let new = path.with_extension("new");
        fs::write(&new, session.to_string()).unwrap();
        fs::rename(&new, &path).unwrap();
    }

    /// An entry landing in its transcript.
    fn say(&self, entry: &serde_json::Value) {
        let mut file = File::options().append(true).open(&self.transcript).unwrap();
        writeln!(file, "{entry}").unwrap();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// ANB-161: a tree asks you only while its agent waits on you, and says
/// what it asked in its own words. A job Claude Code marks blocked as your
/// message arrives, with no question, is at work and never echoes your words
/// back; a job that asked reads `asks:` with its question under its row
/// (ANB-170), and stops once a tool call of its own shows it was answered,
/// reading idle when its session ends the turn at Claude Code's `shell`.
#[test]
fn a_tree_asks_you_only_while_its_agent_waits_on_your_answer() {
    let mut jobs = Vec::new();
    let wrote = now() - 60;
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("asks", "", |root| {
        add_tree(root, "here", "2", Some("here-asks"));
        let claude = root.join("home/.claude");
        let (mine, asks) = (root.join("here-trees/1"), root.join("here-trees/2"));
        let user = |tree: &Path, at: u64, text: &str| {
            serde_json::json!({"type": "user", "origin": {"kind": "human"}, "cwd": tree,
                "timestamp": timestamp(at), "message": {"content": text}})
        };
        let reply = |tree: &Path, at: u64, text: &str| {
            serde_json::json!({"type": "assistant", "cwd": tree, "timestamp": timestamp(at),
                "message": {"model": "claude-opus-5-5",
                    "content": [{"type": "text", "text": text}]}})
        };
        // Your message has just arrived: Claude Code wrote blocked, your
        // words in its detail, before the agent has asked anything.
        jobs.push(Job::start(
            &claude,
            "a1b2c3d4",
            &mine,
            "busy",
            (
                serde_json::json!({"state": "blocked", "detail": "Put the inbox beside the list",
                    "name": "inbox-rail", "needs": null, "needsAsk": null, "output": null,
                    "worktreePath": mine}),
                wrote,
                &format!(
                    "{}\n",
                    serde_json::json!({"at": timestamp(wrote - 120), "state": "working",
                        "detail": "reading", "text": "Reading the layout."})
                ),
            ),
            &[
                reply(&mine, wrote - 120, "Reading the layout."),
                user(&mine, wrote, "Put the inbox beside the list"),
            ],
        ));
        // It asked, and its session sits idle waiting on the answer.
        jobs.push(Job::start(
            &claude,
            "e5f6a7b8",
            &asks,
            "idle",
            (
                serde_json::json!({"state": "blocked", "detail": "asking about auth",
                    "name": "login", "needs": "Clerk or Supabase?",
                    "needsAsk": {"id": "q1", "text": "Clerk or Supabase?"}, "output": null,
                    "worktreePath": asks}),
                wrote,
                &format!(
                    "{}\n",
                    serde_json::json!({"at": timestamp(wrote), "state": "blocked",
                        "detail": "asking about auth", "text": "Clerk or Supabase?"})
                ),
            ),
            &[
                user(&asks, wrote - 200, "Add sign-in"),
                reply(&asks, wrote - 1, "Clerk or Supabase?"),
            ],
        ));
    });
    let trees = |text: &str| -> Vec<String> {
        text.lines()
            .skip_while(|l| !l.contains("[2] Trees"))
            .skip(1)
            .take_while(|l| !l.contains("[3] Issues"))
            .map(|l| l.chars().take(72).collect::<String>())
            .filter(|l| l.chars().any(|c| c.is_alphanumeric()))
            .collect()
    };
    // Tree `number`'s row and its second line, where it has one: the line
    // under it, indented past the number and mark.
    let lines = |text: &str, number: &str| -> (String, Option<String>) {
        let rows = trees(text);
        let is_its = |r: &String| {
            r.chars()
                .skip(1)
                .collect::<String>()
                .trim_start_matches(['@', ' '])
                .starts_with(&format!("{number} "))
        };
        let Some(at) = rows.iter().position(is_its) else {
            return (String::new(), None);
        };
        let second = rows
            .get(at + 1)
            .filter(|r| r.starts_with("│         "))
            .map(|r| r.trim_matches(['│', ' ']).to_string());
        (rows[at].clone(), second)
    };
    let row = |text: &str, number: &str| -> String {
        let (row, second) = lines(text, number);
        format!("{row}{}", second.unwrap_or_default())
    };
    let yours = "Put the inbox beside the list";
    // ANB-170: the asking tree is two lines, its mark and task, here its
    // session's name, then its question; the working one is a single line.
    screen.wait_for("tree 2 asking and tree 1 at work", |text| {
        let (asking, question) = lines(text, "2");
        let (working, under) = lines(text, "1");
        asking.contains("● e5f6a7b8")
            && question.as_deref() == Some("asks: Clerk or Supabase?")
            && working.contains("◐ a1b2c3d4")
            && under.is_none()
    });
    // Its ask opens its chat, which the stand-in `claude` leaves at once.
    screen.wait_for("back from its chat", |text| {
        text.contains("back from e5f6a7b8")
    });
    screen.press("j");
    screen.wait_for("the cursor on tree 1", |text| {
        text.contains("[1] Tree 1 · here-work")
    });
    screen.press("4");
    screen.press("\r");
    screen.wait_for("tree 1 saying its own last message", |text| {
        text.contains("says      · working inbox-rail") && text.contains("Reading the layout.")
    });
    let shown = screen.text();
    assert!(!shown.contains(yours), "your words said back:\n{shown}");
    assert!(!row(&shown, "1").contains("asks:"), "{shown}");
    screen.press("\x1b");
    screen.press("2");
    screen.press("k");
    screen.wait_for("the cursor on tree 2", |text| {
        text.contains("[1] Tree 2 · here-asks")
    });
    screen.press("4");
    screen.press("\r");
    screen.wait_for("tree 2 saying its question", |text| {
        text.contains("says      ● needs you login") && text.contains("Clerk or Supabase?")
    });
    // A tool call of its own lands: it was answered, and works on.
    let asks = &jobs[1];
    asks.say(
        &serde_json::json!({"type": "assistant", "cwd": root.join("here-trees/2"),
        "timestamp": timestamp(wrote + 10), "message": {"model": "claude-opus-5-5",
            "content": [{"type": "tool_use", "id": "t1", "name": "Bash",
                "input": {"command": "cargo test"}}]}}),
    );
    asks.set_status("busy");
    screen.wait_for("tree 2 back at work", |text| {
        row(text, "2").contains("◐ ")
            && !row(text, "2").contains("asks:")
            && text.contains("says      · working login")
    });
    // Its turn ends at Claude Code's `shell`, waiting on nobody.
    asks.set_status("shell");
    screen.wait_for("tree 2 idle", |text| row(text, "2").contains("○ "));
    let shown = screen.text();
    assert!(
        trees(&shown).iter().all(|r| !r.contains("asks:")),
        "{shown}"
    );
    drop(screen);
    drop(jobs);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-160: a keel repo config that keel cannot read leaves treetop on its
/// own `[issues]`, and the Issues screen says so, naming keel's file.
#[test]
fn a_broken_keel_config_is_named_on_the_issues_screen() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("broken-keel", "", |root| {
        write_script(
            &root.join("bin/keel"),
            "[ \"$1\" = config ] && echo 'keel: /r/k.toml: unknown key linar' >&2\nexit 1\n",
        );
    });
    let bar_has =
        |what: &'static str| move |text: &str| text.lines().last().unwrap_or("").contains(what);
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    screen.press("\t");
    screen.wait_for(
        "the broken config named",
        bar_has("keel config /r/k.toml: unknown key linar; using treetop's [issues]"),
    );
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// A stand-in `claude` process run with `args` from `dir`, its own process
/// group so the `sleep` under it goes with it.
struct Standing(Child);

impl Standing {
    fn start(root: &Path, args: &[&str], dir: &Path) -> Standing {
        let script = root.join("agents/claude");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        write_script(&script, "sleep 600\n");
        let child = Command::new(&script)
            .args(args)
            .current_dir(dir)
            .process_group(0)
            .spawn()
            .unwrap();
        Standing(child)
    }
}

impl Drop for Standing {
    fn drop(&mut self) {
        let group = i32::try_from(self.0.id()).unwrap();
        // SAFETY: signals only the process group this started.
        unsafe { libc::kill(-group, libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

/// ANB-180: a `claude attach` viewer standing in the main checkout watches
/// a session that works elsewhere, so the checkout gets no row for it; a
/// `claude` started there does make it one.
#[test]
fn a_claude_attach_viewer_in_the_checkout_is_not_its_agent() {
    let Workspaces { root, screen, .. } = two_workspaces_with("attach-viewer", "", |root| {
        // The pool's base is the checkout's branch, so the checkout's row
        // would be on the board shown.
        fs::write(root.join("here/treehouse.toml"), "base_branch = \"main\"\n").unwrap();
    });
    let here = root.join("here");
    // A row of [2] whose number, after the border and its two mark
    // columns, is the checkout's.
    let has_checkout_row = |text: &str| {
        text.lines().any(|line| {
            line.chars()
                .skip(3)
                .collect::<String>()
                .starts_with("main ")
        })
    };
    let viewer = Standing::start(&root, &["attach", "abc"], &here);
    // A `claude` in tree 1, found by the same scan as the viewer.
    let working = Standing::start(&root, &[], &root.join("here-trees/1"));
    let seen = format!("claude (process, pid {})", working.0.id());
    screen.wait_for("tree 1's agent", |text| {
        text.contains(&seen) || has_checkout_row(text)
    });
    let board = screen.text();
    assert!(
        !has_checkout_row(&board),
        "a row for the viewer, pid {}:\n{board}",
        viewer.0.id()
    );

    let started = Standing::start(&root, &[], &here);
    screen.wait_for("the checkout's row for its agent", has_checkout_row);
    drop((viewer, working, started, screen));
    let _ = fs::remove_dir_all(&root);
}

/// Tree `number`'s row in [2] Trees, the border and marks before its number
/// left out; empty where it has none.
fn tree_row(text: &str, number: &str) -> String {
    text.lines()
        .skip_while(|l| !l.contains("[2] Trees"))
        .skip(1)
        .take_while(|l| !l.contains("[3] Issues"))
        .map(|l| {
            l.chars()
                .skip(1)
                .take(72)
                .collect::<String>()
                .trim_start_matches(['@', ' '])
                .to_string()
        })
        .find(|r| r.starts_with(&format!("{number} ")))
        .unwrap_or_default()
}

/// ANB-181: a background session started in tree 2 that took tree 3 with
/// `EnterWorktree` is on tree 3, where it works, and not on tree 2, which
/// treetop's record of the lease still names it in; `i` on tree 3 opens its
/// chat.
#[test]
fn a_session_that_enters_another_tree_is_on_the_tree_it_entered() {
    let wrote = now() - 60;
    let mut job = None;
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("entered", "", |root| {
        add_tree(root, "here", "2", Some("here-started"));
        add_tree(root, "here", "3", Some("here-entered"));
        let (started, entered) = (root.join("here-trees/2"), root.join("here-trees/3"));
        // treehouse leased tree 3 to the session as it entered it.
        relist(root, "here", |trees| {
            trees[2]["leased_at"] = timestamp(wrote - 3600).into();
        });
        write_script(
            &root.join("bin/claude"),
            &format!(
                "[ \"$1\" = attach ] || exit 1\necho \"$@\" >> {}\n\
                 echo \"chat $2 is open\"\nexec sleep 120\n",
                root.join("claude-calls").display()
            ),
        );
        let reply = serde_json::json!({"type": "assistant", "cwd": entered,
            "timestamp": timestamp(wrote), "message": {"model": "claude-opus-5-5",
                "content": [{"type": "text", "text": "Fixing it in tree 3."}]}});
        let mut started_here = Job::start(
            &root.join("home/.claude"),
            "c0ffee12",
            &started,
            "busy",
            (
                serde_json::json!({"state": "working", "detail": "fixing it",
                    "name": "c0ffee12", "output": null,
                    "cwd": started, "worktreePath": entered}),
                wrote,
                "",
            ),
            &[reply],
        );
        // Claude Code's session record follows it into the tree it entered.
        started_here.session["cwd"] = entered.to_str().unwrap().into();
        started_here.set_status("busy");
        job = Some(started_here);
    });
    // The tree it left is idle, its report gone with it.
    screen.wait_for("the session on tree 3 and not on tree 2", |text| {
        tree_row(text, "3").contains("◐ c0ffee12") && tree_row(text, "2").contains("○ here-started")
    });
    for _ in 0..4 {
        if screen.text().contains("[1] Tree 3 · here-entered") {
            break;
        }
        screen.press("j");
    }
    screen.wait_for("the cursor on tree 3", |text| {
        text.contains("[1] Tree 3 · here-entered")
    });
    screen.press("i");
    screen.wait_for("its chat with the keys", |text| {
        text.contains("chat c0ffee12 is open")
            && text.lines().last().unwrap_or("").starts_with(" INSERT ")
    });
    let calls = fs::read_to_string(root.join("claude-calls")).unwrap_or_default();
    assert!(calls.lines().any(|l| l == "attach c0ffee12"), "{calls}");
    drop(screen);
    drop(job);
    let _ = fs::remove_dir_all(&root);
}

/// ANB-181: [2] Trees ends with a count of the pool's free trees, which are
/// not listed, and `n` on it leases the next one for a new agent, as `N`
/// does.
#[test]
fn the_free_trees_are_counted_last_and_n_there_leases_one() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("free", "", |root| {
        add_tree(root, "here", "2", None);
        add_tree(root, "here", "3", None);
        // The stand-in treehouse writes down what it is asked.
        let bin = root.join("bin");
        fs::rename(bin.join("treehouse"), bin.join("treehouse-listing")).unwrap();
        write_script(
            &bin.join("treehouse"),
            &format!(
                "echo \"$@\" >> {}\nexec {} \"$@\"\n",
                root.join("treehouse-calls").display(),
                bin.join("treehouse-listing").display()
            ),
        );
    });
    screen.wait_for("the free trees counted, not listed", |text| {
        let rows: Vec<String> = text
            .lines()
            .skip_while(|l| !l.contains("[2] Trees"))
            .skip(1)
            .take_while(|l| !l.contains("[3] Issues"))
            .map(|l| {
                l.chars()
                    .take(72)
                    .collect::<String>()
                    .trim_matches(['│', ' '])
                    .to_string()
            })
            .filter(|l| l.chars().any(char::is_alphanumeric))
            .collect();
        rows.last().is_some_and(|r| r == "Free · 2")
            && tree_row(text, "2").is_empty()
            && tree_row(text, "3").is_empty()
    });
    screen.press("G");
    screen.press("n");
    screen.wait_for("the box for a new agent in a fresh tree", |text| {
        text.contains("New agent in a fresh tree")
    });
    screen.press("\r");
    let calls = root.join("treehouse-calls");
    screen.wait_for("treehouse asked for a tree", |_| {
        fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .any(|l| l.starts_with("get --lease --json --lease-holder treetop"))
    });
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}

/// [3] Ranked asks the model once per workspace, and again only on `R`:
/// leaving for another workspace and coming back shows the ranking it had,
/// with no new ask.
#[test]
fn ranked_asks_the_model_once_and_again_only_on_r_across_a_workspace_switch() {
    let Workspaces {
        root, mut screen, ..
    } = two_workspaces_with("ranked-once", "", |root| {
        let plugins = root.join("config/treetop/plugins");
        fs::create_dir_all(&plugins).unwrap();
        write_script(
            &plugins.join("tix"),
            r#"read -r request
case "$request" in
*'"describe"'*) echo '{"ok":true,"result":{"protocol":1,"name":"tix","kind":"tickets","ops":["list","get"]}}' ;;
*) echo '{"ok":true,"result":{"tickets":[{"id":"ANB-41","title":"Fold the inbox","state":"Todo"}]}}' ;;
esac
"#,
        );
        let here = root.join("here").canonicalize().unwrap();
        fs::write(
            root.join("config/treetop/config.toml"),
            format!(
                "[issues.tix]\nplugin = \"tix\"\nteam = \"ANB\"\n[repos.\"{}\"]\nissues = \"tix\"\n",
                here.display()
            ),
        )
        .unwrap();
        // The model, writing down each ranking it is asked for.
        write_script(
            &root.join("bin/claude"),
            &format!(
                "grep -q 'Rank these' || exit 1\necho asked >> {}\n\
                 echo '[{{\"id\": \"ANB-41\", \"why\": \"the model put it first\"}}]'\n",
                root.join("asks").display()
            ),
        );
    });
    let asks = || {
        fs::read_to_string(root.join("asks"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let ranked =
        |text: &str| text.contains("│ Ranked 1 ") && text.contains("the model put it first");
    screen.wait_for("the panels", |text| text.contains("[2] Trees"));
    // 3 opens In flight, which asks no model; r goes on to Ranked.
    screen.press("3");
    screen.wait_for("In flight", |text| text.contains("[3] In flight 0"));
    assert_eq!(asks(), 0, "In flight asks no model");
    screen.press("r");
    screen.wait_for("the ranking", ranked);
    assert_eq!(asks(), 1, "{}", screen.text());

    // To the other workspace, with [3] Ranked on, and back.
    screen.press("w");
    screen.press("j\r");
    screen.wait_on("there");
    screen.wait_for("there's tree 1", |text| {
        text.contains("Tree 1 · there-work")
    });
    screen.press("w");
    screen.press("j\r");
    screen.wait_on("here");
    screen.wait_for("the ranking it had", ranked);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(asks(), 1, "no new ask on coming back:\n{}", screen.text());

    // R asks again.
    screen.press("R");
    let pressed = Instant::now();
    while asks() < 2 {
        assert!(
            pressed.elapsed() < Duration::from_secs(20),
            "{}",
            screen.text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(screen);
    let _ = fs::remove_dir_all(&root);
}
