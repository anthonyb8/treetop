//! Issue chats: a planning chat `N` on [3] starts from one line about what
//! you found or are looking for. Its first message is a brief that has it
//! search the repository's open issues and its code, then either name the
//! issue that already covers it or draft one and file it once you say yes.
//! It reaches the issues only through `treetop tickets`, which it may run
//! without asking, so the source's team and key stay in treetop's config and
//! never in the brief.

use std::path::Path;

use crate::clipboard::Image;
use crate::scratch::Brief;

/// The issue chat's brief for `line`, with the images pasted into it, each
/// `[image N]` in its order, for the workspace at `checkout`. `treetop` is
/// the command that runs this treetop.
pub fn brief(line: &str, images: &[Image], checkout: &Path, treetop: &str) -> Brief {
    let tickets = tickets(treetop, checkout);
    let checkout = checkout.display();
    let pasted = if images.is_empty() {
        String::new()
    } else {
        let listed: Vec<String> = images
            .iter()
            .enumerate()
            .map(|(at, image)| format!("- [image {}] -> {}", at + 1, image.path.display()))
            .collect();
        format!(
            "\n\nThe images I pasted, which you can read to see them:\n{}",
            listed.join("\n")
        )
    };
    let prompt = format!(
        "This is what I found in the repository at {checkout}, or what I am looking for an \
issue about:

{line}{pasted}

Find out whether an open issue already covers it, and if none does, draft one and file it \
once I say yes:

1. Search the repository's open issues with `{tickets} <words>`, a few times with \
different words from what I wrote. It prints each match's id, status and title.
2. Look through the code at {checkout} for evidence: where it happens, what it touches, and \
what explains it. Read only; change nothing.
3. If an open issue matches, name it with its id and title, say why it matches, and stop: \
file nothing.
4. Otherwise draft one. Decide whether it is a bug, something broken, or a feature, \
something missing. If `keel` is installed, start from `keel template bug` or \
`keel template feature` and keep its headings; otherwise use Why, Outcome and Acceptance. \
Put each image where it belongs as `[image N]`. Show me the title and the draft, then ask: \
File it? Reply yes, or tell me what to change.
5. Only after I reply yes, write the draft's body to a file in your working folder and file \
it with `{tickets} new --title \"<title>\" --body <file>`, adding `--image <path>` for each \
image in order, [image 1] first. Give every path in full, from /. It prints the new issue's id and URL: tell me both. File it \
once, and never without my yes.

Reach the issues only through `{tickets}`: no MCP server and no other tool."
    );
    Brief {
        allowed: vec![format!("Bash({tickets}:*)"), "Bash(keel template:*)".into()],
        prompt,
    }
}

/// The command that reaches the tickets of the workspace at `checkout`
/// from anywhere: `treetop -C <checkout> tickets`, each path quoted where
/// the shell would split it, so the brief and its permission say it alike.
fn tickets(treetop: &str, checkout: &Path) -> String {
    let quoted = |word: &str| {
        let is_plain = word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+:@".contains(c));
        if is_plain {
            word.to_string()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    };
    format!(
        "{} -C {} tickets",
        quoted(treetop),
        quoted(&checkout.display().to_string())
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn the_brief_carries_the_line_the_images_by_name_and_how_to_file() {
        let images = [
            Image {
                path: PathBuf::from("/state/images/1-1.png"),
                width: 1280,
                height: 720,
            },
            Image {
                path: PathBuf::from("/state/images/1-2.png"),
                width: 10,
                height: 10,
            },
        ];
        let brief = brief(
            "Ranked goes blank after a switch [image 1]",
            &images,
            Path::new("/code/app"),
            "/bin/treetop",
        );
        let prompt = &brief.prompt;
        assert!(prompt.contains("\n\nRanked goes blank after a switch [image 1]\n"));
        assert!(prompt.contains(
            "- [image 1] -> /state/images/1-1.png\n- [image 2] -> /state/images/1-2.png"
        ));
        assert!(prompt.contains("`/bin/treetop -C /code/app tickets <words>`"));
        assert!(prompt.contains("/bin/treetop -C /code/app tickets new --title"));
        assert!(prompt.contains("Only after I reply yes"));
        assert_eq!(
            brief.allowed,
            [
                "Bash(/bin/treetop -C /code/app tickets:*)",
                "Bash(keel template:*)"
            ]
        );
        let bare = super::brief("x", &[], Path::new("/code/app"), "treetop");
        assert!(
            !bare.prompt.contains("images I pasted"),
            "no images, no list"
        );
        // A path the shell would split is quoted alike in both.
        let spaced = super::brief("x", &[], Path::new("/my code/it's"), "treetop");
        let command = r"treetop -C '/my code/it'\''s' tickets";
        assert!(spaced.prompt.contains(command), "{}", spaced.prompt);
        assert_eq!(spaced.allowed[0], format!("Bash({command}:*)"));
    }
}
