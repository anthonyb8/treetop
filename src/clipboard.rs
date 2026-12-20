//! Images off the system clipboard, for the box `N` on [3] opens and the
//! boxes that start an agent: Ctrl+V there saves the image copied, such as a screenshot, as a PNG beside the
//! scratch chats, where the issue chat it goes to can read it. The
//! clipboard is read through the program each desktop has for it rather
//! than a library, so treetop links no display libraries and asks the
//! clipboard for PNG, needing no encoder: `wl-paste` on Wayland, `xclip` on
//! X11, `osascript` on macOS and PowerShell on Windows. With no display,
//! as over SSH, a `wl-paste` or `xclip` on PATH stands in, such as
//! tether's, which reads the connected laptop's clipboard.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::child::{self, End};

/// How long the clipboard's program gets; PowerShell takes a second to
/// start.
const LIMIT: Duration = Duration::from_secs(10);

/// An image saved off the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

/// What a prompt adds for the agent it goes to about `images`: where each
/// `[image N]` its text names was saved, to read it from. Nothing for none.
pub fn listed(images: &[Image]) -> String {
    if images.is_empty() {
        return String::new();
    }
    let listed: Vec<String> = images
        .iter()
        .enumerate()
        .map(|(at, image)| format!("- [image {}] -> {}", at + 1, image.path.display()))
        .collect();
    format!(
        "\n\nThe images I pasted, which you can read to see them:\n{}",
        listed.join("\n")
    )
}

/// Saves the image on the clipboard as image `number` of a box, under a
/// name no other paste takes. None when the clipboard holds no image; an
/// error when it cannot be read here at all.
pub fn save_image(number: usize) -> Result<Option<Image>, String> {
    // Beside the scratch chats, in the folder every issue chat runs in.
    let dir = crate::scratch::root()
        .ok_or("no home directory to keep images in")?
        .join("images");
    std::fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let path = dir.join(format!("{stamp}-{number}.png"));
    // Anything but a PNG is no image, and what macOS or Windows left of
    // one goes.
    let read = read_png(&path)?;
    let Some((bytes, (width, height))) =
        read.and_then(|bytes| png_size(&bytes).map(|size| (bytes, size)))
    else {
        let _ = std::fs::remove_file(&path);
        return Ok(None);
    };
    std::fs::write(&path, &bytes).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(Some(Image {
        path,
        width,
        height,
    }))
}

/// The clipboard's image as PNG bytes, None when it holds none. macOS and
/// Windows write it to `path` themselves, so it is read back from there.
fn read_png(path: &Path) -> Result<Option<Vec<u8>>, String> {
    if cfg!(target_os = "macos") {
        let script = format!(
            "set f to open for access POSIX file \"{}\" with write permission\n\
             write (the clipboard as «class PNGf») to f\nclose access f",
            path.display()
        );
        let wrote = run(Command::new("osascript").args(["-e", &script]), "osascript")?;
        return Ok(wrote.and_then(|_| std::fs::read(path).ok()));
    }
    if cfg!(windows) {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
             $i = [System.Windows.Forms.Clipboard]::GetImage(); \
             if ($i -eq $null) {{ exit 1 }}; \
             $i.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png)",
            path.display().to_string().replace('\'', "''")
        );
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-STA", "-Command", &script]);
        let wrote = run(&mut command, "powershell")?;
        return Ok(wrote.and_then(|_| std::fs::read(path).ok()));
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    let x11 = std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty());
    if wayland {
        match run(&mut wl_paste(), "wl-paste") {
            Ok(read) => return Ok(read),
            // XWayland's clipboard is the same one, so xclip stands in.
            Err(_) if x11 => {}
            Err(_) => {
                return Err(
                    "reading an image off the clipboard needs wl-paste (wl-clipboard)".into(),
                );
            }
        }
    }
    if x11 {
        return run(&mut xclip(), "xclip").map_err(|_| {
            "reading an image off the clipboard needs wl-paste (wl-clipboard) or xclip".into()
        });
    }
    // With no display, as over SSH, a `wl-paste` or `xclip` on PATH can
    // still reach a clipboard, such as tether's, which reads the connected
    // laptop's. What the first that ran said is why there is no image.
    let mut said = None;
    for mut command in [wl_paste(), xclip()] {
        match run_saying(&mut command) {
            Ok(Some(png)) => return Ok(Some(png)),
            Ok(None) => {}
            Err(why) => {
                said.get_or_insert(why);
            }
        }
    }
    Err(said.unwrap_or_else(|| {
        "no clipboard here: treetop runs with no display, as over SSH, \
         and no wl-paste or xclip, such as tether's, stands in"
            .into()
    }))
}

fn wl_paste() -> Command {
    let mut command = Command::new("wl-paste");
    command.args(["--no-newline", "--type", "image/png"]);
    command
}

fn xclip() -> Command {
    let mut command = Command::new("xclip");
    command.args(["-selection", "clipboard", "-target", "image/png", "-out"]);
    command
}

/// For a clipboard program run with no display: None when it is not
/// installed; what it printed when it gave an image; an error in its own
/// words when it ran and gave none, as there is no telling no image from
/// no clipboard it could reach.
fn run_saying(command: &mut Command) -> Result<Option<Vec<u8>>, String> {
    let ran = match child::run(command, None, LIMIT) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        ran => ran,
    };
    let program = command.get_program().to_string_lossy().into_owned();
    let ran = ran.map_err(|err| format!("{program}: {err}"))?;
    match ran.end {
        End::Exited(status) if status.success() => Ok(Some(ran.stdout)),
        _ => Err(String::from_utf8_lossy(&ran.stderr)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map_or_else(|| format!("{program} read no image"), str::to_string)),
    }
}

/// What `command` printed, None when it ran but had no image to give; an
/// error when `program` could not be run at all.
fn run(command: &mut Command, program: &str) -> Result<Option<Vec<u8>>, String> {
    let ran = child::run(command, None, LIMIT).map_err(|err| format!("{program}: {err}"))?;
    Ok(match ran.end {
        End::Exited(status) if status.success() => Some(ran.stdout),
        _ => None,
    })
}

/// The width and height of a PNG, from its header; None for anything that
/// is not one.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if !bytes.starts_with(SIGNATURE) || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    Some((number(16)?, number(20)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_png_is_known_by_its_header_and_sized_from_it() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(1280u32.to_be_bytes());
        png.extend(720u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1280, 720)));
        assert_eq!(png_size(&png[..20]), None, "cut short");
        assert_eq!(png_size(b"\xff\xd8\xff\xe0 a JPEG"), None);
        assert_eq!(png_size(b"some text copied"), None);
    }

    /// With no display, as over SSH, Ctrl+V reads the clipboard through a
    /// `wl-paste` on PATH, such as tether's, and says in its words why it
    /// gave nothing, trying `xclip` when `wl-paste` fails; with neither on
    /// PATH there is no clipboard here. In a process of its own, for PATH's
    /// sake, with stand-ins.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn with_no_display_a_wl_paste_on_path_stands_in_for_the_clipboard() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = crate::jobs::tests::config_root("clipboard");
        if !crate::jobs::tests::in_process_of_its_own(
            "clipboard::tests::with_no_display_a_wl_paste_on_path_stands_in_for_the_clipboard",
            &root,
        ) {
            return;
        }
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(1238u32.to_be_bytes());
        png.extend(491u32.to_be_bytes());
        let copied = root.join("copied.png");
        std::fs::write(&copied, &png).unwrap();
        let wl_paste = bin.join("wl-paste");
        std::fs::write(
            &wl_paste,
            format!(
                "#!/bin/sh\n[ -f {0} ] && exec /bin/cat {0}\n\
                 echo 'wl-paste: the clipboard holds no image/png' >&2; exit 1\n",
                copied.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wl_paste, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: this process runs only this test, on this thread.
        unsafe {
            std::env::remove_var("DISPLAY");
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::set_var("XDG_STATE_HOME", root.join("state"));
            std::env::set_var("PATH", &bin);
        }

        let image = save_image(1).unwrap().expect("the copied image");
        assert_eq!((image.width, image.height), (1238, 491));
        assert_eq!(std::fs::read(&image.path).unwrap(), png);

        std::fs::remove_file(&copied).unwrap();
        assert_eq!(
            save_image(2),
            Err("wl-paste: the clipboard holds no image/png".into())
        );

        // A wl-paste that reaches no clipboard, as the real one with no
        // display, leaves it to an xclip that can.
        std::fs::write(&copied, &png).unwrap();
        std::fs::rename(&wl_paste, bin.join("xclip")).unwrap();
        std::fs::write(
            &wl_paste,
            "#!/bin/sh\necho 'Failed to connect to a Wayland server' >&2; exit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&wl_paste, std::fs::Permissions::from_mode(0o755)).unwrap();
        let image = save_image(3).unwrap().expect("the image through xclip");
        assert_eq!((image.width, image.height), (1238, 491));

        std::fs::remove_file(&wl_paste).unwrap();
        std::fs::remove_file(bin.join("xclip")).unwrap();
        assert!(save_image(4).unwrap_err().starts_with("no clipboard here"));
    }
}
