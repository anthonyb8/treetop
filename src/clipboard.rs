//! Images off the system clipboard, for the box `N` on [3] opens: Ctrl+V
//! there saves the image copied, such as a screenshot, as a PNG beside the
//! scratch chats, where the issue chat it goes to can read it. The
//! clipboard is read through the program each desktop has for it rather
//! than a library, so treetop links no display libraries and asks the
//! clipboard for PNG, needing no encoder: `wl-paste` on Wayland, `xclip` on
//! X11, `osascript` on macOS and PowerShell on Windows. There is no
//! clipboard to read where treetop runs with no display, as over SSH.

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
        let mut command = Command::new("wl-paste");
        command.args(["--no-newline", "--type", "image/png"]);
        match run(&mut command, "wl-paste") {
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
        let mut command = Command::new("xclip");
        command.args(["-selection", "clipboard", "-target", "image/png", "-out"]);
        return run(&mut command, "xclip").map_err(|_| {
            "reading an image off the clipboard needs wl-paste (wl-clipboard) or xclip".into()
        });
    }
    Err("no clipboard here: treetop runs with no display, as over SSH".into())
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
}
