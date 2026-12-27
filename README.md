# treetop

An htop-style view of a [treehouse](https://github.com/kunchenguid/treehouse) worktree pool.
See which coding agent works in each tree, whether it is waiting on you and what the tree serves, and jump to the agent in one key.
Ask an assistant where every agent stands and what to do next, send an agent a task in a fresh tree or a tree you pick, and read what each agent reports back on its tree's row.
Switch between the pools of every repository you use it in without leaving it.
Mark trees, then return them to the pool or destroy them, with git's view of each tree on screen so nothing unpushed goes by accident.
Follow each tree's pull request through CI and review to the merge, send a failure back to its agent in one key, and see which issues a merge leaves ready.
Check on it all from your phone too, with `treetop serve` (see [On your phone](#on-your-phone)).

treetop only talks to treehouse through its CLI (`treehouse status --json`, `get --lease`, `lease`, `return`, `destroy`), so a treehouse upgrade keeps working without a fork.

## Install

On Linux (x86_64 or arm64):

```sh
curl -fsSL https://raw.githubusercontent.com/anthonyb8/treetop/main/install.sh | sh
```

It installs the latest release to `~/.local/bin` when that is on PATH, else `/usr/local/bin`, after checking the download against its published SHA-256.
Set `TREETOP_VERSION=v0.1.0` before `sh` to install a specific release.
From source: `cargo install --git https://github.com/anthonyb8/treetop`.

Once installed, `treetop update` installs the latest release over itself in one step, checked against its SHA-256 as the script checks it, and `treetop update v0.1.0` a given one.
It restarts `treetop serve`'s service where `treetop serve --install` set one up, so the phone gets the new version too.
An open treetop checks for a newer release every hour and says `treetop v0.1.60 out: U updates` in its summary; `U` installs it as `treetop update` does and starts it in its place, on the same workspace, once no action is under way.
One whose binary was replaced from outside, by `treetop update` or install.sh, says `treetop updated: U restarts` instead.

### Windows

Releases carry no Windows build, so build it from source with `cargo install --git https://github.com/anthonyb8/treetop`, with the web app built first if you want `treetop serve` to have it.
`treetop update` says so instead of installing, and no newer release is offered; once you install a new build over the old one, `U` restarts on it.
Agent chats run in a Windows pseudo console, and the shell tab opens PowerShell.
Text pasted into the terminal comes in as keys there, so keys that come in together are read as one paste.
The processes in a tree and the ports they serve come from `/proc`, so on Windows none are listed, and `treetop serve --install`, which writes a systemd service, is for Linux.

## Release

Bump `version` in `Cargo.toml` in a PR and merge it: the push to main releases that version.

`.github/workflows/release.yml` runs on every push to main and releases only when `Cargo.toml`'s version has no tag yet, so a merge that does not bump it publishes nothing.
It builds and tests the web app in `web/`, runs the tests, builds static musl binaries for x86_64 and arm64 with the web app embedded, and publishes them with checksums as a GitHub release, which creates the tag at the merge.
Pushing a `v*` tag by hand still releases that tag, refused when it does not match `Cargo.toml`.

## Use

Run `treetop` from anywhere inside a pooled repository; run anywhere else, it opens the workspace you used last (see [Workspaces](#workspaces)).

treetop opens on the Trees screen, laid out in numbered panels down the left, with the tree under the cursor in a window on the right, [1]: [2] Trees, which holds the table, [3] Issues and [4] Info.
Its top row has the two screens, Trees and Issues.
`2` to `4` give a panel the keys, from a panel or the window in Normal, and `1` gives them to the window; the bar names the panel with the keys, such as `PANEL 2`, then `^P menu` and `? keys`, which list what there is to do and every key.
When the window's agent shows a question with choices, its bottom border offers them on the number keys, and pressing one answers it; a question that has just opened by itself takes no number for a moment.
[3] Issues shows two tabs in its title, such as `[3] In flight 4 │ Ranked 6`: In flight, what the trees are working on, then Ranked, what to start next across the repository.
A tree's issue is its [keel run](#keel-runs)'s first, else the one the tree was picked up from or given with `I`; a tree with neither is on none.
While [2] has the keys and [3] shows In flight, it marks the line of the tree under [2]'s cursor in grey, following it as it moves; `3` puts [3]'s cursor on that line.
When [3] has the keys, `j` and `k` move its cursor, `g` and `G` go to the first and last, and the list scrolls to keep the cursor in sight.
`1`, with [3]'s issue in the window's issue tab, gives the window the keys, where `l` goes on to the issue's project and `h` back; `s` (`issue_status`) changes its status, `a` (`issue_assignee`) who it is assigned to, `v` (`issue_project`) its project and `p` (`issue_priority`) its priority, as on the Issues screen, `c` (`issue_comment`) comments on it and `O` (`open_issue`) opens it in the browser.
A change shows at once, and one refused is put back and says why.
Every issue of every tree is read together, with the one under [3]'s cursor and what blocks each open issue of their projects, on opening a workspace, after a change here and every five minutes; one that could not be read says so, and why.
`r` (`ranked`) on [3] switches between In flight and Ranked and a click on a tab in the title shows that list; [3] keeps the one picked last, whichever panel has the keys.
While [3] has the keys, [1] shows the issue under its cursor and follows it, as it follows [2]'s trees, and goes back to the tab it had when they leave.
In flight lists each tree on an issue grouped by the issue's Linear project, A to Z, with issues in no project (or not read yet) last under `No project`. Each project's name heads its trees, drawn as branches under it (`├─`, `└─`): the tree first, then the issue's ID, its status and title, and the PR column's label when the tree has a PR, such as `└─ tree 2 ANB-198 In Review Show the PR checks in [4] Info · #106`. Within a project the trees keep the order they are listed in; the cursor steps over the project names.
It is drawn from the trees and the issue read above, so it asks no model, and an issue picked up from Ranked shows there at once.
Enter, `l` or `P` on one gives [2] the keys, its cursor on that tree; a click on one shows the issue in the window, as on Ranked, where the same keys change it.
The bottom bar lists those keys whenever an issue has them.
Ranked lists the issues assigned to you and those assigned to no one that nobody has started, in triage, the backlog or to do, in the order a model would start them: each with its rank, its project in a column (`–` for none, and no column when none of them is in one), its priority, the tree on it or `unassigned`, and a few words on why.
One that waits on an issue not done is marked `⊘` and says which in place of why, with the blocker's status when it is in hand, begun or in a tree here, such as `waits on ANB-205 (In Development)`.
The order comes from `claude -p` with Sonnet, with no tools and none of your settings, given each issue's title, status, priority, labels, project, cycle, assignee and what blocks it, but not its description; when it cannot answer, the issues are listed by priority and the panel says why.
Whatever it answers, yours come before the unassigned ones of their priority, bugs included, the blocked ones go last, each after what blocks it, and one it leaves out goes in by its priority.
They are read and ranked when Ranked is first shown in a workspace, and again only on `R` (`rank_again`); switching to another workspace and back keeps the ranking, and one still being ranked when you switch away finishes for its workspace in the background rather than being asked for again on coming back; and while [3] shows In flight no model is asked.
`P` (`pick_up`) picks the issue under its cursor up into a fresh tree, and the rest of [3]'s keys act on it as on a tree's issue.
One that waits on another is not picked up and says on what, unless every blocker is in hand: then the first `P` says `P again to pick it up anyway`, and a second `P` straight after picks it up.
`N` (`issue_chat`) on [3], on any of its lists, opens a box titled "New issue from what you found" for a line about what you found or are looking for; `N` on [2] still starts an agent in a fresh tree.
Ctrl+V there pastes the image on the clipboard, such as a screenshot, as `[image 1]` where the cursor is, listed under the text with its size; with no image on the clipboard the bar says so.
It reads the clipboard through `wl-paste` or `xclip` on Linux, `osascript` on macOS and PowerShell on Windows. On a server reached over SSH, with no display, it runs the `wl-paste` or `xclip` on PATH anyway, so [tether](https://github.com/anthonyb8/tether)'s, which read the connected laptop's clipboard, make it work there too; with neither, the bar says there is no clipboard here.
Enter starts an issue chat, a planning chat named `issue 1`, `issue 2` and on, listed with the workspace's planning chats and opened as a new one opens.
Its first message is a brief with your line and the images' paths: it searches the repository's open issues with `treetop tickets` and its code for evidence, then names the open issue that matches and files nothing, or shows a draft from keel's bug or feature template and files it with `treetop tickets new` only after you reply yes.
It may run `treetop tickets` and `keel template` without asking; the new issue shows in [3] on its next read, or at once after `R`.
Enter gives [1] the keys on it, whichever tree [2]'s cursor is on.
[4] Info shows the tree under the cursor, the main checkout on its row, and follows it as it moves, a row each: `tree`, its number and where it is; `branch`; `PR`, its label and what its plugin says of it, or `none yet`; `ports`, each port it serves with `shared to phone` or `on the internet` on one shared; `git`, `clean`, or how many files are changed and commits unpushed, `nothing` for none, with how far the main checkout is behind; `agent`, its name, whether it is working, idle or asks you, and how full its context is; `status`, what its row's one-word state stands for, such as its question (see below); and `run`, the keel run's playbook with `paused`, `2 flagged` (decisions flagged for your attention) or `stale` where there is something, or `none`.
Enter shows the tree's info tab in the window, and the steps of its run are in the run tab.
[2] Trees names the project whose trees it lists and the base branch whose board it shows in its title, `[2] Trees · app · development`; `w`, or a click on that name, lists the workspaces to switch to another (see [Workspaces](#workspaces)).
Each base branch the trees were cut from is a board of its own, and `b` (`base`) switches to the next one, the cursor on its first tree; treetop opens on the pool's base.
Trees waiting on you on another board are counted after the base, `[2] Trees · app · development ▲2`, and so are planning chats asking you while the pool's base board is not shown.
A board's trees are grouped by what each is doing, under Needs you, Working, Reviewing, Done and Idle from top to bottom, then Parked.
The free trees are not listed: the board ends with a `Free · 2` line that counts them, and `n` on it, as `N` anywhere, leases the next one for a new agent.
With no free tree it reads `Free · 0`, and `n` there says the pool is full.
Needs you holds the trees that ask you or failed; Working, those whose agent works or plans, or waits on a local run; Reviewing, those whose PR is open, as a draft, on its checks, in review, ready to merge or queued, while their agent is not at work; Done, those whose agent finished its turn with no PR open or whose PR merged; and Idle, the rest, whose agent stopped or that have none.
Parked trees stay under Parked whatever they are doing, and on the pool's base board the workspace's planning chats are grouped with the trees, under Needs you, Working or Idle.
Each heading counts what is under it, `Working · 2`, and a group with nothing in it is not shown.
As a tree's status changes it moves to its new group, and the cursor goes with it; an action treetop runs on it moves no row.
Its table keeps only the `#` and AGENT columns, [4] Info and the window showing the rest.
Each row is one line: the tree's number, a mark, its state in one word in a column of its own, and its task in words, such as `4 ● asks     ANB-41 Show the PR checks`. A tree on a ticket goes by the ticket and its issue's title once Linear is read, never by its session's title; one on none by the task its keel run or its agent was started with, else its lead agent's name where it was given one, else its branch; the headings' names are in AGENT too.
The marks are `●` asks you, `✗` failed, `✓` done, ready to merge or merged, `◐` working, `◌` planning, while its keel run is still understanding the task, `◎` in review, and `○` idle, its agent stopped or there is none.
The word is `asks`, `failed`, `merged`, `ready` (to merge), `waits` (on CI or the merge), `running` (its turn ended with a test run, a build or another command of its own still going), `working`, `planning`, `review` (its PR is open and its agent at rest), `done` (its agent finished its turn) or `idle`.
[4] Info's `status` row says exactly what it stands for: `asks:` and its question in its own words, `asks: changes requested`, or `asks: gate` and the gate; `failed:` and the checks that failed, or `agent died`; `ready to merge · approved, checks green`; `in review` and its PR's label, such as `#12 draft`; or `waits on CI`, `waits on the merge`, which a wait on CI becomes once the PR's checks have passed, or `waits on a local run`, from an agent whose turn ended with a background command still running, though not a dev server left on.
`/` finds trees by the task their rows show, and still by number, branch, holder, ticket, PR or agent.
Ctrl+P on a tree offers what moves its PR on where it applies: `F` sends failed checks, a failed run or changes asked for to its agent, `M` asks an approved PR's agent to `/merge squash` it, and `S` ships the branch, or shows a ship run waiting on you.
With trees marked, `x` parks them together, or brings them all back when all are parked already, and Ctrl+P offers what the marked trees can be given.
The PR tab's sections step with `h` and `l`, since `1` to `4` give the panels the keys.
A planning chat is a Claude session in no tree that can read the repository, for planning a project before any tree is leased.
"New planning chat" on Ctrl+P starts one and opens it, ready to type to; type `/keel-spec` into it to turn what was planned into Linear issues.
Each shows as a row under Needs you, Working or Idle, its name marked `◌` while it works, `○` idle, or `●` asking, its question in its chat, and Enter or `i` (`insert`) opens it in a popup, as a scratch chat opens.
`E` twice on its row deletes it, its session and its conversation, as `x` twice does in `C`'s list.
A folded Needs you heading counts the chats asking you with the trees waiting on you.
A chat started before planning chats existed shows on every workspace's board; the scratch chats `C` starts never do.
On a screen under 120 columns the panels stack the whole width instead: [2] Trees on top, then [3] Issues, [4] Info and the window, [1], at the bottom.
On a screen under 31 rows, or a stacked one too short to keep the window 12 rows tall under them, [3] Issues and [4] Info fold to a title line each that still says what they show in short: [3] the ID and title of the issue under its cursor, [4] the tree, what its agent is doing and how many commits are unpushed.
Giving a folded one the keys, with `3` or `4`, opens it in place, taking its rows from [2] Trees rather than the window, and giving [2] the keys folds it again.
A screen wide but short keeps the panels down the left beside the window, with only [3] and [4] folded.
Under 80 columns or 20 rows there is no window: Enter on a tree opens its chat in a popup over the board.

| Key | Action | Does |
|---|---|---|
| Enter, `l` |  | give the keys to the chat of the agent in the tree under the cursor, in the window, in Normal, where Enter again starts Insert, starting a cold one again, else go to the tree itself (see [Agent chats](#agent-chats) and [Entering a tree](#entering-a-tree)); on a group's heading, fold the group or open it again |
| `i` | `insert` | as Enter, but the chat's window gets the keys in Insert, ready to type to the agent at once |
| `1` to `4` |  | give the keys to the window, [1], or to [2] Trees, [3] Issues or [4] Info, from a panel or the window in Normal; while the window's agent shows a question with choices, `1` to `9` from the window answer it instead |
| Ctrl+Q | `to_window` | give the keys to the window, in Normal; from Insert, drop to Normal; from Normal, give them back to the panel that had them (see [Normal and Insert](#normal-and-insert)) |
| Ctrl+P | `palette` | open the menu: every action that applies where it is opened, grouped by what it acts on, each with its key, found by typing a few of its words, a tree number or a branch, and run with Enter (see [Agent chats](#agent-chats)) |
| `[` `]` | `prev_tab` `next_tab` | from a panel or the window in Normal, where `←` `→` do too, step through the window's tabs: chat, shell, diff, PR, issue, run and info |
| `t` | `go_to_tree` | go to the tree itself, even when its agent has a chat: its tmux pane or a window in it, else a shell there (see [Entering a tree](#entering-a-tree)) |
| `I` | `issue` | open the issue the tree under the cursor works on; on a tree with none, pick one from the Issues list to record on it (see [Issues](#issues)) |
| `n` | `new_agent` | start a new agent in the tree under the cursor: a held one keeps its branch; on the `Free` line, in the next free tree, as `N` does, or say the pool is full; "New agent in the checkout" on Ctrl+P starts one in the main checkout, for work that needs no tree |
| `N` | `new_tree` | start a new agent in a fresh tree, on a branch named for the task (see [New agents](#new-agents)) |
| `m` | `message` | write a message to the agents in the marked trees, or the tree under the cursor |
| `:` | `ask` | ask the assistant about the tree under the cursor, or write `@17 ...` for that tree's agent (see [The assistant](#the-assistant)) |
| `A` | `assistant` | open the assistant's chat, where it answers, starting it if there is none |
| `D` | `diff` | show the side-by-side diff of the tree under the cursor in the window's diff tab, with the keys |
| `r` | `return` | return the marked trees, or the one under the cursor, to the pool; its dialog names each tree's branch, its uncommitted and unpushed counts, the pid of every live process a return would stop and any [keel run](#keel-runs) that holds it, and `D` in it destroys them from disk instead, after reviewing treehouse's preview of each |
| Space | `mark` | mark or unmark the tree under the cursor |
| `x` | `park` | park the tree under the cursor, setting it aside under Parked, or bring it back |
| `/` | `filter` | filter by number, task, branch, holder or agent; Enter keeps it, Esc clears it |
| `o` | `open_port` | open the port the tree serves, `http://localhost:<port>`, in the browser, or the `browser` the config names (see [Config](#config)), or copy it to the clipboard where there is no desktop; a tree serving several, such as a frontend and a backend, offers a menu of them |
| `p` | `share_port` | share the port the tree serves with your phone and show its address as a QR code to scan with the phone's camera; it runs `tether share <port>`, or the `share` the config names (see [Config](#config)); pressed again on a port already shared, it takes the share down; a tree serving several offers the same menu as `o` |
| `P` | `publish_port` | put the port the tree serves on the internet, for anyone with the link, and copy that link to the clipboard; it runs `tether share --public <port>`, or the `publish` the config names; pressed again on a port already public, it takes it off the internet, as `x` in its popup does, with `tether unshare <port>`, or the `unpublish` the config names; a tree serving several offers the same menu as `o` |
| `Q` | `share_code` | show a shared port's QR code and address again, without sharing anything: treetop reads them back from `tether shares`, so a port shared before it started shows too; on a port that is not shared it says which key shares it |
| `v` | `pr` | show the tree's PR in the window's PR tab, with the keys: its checks, review threads and CodeRabbit's comments (see [The PR view](#the-pr-view)) |
| `O` | `open_pr` | open the tree's PR the same way (see [After the agent](#after-the-agent)) |
| `F` | `send_failure` | send what failed on the tree's PR, a check's log or a review's requested changes, to its agent |
| `M` | `merge` | ask the agent of a tree whose PR is approved to `/merge squash` it |
| `R` | `resume` | resume the tree's stopped or failed agent in the tree, with its conversation and the flags it was started with, rather than a fresh dispatch that loses them |
| `H` | `hand_off` | hand the work of the tree's agent to a new agent in the same tree, on a handoff the old one writes and you read over first (see [Handoffs](#handoffs)) |
| `E` | `delete_agent` | delete the agent of the tree, running or cold, with its session and conversation, through its plugin's `remove` (Claude Code's `claude rm`), and keep the tree, or on a planning or issue chat's row delete that chat; press it twice, since the first press only asks, and any other key between keeps it |
| `S` | `ship` | start a ship run of the tree's branch, such as no-mistakes', after a dialog; on a run under way, show it |
| `b` | `base` | show the next base branch's board of trees |
|  | `rename` | rename the branch of the tree under the cursor, from Ctrl+P |
| `w` | `workspaces` | list the workspaces, from the panels or a window in Normal, to switch to another: the pool of another repository treetop has been opened in |
| `C` | `scratches` | scratch chats, tied to no tree: start one, open one, or delete one (see [Scratch chats](#scratch-chats)) |
| Tab |  | go from Trees to the Issues screen and back (see [Issues](#issues)) |
| `j` `k`, `g` `G` |  | move; the arrows do nothing on [2] Trees |
| Esc |  | clear the filter, then the marks |
| `U` | `update` | install a newer treetop release and restart on it, or restart on one installed from outside (see [Install](#install)) |
| `?` | `help` | show every key; `treetop keys` lists them in a shell, by action (see [Keys](#keys)) |
| `q` | `quit` | quit |

In a true-colour terminal (`COLORTERM=truecolor`) treetop draws in gruvbox-material (medium), as Neovim does: lualine's sections for the bars and the table header, `CursorLine` for the selected row, `WinSeparator` for borders. Elsewhere it uses the terminal's 16 ANSI colours.

[4] Info's `git` and `ports` rows are what a destroy would lose.
`git` says what is not safe yet, in a Powerlevel10k prompt's symbols: `⇡2` commits on no remote, `+1` staged, `!3` unstaged and `?4` untracked files, each only when there are some, so a clean tree is blank.
`─` means git could not read a held tree, which deserves a look before it goes.
`ports` lists every TCP port the tree's processes listen on, lowest first, so a frontend and a backend both show; the processes themselves are in the info tab and the return dialog.
A port shared with your phone carries a `p` after it, and one on the internet a `P`: the key that put it there, so what anyone with the link can open is in [4] Info rather than only in the popup that shared it.
treetop reads which ports are shared back from `tether shares`, or the `shares` the config names, every 10 seconds and at once after `p`, `P` or `x`, so a share made outside treetop, or before it started, is marked too.
`o` opens the port in the browser on a desktop, and where the tree serves several it opens a menu of them, each with the process listening on it, picked with its number or `j`/`k` and Enter or `l`, while Esc or `h` closes it; on a server reached over SSH it copies the URL to the clipboard of the computer you are typing at, through the terminal (OSC 52; inside tmux, `set-clipboard on`).
A row's agents come from the sources under [Agents](#agents).
Where a tree has several, the most pressing live one leads, waiting on you, then busy, then idle, the most recently active first; a stopped agent leads only where nothing is live, and Enter opens the agent that leads.
The assistant is never a tree's agent.
A Claude Code session under a config dir other than the default one is labelled with it, `● fix-login [keel]` for one under `~/.keel/claude` (see [Config](#config)).
Its mark is the tree's, not its agent's own status: `✗` with `failed: agent died` when its process died, as on a restart (see [What agents say](#what-agents-say)), `✓` for one that finished its turn, and `○` for one that stopped.
The list is one board per base the held trees were cut from (see [New agents](#new-agents)), a tree whose base is unknown on the pool's: the board's trees under their groups' headings, then Parked under a heading with a blank line above it.
`b` steps through the boards, the pool's base first and the rest by name, and `/` filters the board on show.
The repository's main checkout is a row on its branch's board only while an agent works in it, in the group its own agent and PR give it, as a tree's do.
treetop keeps it on its upstream: it fetches every five minutes, and whenever the shared refs move, as an agent's fetch or push moves them, it fast-forwards the checkout and says so on the status line.
It only ever fast-forwards, and only a checkout on a branch with an upstream, with no tracked changes, no commits of its own and no agent busy in it.
One it leaves is said on the status line, once each time how far behind it is changes, with why: `main is 2 commits behind, not fast-forwarded: it has changes`, `it has commits of its own` or `an agent is busy in it`.
`treetop serve` does the same, so the checkout keeps up while no terminal has treetop open.
Work happens in trees, but "New agent in the checkout" on Ctrl+P starts an agent in the main checkout itself, on whatever it has checked out and with no branch named for it, for work that needs no tree; its row then opens its chat.
The assistant is never shown there, and neither is a stopped session, since sessions run there in place are not its agent.
Within a group, trees go by number, then the planning chats, so a row moves only as its group changes.
An agent's last activity is its latest report, or when its Claude Code transcript last grew.
The cursor stops on headings too, and Enter on one folds its group to the heading, which then says how many of its trees wait on you, `Needs you · 2  ● 1 waiting on you`, or opens it again; a filter opens every group and leaves out those it finds nothing in.
Trees held for later can be parked with `x`, and `x` again brings one back: they go under the Parked heading, open at the bottom of [2] Trees, and Enter on the heading opens or folds it.
A parked tree stays there even when it needs you, a filter still finds it, and returning a tree clears it, since it is kept in its `treetop.json` as `parked`.
A tree an older treetop put on the Backburner shows under Parked, and its `treetop.json` says `parked` the next time treetop writes it.

treetop refreshes on two clocks, the way htop stays fast.
Processes and their ports come straight from `/proc` every 2 seconds, and agents every 4.
Git counts are checked every 4 seconds too, but git runs only for a tree inotify saw change: each held tree's tracked directories and git dir are watched, and a commit, fetch or push in the shared refs rereads every tree's unpushed count.
Every tree is read in full every 2 minutes as a backstop, and a tree inotify cannot watch is read every time.
Together that costs under 5% of one core.
The pool itself comes from `treehouse status`, which takes seconds of CPU, so it is listed only when `git worktree list` changes (a tree leased, returned or destroyed, but not a commit), after every action, and every 2 minutes as a backstop.
How old that listing is shows on the bottom bar with the pool's counts, which are off while `SHOWS_COUNTS` in `src/ui.rs` is false.

On opening, treetop draws the last listing it saved under `$XDG_CACHE_HOME/treetop` (else `~/.cache/treetop`) at once, in italics and marked "cached listing", until a live one lands.

## The diff

`D` shows the tree under the cursor in a side-by-side diff, in the window's diff tab with the keys, the way a pull request shows it: everything its branch changes against its base, the branch it was cut from (see [New agents](#new-agents)) or else the pool's (`base_branch` in `treehouse.toml`, else `origin/HEAD`), measured from their merge base, plus uncommitted and untracked files.
Removed lines sit on the left and the added lines that replace them on the right, row by row, with line numbers on both sides; within a changed line, the words that differ are highlighted.
Every file runs in one scroll, each under a header with its path and its additions and deletions, and the header of the file you are reading stays pinned to the top.
Code is coloured as an editor colours it, by the grammars [bat](https://github.com/sharkdp/bat) ships, for every language they cover, such as Rust, TypeScript, Svelte, TOML and Markdown; a file with none, such as plain text, stays one colour.
Each hunk is coloured on its own, since the lines between hunks are not there to carry a comment or a string across.
The diff opens plain and its colours come in a moment later, read in the background; past 20,000 lines the rest stays plain.
Its colours are Neovim's under gruvbox-material (medium): its syntax groups for code, `DiffDelete` and `DiffAdd` behind lines, a brighter shade of each behind the words that differ, `LineNr` for numbers, `diffLine` for hunks, `diffFile` for paths.
In a terminal without true colour, code stays one colour, since 16 colours cannot tell a keyword from a type beside the diff's own red and green.

| Key | Action | Does |
|---|---|---|
| `j` `k` |  | a line |
| Space, `b` |  | a page |
| `d` `u` |  | half a page |
| `n` `p` | `next_file` `prev_file` | the next or previous file |
| `h` `l` |  | sideways, for lines wider than their half |
| `[` `]` | `prev_tab` `next_tab` | step the window's tabs, as `←` and `→` do |
| `g` `G` |  | the top or the end |
| Ctrl+R | `reload` | read the diff again |
| `w` | `workspaces` | list the workspaces, to switch to another |
| `q` | `leave` | give the keys back to the panels; the diff stays in its tab |
| Esc |  | as `q` |
| Ctrl+Q | `to_window` | as `q` |

The diff is read in the background and holds still while it is open; reopening it after the tree's counts have moved reads it again.
Only the rows on screen are drawn, so a diff of fifty thousand lines scrolls as fast as a short one.

## Agents

treetop finds agents from what they already leave behind, so nothing has to wrap or configure them.
A pid two sources both see counts once, where the more specific source saw it; a source it cannot read adds nothing and shows no error.

- **`agent.json`**, an open convention any agent or wrapper can follow: a file in the tree's own git directory (`git rev-parse --git-dir`), where `git status` never sees it.
  It counts while its `pid` is alive, so an agent that crashes leaves nothing stale behind.
  `status`, one of `busy`, `idle` or `waiting`, is optional, and so is `attach`, the command that opens the agent's chat in a terminal, which Enter runs.

  ```json
  { "name": "fix-login", "pid": 4242, "status": "waiting", "attach": ["my-agent", "attach", "fix-login"] }
  ```

- **Agent plugins** (see [Plugins](#plugins)), each asked what agents it sees. Claude Code's is built in: Claude Code's `EnterWorktree` moves a session into a tree without changing its process's working directory, so the plugin reads its running sessions from `~/.claude/sessions` (or `$CLAUDE_CONFIG_DIR`, or each dir `[claude] config_dirs` lists, see [Config](#config)), checks each pid is the one that started the session, and takes the tree from the latest `cwd` in the session's transcript.
  This gives the session's name and whether it is busy, idle or waiting on you; Claude Code's `shell`, set as a background turn ends, reads idle, and a status treetop does not know never reads as waiting on you.
  It also gives what an interactive session last said in its own words: its last reply in its transcript, nothing while a tool call it made since runs; a background one's words are in its job's report (see [What agents say](#what-agents-say)).
  It also reports every background job in `~/.claude/jobs` with no running session as a **cold** agent, drawn `◌`: Enter attaches to it, which starts it again with its conversation kept.
  An agent a plugin reports, running or cold, shows in the tree whose `treetop.json` names its job, else in the tree it last worked in when that was since the tree's lease began, so one started by hand stays on its tree while a tree that has been returned and handed out again never shows the last lease's agent, even one still running.
  It stays there however long ago it finished; only what waits on you forgets a question a day old whose session has stopped, and a finished job after a day.
  These files are internal to Claude Code, so a release that changes them blanks this source until treetop catches up.
- **A process** standing in the tree whose name, or the script its interpreter runs, is a known agent: `claude`, `codex`, `aider`, `opencode`, `gemini`, `goose`, `amp` or `cursor-agent`.
  `TREETOP_AGENTS=one,two` adds names. This sees any agent started inside a tree, by name only.
  A `claude attach` viewer is not one: the session it opens is found in the tree that session works in.

A waiting agent is drawn in the warning colour, a busy one in green and an idle one muted; `·` means the source cannot tell.

A held tree keeps its background agents awake while treetop runs, so an agent never comes apart from its tree.
Claude Code's daemon retires a background session that has sat idle for about an hour; treetop pins each one in a held tree, as Ctrl+T in `claude agents` does, so the daemon leaves it running, and starts any that has gone cold again in the background, with its conversation and no new message, at most once every ten minutes.
A cold one with no conversation saved to resume is left cold, and a wake that comes up as a new session rather than the cold one removes the new one, so waking never piles up sessions.
The main checkout keeps none, and a tree being returned stops keeping its agents: the return stops and unpins them.
An agent treetop starts in a pool tree is told that the tree is its own, so it works there rather than taking a second tree with `EnterWorktree` and leaving the first empty.

When treetop leases a tree to start an agent, it records the lease in `treetop.json` in the same git directory: the agent, when it leased the tree, and later its job, ticket and branch.
A return removes it, so a tree handed out again never carries the last agent's record.
`treetop status` includes it as each tree's `sidecar`.

## Config

`~/.config/treetop/config.toml` (or under `$XDG_CONFIG_HOME`) is optional; with no file, treetop runs as it ships.
It holds what belongs to one setup rather than to treetop, such as stopping a dev stack when a tree is returned:

```toml
[hooks]
on_dispatch = ["notify-send", "agent started"]
on_return = ["harness", "stack", "down"]
```

A hook is a command and its arguments, run in the tree with `TREETOP_TREE`, `TREETOP_BRANCH` and `TREETOP_TICKET` set, and given two minutes.

treetop has only the panels [Use](#use) describes, so a `layout` left in the config from when it had a table layout too is ignored: treetop opens on the panels and says on the bar to delete it.

A repository can add hooks of its own under `[repos]`.
Its `on_return` runs in each of its trees after the global one, for what only it needs, such as clearing a Rust tree's build leftovers so a returned tree does not keep tens of gigabytes of old test binaries.
Its `on_catch_up` runs in its main checkout each time treetop fast-forwards it (see [Use](#use)), given ten minutes, so what new trees are seeded from, such as installed packages, keeps up with the base; a failure shows on the status line.

```toml
[repos."~/treetop"]
on_return = ["cargo", "clean", "-p", "treetop", "-p", "issues", "-p", "linear"]

[repos."~/endo/app"]
on_catch_up = ["harness", "provision"]
```
One that fails is written to the log and never stops the start or return it belongs to.
treetop will not open on a config file it cannot read, such as one with a misspelt setting or a value of the wrong kind, and neither will `treetop keys`: each says which file and which entry is at fault, and exits.

`[guard] in_tree` names commands of your own that act on the tree they run in, such as stopping its dev stack, each as the words it starts with; the guard hook lets an agent run them only in a tree it holds:

```toml
[guard]
in_tree = ["docker compose down"]
```

Issues come from named sources, each a ticket plugin and the settings it is given; Linear's plugin is built in and the default.
A repository picks its source by its main checkout's path under `[repos]`, and one without an entry has none, so an unrelated repository shows no one's issues.
Its Issues screen says what to add, and `w` shows a source anyway.
Each Linear source names the environment variable holding its personal API key (Linear's Settings > Security & access > Personal API keys), so a work and a personal workspace each get their own:

```toml
[issues.work]
key_env = "LINEAR_API_KEY_WORK"
team = "END"

[issues.personal]
key_env = "LINEAR_API_KEY_PERSONAL"
team = "ANT"

[repos."~/endo/app"]
issues = "work"
```

A source with `finish = true` has a ticket marked done once its tree's PR merges; it is off by default, since Linear's own GitHub integration often does that already:

```toml
[issues.personal]
key_env = "LINEAR_API_KEY_PERSONAL"
team = "ANT"
finish = true
```

Where [keel](#keel-runs)'s repo config names a repository's Linear team and key, as `[linear]` with `team` and `key` in `~/.keel/you/repos/*.toml`, that is the repository's source, ahead of its `[repos]` entry, so treetop lists the team agents file in and the two never drift.
treetop asks `keel config --json --sources` once a process for each repository, and `key` is the name of the variable holding the key, as `key_env` is.
The source is the `[issues]` table with the same `team` and `key_env`, keeping its name and its other settings such as `finish`; with none, it is one named `keel`, and treetop needs no `[issues]` at all.
A repository whose `[repos]` entry names a source on a plugin other than Linear keeps it.
Without keel, or where its config names no team, treetop's own tables are used as above.
Where keel cannot read its config, they are too, and the Issues screen says so as it opens, naming keel's file, as `keel config ~/.keel/you/repos/me.toml: linar: unknown key; using treetop's [issues]`.
An error about a key or team from keel's config names that file.

A repository's PRs come from its ship plugins, named under `[repos]` in the order they are asked (see [After the agent](#after-the-agent)).
With no `ship`, a repository uses GitHub's alone, and `ship = []` leaves PRs out:

```toml
[repos."~/endo/app"]
issues = "work"
ship = ["no-mistakes", "github"]
```

`browser` is the command `o` and `O` open a URL with, in place of `xdg-open` (or `open` on macOS and `explorer`, the default browser, on Windows).
Each `{url}` in its words becomes the URL, else the URL is added last.
It runs whether or not there is a desktop session, so on a server reached over SSH it can hand the URL to the browser on the computer you are typing at, as [tether](https://github.com/anthonyb8/tether)'s `tether open` does.
It runs off the screen's thread, with the status line saying it is opening until it is done.
Where it will not start, or exits unsuccessfully within five seconds, the URL is copied to the clipboard instead, with the first line of its error on the status line, such as `tether: no browser connected; copied http://localhost:5173`; one still running by then, as a browser it started itself is, counts as opened.
Being a top-level key, it goes above the first `[section]` heading in the file:

```toml
browser = ["tether", "open"]
```

`share` is the command `p` shares a port with so the phone can reach it, and `treetop serve` its own, `tether share` when the config names none.
Each `{port}` in its words becomes the port, else the port is added last.
It runs off the screen's thread, and the first line it prints that starts with `http` is the address treetop draws as a QR code, in black on white whatever the theme, so the phone's camera reads it.
With [tether](https://github.com/anthonyb8/tether), that address is the port on your tailnet over HTTPS, so the phone needs only the Tailscale app; `tether unshare <port>` stops sharing it.
Where the command fails, or prints no address within 30 seconds, as `tether share` does on a tailnet without Serve while it waits for you to enable it, the popup says what it wrote instead.
Like `browser`, it goes above the first `[table]`:

```toml
share = ["tether", "share"]
```

`publish` is the command `P` puts a port on the internet with, `tether share --public` when the config names none, and `unpublish` the one `x` takes it down with, `tether unshare` when it names none.
`{port}` works in both as in `share`, and the first line `publish` prints that starts with `http` is the link treetop copies to the clipboard and shows as a QR code.
With tether, the link is the port on Tailscale Funnel, on the first free of HTTPS ports 443, 8443 and 10000, so three ports can be public at once, and whoever opens it needs nothing installed.
Funnel must be allowed in the tailnet's policy; where it is not, the popup shows the link tether prints to allow it.
tailscaled must also let you write its serve config, which it does for root and for the operator user: where neither `p` nor `P` works and the popup says `Access denied: serve config denied`, `sudo tailscale set --operator=$USER` once is what it wants.
`tether unshare` stops the port's tailnet share along with its public one, so `p` and `P` both take a port all the way down, and `p` shares it again afresh.

```toml
publish = ["tether", "share", "--public"]
unpublish = ["tether", "unshare"]
```

`shares` is the command the PORTS column reads the marks from, `tether shares` when the config names none.
It takes no port, and prints a line an address, as `https://host:5173 -> http://localhost:5173`, with ` (public)` on the ones the internet can reach; treetop marks the local port each line forwards to, and anything else it prints is ignored.
Where the command is missing or fails, no port is marked and nothing is said: sharing a port reports its own failures.

```toml
shares = ["tether", "shares"]
```

`[claude]` lists the Claude Code config dirs treetop finds sessions in, for a setup that runs some sessions under a `CLAUDE_CONFIG_DIR` of their own, as keel's `keel claude` does with `~/.keel/claude`:

```toml
[claude]
config_dirs = ["~/.claude", "~/.keel/claude"]
```

Sessions, background jobs and their reports are read from every dir, and each session is attached, messaged, resumed, kept awake, stopped and cleared under the dir it came from: its attach command is `env CLAUDE_CONFIG_DIR=<dir> claude attach <id>` for any dir but the default one, which is never named, since naming it would move Claude Code's `.claude.json`.
A new agent starts under the first dir listed.
Plan usage is read from the default dir's login.
With no `[claude]` table it is `$CLAUDE_CONFIG_DIR`, else `~/.claude`, as Claude Code picks.

`treetop tickets` lists the repository's open tickets from its source, `--mine` those assigned to you, and any other words search their titles; it is the quickest check that a key and team are right.
`treetop tickets new --title <title> --body <file> [--image <path>]...` files a ticket in that source, with the file's text as its description, and prints its id and URL.
Each image is uploaded to Linear first and shown where the text says `[image N]`, counting the images in the order given, or at its end where it is never named; a source on a plugin cannot upload, so a ticket with images fails there before anything is filed.
`treetop -C <dir> tickets ...`, as in git, runs it as if started in `dir`, which is how an issue chat, outside the repository, reaches its tickets.
treetop calls `https://api.linear.app/graphql` over HTTPS itself, so the key never appears in a process list.

### Keys

`[keys]` moves treetop's actions onto keys of your own, so a key you would rather have elsewhere, or one your terminal or tmux takes, can be changed without changing treetop.
Each entry names an action as `treetop keys` lists it and gives it one key or a list of them, and the actions it does not name keep the keys treetop ships with, the ones this README shows, but for a key an entry takes from them:

```toml
[keys]
park = "Q"
issue_new = "N"
next_tab = ["]", "ctrl+n"]
```

This parks a tree with Shift+q, starts a new issue on the Issues screen with Shift+n, and steps the window's tabs with Ctrl+N as well as `]`.
An action named here is on only the keys it gives, so `park` is no longer on `x`, and `[]` leaves an action on no key at all.
`treetop keys --init` adds `[keys]` to the end of the config with every action in it, each on its own key, commented out and under a line saying what it does and where, so a key is changed by uncommenting its action's line and editing it.
It makes the config file where there is none, and leaves one that already has `[keys]` as it is.

A key is written as it is typed, `z` or `]`, with `Z` for Shift+z, which `shift+z` also means.
A named key is `space`, `enter`, `tab`, `esc`, `left`, `right`, `up`, `down`, `home`, `end`, `pageup`, `pagedown`, `backspace` or `f1` to `f24`.
`ctrl+`, `alt+` and `shift+` go before a key, such as `ctrl+n`, `alt+x` or `shift+f5`; Shift goes only with a letter, a named key or an F key, and Ctrl with a letter is one key in either case.
`+` itself is a key, written `+`, or last after a modifier, as in `ctrl++`.
Most terminals send Ctrl+\\ and Ctrl+4 as one byte, which treetop reads as Ctrl+4, so give an action both, `"ctrl+\\"` and `"ctrl+4"` as `[keys]` writes them.

A key given here is taken from treetop's own action on it wherever the two are read together, so a binding needs no second entry to clear the way.
Above, `park = "Q"` takes Shift+q from `share_code` on the Trees screen, which is left on its other keys, here none; `park = "Z"` would leave the Issues screen's `issue_fold_all` its Shift+z, since the two are never read on one screen.
A key given to a `global` action is taken from every screen.

treetop will not open on a `[keys]` it cannot use, and `treetop keys` will not list one; each names the entry at fault, such as `keys.prak: no such action; treetop keys lists every one`, and exits.
An entry naming an action treetop no longer has, such as `plan_new`, `plan_draft` or `plan_create` from the Plan screen it once had, `backburner`, `fold_backburner` or `fold_parked` from the two shelves it once had, or `zoom`, `double`, `keys_left`, `keys_down`, `keys_up`, `keys_right`, `focus_left`, `focus_down`, `focus_up` or `focus_right` from the table layout it once had, is ignored instead: treetop opens, says so on the bar, and `treetop keys` says so before its list.
It refuses:

- an action with no such name;
- a key it cannot read;
- one key in two entries where both are read: on one screen, or with either action `global`;
- a letter or other typed key, without Ctrl or Alt, for a `global` action;
- a fixed key;
- `to_window` on no key, since it is the way from a chat back to Normal.

These keys are fixed, so every screen keeps a way round and a way out whatever is rebound:

- everywhere: movement on `j`, `k`, `g`, `G`, `up`, `down`, `home`, `end`, `pageup` and `pagedown`; `1` to `9`; Enter, Tab, Shift+Tab and Esc, which open, switch screen and go back; and Ctrl+C, which quits;
- `l`, Enter's other key, on the trees, [3] Issues, the window, the diff and the PR;
- `h`, `left` and `right` in the window, the diff, the PR and on the Issues screen;
- `d` and `u`, half a page, in the window, the diff and the PR;
- `space` and `b`, a page, in the diff, and `space` on the Issues screen, where `J` and `K` scroll the issue and `backspace` goes back.

A `global` action is read on every screen, so it can take none of them.
The keys of a dialog, a picker, the compose box and a chat in Insert, such as `y` and `n` in the return dialog, are not actions, and stay as they are.

`to_window` is on Ctrl+Q alone.
A Caps Lock remapped to an F key, such as F19, does what Ctrl+Q does once `to_window` is given that key too, `to_window = ["ctrl+q", "f19"]` (see [Normal and Insert](#normal-and-insert)).
xterm, and the terminals that copy it, send Shift+F1 to Shift+F12 for F13 to F24, so treetop reads those as F13 to F24 where an action is on the F key and none on the Shift one.
A chat in Insert sends every key to its agent but `to_window`'s, and in most chats `palette`'s too, so a `global` action takes only a key with Ctrl or Alt, or an F key: a plain letter there could never be typed to the agent again, and is refused.

`treetop keys` lists every action a line, as the config leaves it: where it is read, its name, its keys, or `none`, and what it does.
The first column is one of `global`, read on every screen and from a chat; `trees`, [2] Trees; `linear`, [3] Issues and the window's issue tab; `window`, the window in Normal; `diff` and `pr`, the window's diff and PR tabs; and `issues`.
An action on more than one is one action, with one name and one set of keys, such as `issue_status` in [3] Issues and on the Issues screen.
Run it after editing `[keys]` to see the result, or why it is refused.

An action left on no key can still be run from the menu, Ctrl+P, where it is listed with no key: it offers most of the Trees screen's actions by name, each with the key it is on, such as `share_code` above.
One it does not list, such as an Issues screen action, needs a key to be used.

## Plugins

A plugin is any executable file in `~/.config/treetop/plugins` (or `$XDG_CONFIG_HOME/treetop/plugins`) that speaks JSON on stdin and stdout; `treetop plugins` lists what it finds and why it cannot use one.
treetop runs it once per call, writes one request and closes stdin, then reads one reply:

```json
{"protocol": 1, "op": "describe", "config": {}, "args": {}}
{"ok": true, "result": {"protocol": 1, "name": "my-agent", "kind": "agent", "ops": ["start", "find"]}}
{"ok": false, "error": {"code": "not_found", "message": "no job 0908e7f3"}}
```

- `describe` says what the plugin is: its `protocol`, which must be 1, its `name`, its `kind` (`agent`, `tickets` or `ship`) and the `ops` it answers.
- An error's `code` is one of `not_found`, `unsupported`, `auth`, `conflict`, `unavailable` or `failed`; any other reads as `failed`. A non-zero exit or a reply that is not JSON fails with what the plugin wrote to stderr.
- Each call has a timeout: 3 s for `describe` and `find`, 10 s for `list`, `get`, `status` and `attach`, 30 s for anything else. The plugin runs in its own process group, which is killed at the timeout, so it must not leave a child holding its stdout once it exits.
- Fields are only ever added within a protocol, so a plugin should ignore the ones it does not know.

An agent plugin answers these ops:

| Op | Args | Result |
|---|---|---|
| `start` | `dir`, `name`, `prompt`, `isolated` (`dir` is a tree of the agent's own, to stay in) | `id`, once the agent runs |
| `find` | `dirs` | `agents`: each with `id`, `name`, `dir`, `live`, and optionally `pid`, `status` (`busy`, `idle` or `waiting`), `background`, `attach`, `said`, its last message in its own words, `context`: `{ "used", "window", "parts" }`, `parts` each `{ "name", "tokens" }`, largest first, and `spend`: `{ "input", "cache_read", "cache_write", "output" }`, the tokens its session has spent |
| `attach` | `id` | `argv`, the command that opens its chat in a terminal |
| `send` | `id`, `text` | `delivered`, for an agent that is not running |
| `usage` | none | `limits`, each `{ "name", "percent", "resets_at" }`, and `at`, when they were read, both in seconds since the epoch; the plan its agents run on, which the chat's sidebar shows |
| `resume` | `id`, or `dir` and optionally `since`, seconds since the epoch | `id` it runs under now; starts a stopped or failed agent again with its conversation and the flags it was started with: job `id`, else the newest one not running that worked in `dir`, written since `since`; Claude Code's runs `claude --bg --resume` with the job's `respawnFlags`, where it was started |

`describe` may also give `screen`, which tells treetop how to type a message into a running agent's chat: the input box is a line starting with `input` between two lines starting with `rule`, and a screen with no input box but one of `dialogs` on it is waiting on an answer.
Dim text in the box is the chat's own hint, such as Claude Code's for a queued message, and counts as empty.
One of `away` on the screen's last few lines means the chat has left its agent for a list of other sessions, which `←` in an empty input box opens; treetop keeps `←` from it there, and opens the agent's chat again when it shows.
Claude Code's is `{"input": "❯", "rule": "─", "dialogs": ["Do you want to", "❯ 1."], "away": ["describe a task for a new session", "enter to return"]}`; without one, treetop types on a timer.
| `stop` | `id` | nothing; the agent stops and is no longer kept awake |
| `remove` | `id` | nothing; the agent is deleted, running or not, so it is found nowhere again; Claude Code's is `claude rm` |
| `keep` | `ids` | `woken`, the ids it started again; keeps the agents of held trees running, starting cold ones again |
| `clear` | `dir` | `removed`, the ids it deleted, and `failed`; deletes every agent that worked in `dir`, in any state, failed ones included, when its tree is returned or destroyed |

A ticket plugin answers these, with its source's settings as `config`:

| Op | Args | Result |
|---|---|---|
| `list` | `filters`: `mine`, `label`, `state`, `project`, `cycle` (`current` or a number) and `query`, each optional | `tickets`: each with `id`, `title`, `state`, `labels`, and optionally `assignee`, `project`, `cycle`, `url` and `branch` |
| `get` | `id` | the ticket, with its `description`, and optionally `links`: each `{ "id", "kind", "done" }`, `kind` being `blocks`, `blocked by` or `related` |
| `branch` | `id` | `branch`, the name its system gives the ticket's branch |
| `start` | `id` | nothing; marks it started and assigns it to the key's user |
| `finish` | `id` | nothing; marks it done, where its source sets `finish = true` |

A ship plugin says where each tree's branch stands after its agent:

| Op | Args | Result |
|---|---|---|
| `status` | `dir`, the main checkout, and `trees`: each `{ "dir", "branch" }` | `branches`: one per branch it has something to say about, each with `branch`, `stage`, and optionally `label`, `url`, `head`, `detail` and `failing` |
| `logs` | `dir`, the tree, and `branch` | `text`: what failed and the end of its output, for the tree's agent |
| `view` | `dir`, the tree, and `branch` | `pr`: the branch's PR read whole for the PR view, or null for none: `number`, `title`, `url`, `state`, `draft`, `author`, `base`, `branch`, `head`, `body`, `additions`, `deletions`, `files`, `commits`, `review`, `merge`, `checks` (each `name`, `outcome`, `workflow`, `seconds`, `url`, `log`), `threads` (each `author`, `path`, `line`, `resolved`, `code`, `code_line`, `body`, `replies`) and `bot`, CodeRabbit's review (`reviewed`, `reviewing`, `findings`: each `kind`, `severity`, `path`, `lines`, `title`, `body`, `fix`, `prompt`, `resolved`) |
| `run` | `dir`, `branch` and `intent` | once the run is under way, which goes on after the call returns |
| `attach` | `dir` and `branch` | `argv`, the command that shows the run under way in a terminal |

`stage` is one of `running`, `gate`, `failed`, `draft`, `checks`, `ci_failed`, `changes`, `conflicts`, `review`, `approved`, `queued`, `merged`, `closed` or `idle`; any other reads as `running`.
`gate`, `failed`, `ci_failed`, `changes` and `conflicts` need you.
`label` is the few characters [4] Info's PR row shows, such as `#12 ✗ ci`, `detail` the lines the info tab adds, and `head` the commit the PR or run is on.
`failing` names the checks that failed, which a failed tree's row says as `failed: test (ubuntu)`; without it the row says the label.
`idle` means it has nothing current to say, such as a pipeline whose run ended, so the next plugin's answer shows.

Claude Code's plugin is built in, and `treetop plugin claude` serves it on stdin and stdout like any other; a plugin of your own named `claude` replaces it.
Two ship plugins are built in the same way, `treetop plugin github` and `treetop plugin no-mistakes`.
treetop starts new agents with it unless `TREETOP_NEW_AGENT` names a command.

## What the actions run

Both run in the background, up to four trees at once, while treetop stays on screen; each row is marked `◐` while its action is queued or runs, and `✗` with `failed:` and the action when it fails.
The info tab shows the end of each tree's last action's output, and a failure also shows its last line in the status line.

- **Return** first shows a dialog listing each tree's uncommitted files, unpushed commits and running processes, or "unknown changes" where git cannot read it. On `y`, for each tree at once:
  1. it removes the tree's background agents through their plugin, running, cold or failed, so none is found in the tree when it is leased again; a plugin that answers `clear` removes every one that worked in the tree, those it does not show included; a session that moved in with `EnterWorktree` runs from elsewhere, so treehouse would not stop it, and removing it can hand the tree back already, through the `WorktreeRemove` hook, which the return then takes as done; an agent its plugin cannot remove is stopped instead, so the tree stops keeping it awake;
  2. runs the `on_return` hook, if the config names one;
  3. runs `treehouse return --force`, which stops the processes left in the tree (the dialog replaces treehouse's own prompt), with `--if-lease-id` for a tree treetop leased, so a lease someone has taken since is never returned;
  4. deletes the branch treetop named for it when its work is in the pool's base branch, or when its PR merged with the branch where it is now, which covers a squash or rebase merge; a branch with commits after the merge is kept;
  5. removes `treetop.json`.

  The row turns available as soon as its return finishes.
- **Destroy** runs `treehouse destroy`'s dry run with every `--include-*` flag in the background and shows it in a dialog per tree. `y` removes the tree's background agents as a return does, then runs it with `--yes`; `n` keeps the tree.

`q` while an action runs waits for it to finish; `Ctrl-C` quits at once and leaves the running command to finish on its own.

The tree treetop was started in is never a target, because returning or destroying it would kill the shell standing in it, and neither is the main checkout.

## Agent chats

The Trees screen has a window on the tree under the cursor: [1], on the right of the panels, or under them on a narrow screen (see [Use](#use)).
Whatever has the keys has its border in Normal's green, a panel too, and a window in Insert has it in Insert's colour; the bottom bar names the mode (see [Normal and Insert](#normal-and-insert)).

The window names the tree and its branch in its border, and has its tabs in a bar on its first row; `[` and `]` step through them from the window or from any panel, as `←` and `→` do from the window, and a click on one shows it:

- **chat**: the agent's chat, live, where an agent offers one.
- **shell**: a shell in a held tree, live, in `$SHELL`, run in a terminal of treetop's own as a chat is; Ctrl+Q gives it the keys, and it keeps running behind the screen as a chat does, and while `w` is on another workspace, until treetop quits or the tree is returned.
- **diff**: the tree's diff, as `D` shows it (see [The diff](#the-diff)), on a held tree; the main checkout's row has no diff or PR tab, as `D` and `v` do nothing there.
- **PR**: the tree's PR, as `v` shows it (see [The PR view](#the-pr-view)), on a held tree, named with what [4] Info's PR row says of it.
- **issue**: the issue under [3]'s cursor, the tree's own until it moves, with its text and comments, its images in the text as on the Issues screen, a click on one showing it over the whole screen until Esc, and its project, with every issue's status; `h` and `l` go between them, and `s`, `a`, `v`, `p`, `c` and `O` are as in [3] Issues
- **run**: the steps of the keel run that holds the tree, the one under way picked out, while an active or paused run holds it (see [keel runs](#keel-runs)).
- **info**: the tree in full (see [The info tab](#the-info-tab)).

A window given the keys with nothing in it to type into, its info or run, keeps them from the panels: Esc or `q` gives them back, and `[` and `]`, or `←` and `→`, step through its tabs.

**Ctrl+P** opens the menu over whatever is on screen, with the actions that apply there grouped under headings, each with the key that does the same at its right, so the menu teaches the keys.
First the tree under the cursor, headed with its number and what its row says it works on, such as `Tree 2 · Runs know their issues`; with trees marked, `2 marked trees` in its place, with only what takes marks: return, message and park.
Then the tree's ports, where it serves any; then the issue under [3]'s cursor, such as `Issue ANB-155`, whose keys are read on [3] Issues and say so, as `s on [3]`; then what works everywhere.
An action only shows where it applies: the PR's, `v` and `O`, on a tree with a PR, `M` on an approved one, `F` where checks failed, a run failed or changes were asked for, and `R` where the tree's agents have all stopped.
An action on no key, such as `rename`, shows with none, and runs from the menu all the same.
Typing narrows it to the commands with every word typed, each group keeping its place, and picks the best answer, one starting with the first word before one with it further in; a tree number or a branch offers to open that tree, under the last group, as Enter on it does, clearing a filter or opening a folded group that hid it.
Up and Down pick a command, as the menu's bottom border says, Enter runs it as its key does on [2] Trees, and Esc closes it.
A menu too long for the screen scrolls, the heading of the group at its top kept over it.
In a tree's agent chat treetop takes Ctrl+P for it, as it takes Ctrl+Q; a shell keeps it, as its history's previous line, and so do the assistant's and scratch chats.

Moving the cursor keeps the tab, so the diff tab shows each tree's diff in turn and the PR tab each tree's PR, once the cursor rests on it; a PR read before shows as it was last read, and `v` reads it afresh.
A tab the tree under the cursor has not got shows its info instead.
At the right of the bar, how full the agent's context is and what its session has spent; the chat popup's sidebar has them in full (see below).
Once the cursor has rested on a tree for a moment, the chat tab shows its agent's chat, so moving down the list opens no chat on the way; a tree whose agent is not running says Enter starts it again, since opening it would.

Enter gives the chat's window the keys in Normal and Enter again starts Insert, ready to type to, while a click in the chat goes straight to Insert; Ctrl+Q gives the window the keys in Normal too (see [Normal and Insert](#normal-and-insert)), and a click outside it takes them back, with the chat still running on screen.
An agent's question counts as seen once its chat has had the keys, not when it only showed in the window.
The chat's terminal is the size of the inside of the window, under its tab bar, and follows it when the terminal is resized.

The assistant's chat (`A`) and the scratch chats (`C`) belong to no tree, so they open in a popup over treetop instead, the way `D` opens the diff; so does a tree's chat given the keys over the Issues screen, or on a terminal too small for the window, and one without the keys there stays out of sight.
The pool stays on screen, dimmed, round the popup's border, so a chat never passes for a Claude Code session of your own; a bar on the popup's first row, inside its border, names the agent, with the keys out at its right.
Where the popup is at least 100 columns wide, a sidebar at its right takes 30 of them and shows how full the agent's context is: tokens used, the window, and a bar that turns to warning colours from 75%, as the agent nears compacting it.
Under that is an estimate of where those tokens come from: the memory files and skills listing Claude Code put in before the first request, the rest of that request as the system prompt and tools, and everything since as the conversation.
Claude Code's numbers come from its transcript: the tokens its latest request sent, against a window of a million tokens for a Claude 5 model, a `[1m]` one or one already past 200k, else 200k.
An agent that cannot say shows "not known for this agent".
Below it, Usage shows how much of your plan is used, a bar for each limit, such as the five-hour and weekly ones, with when each resets and how old the reading is, then what this session has spent: its fresh input, cache reads, cache writes and output, each request counted once, its subagents' included.
Claude Code's limits are asked of Anthropic as `/usage` asks, with Claude Code's login from `~/.claude/.credentials.json`, once a minute and every five minutes while that fails.
treetop only reads the login: an expired one is left for Claude Code to renew, since renewing it here would sign Claude Code out, and until then the sidebar shows the reading Claude Code last kept in `~/.claude.json`, with its age.
At the bottom is the chat's tree: its git state and PR as [4] Info shows them, then under Ports each port it serves with the process listening on it, then under PR its link and what its plugin says of it, such as its checks and review.
**Ctrl+Q** always takes the keys back, whatever the chat is doing: from a popup, back to the list as you left it, and from a tree's chat in Insert, to Normal.
It is not a Claude Code default.
The agent's session keeps running after you leave.

A chat shows "opening" until its first screen has finished drawing, and is drawn a whole frame at a time, so it never flashes half-drawn.
A chat you leave keeps running in the background with its screen current, so Enter on it again is instant; treetop keeps the 8 most recently left, and ends them when their agent goes away or treetop quits.

treetop runs the chat in a terminal of its own and draws it, so nothing the chat does to its terminal reaches yours, and treetop keeps refreshing behind it.
Keys, pastes and the mouse go to the chat: the wheel scrolls back through it, three lines a step, and clicks work as they do in Claude itself.
Over the window's chat while a panel has the keys, the wheel still scrolls it, wherever treetop has the mouse.
treetop takes the mouse while a chat has the keys, and on the panels, for a click on the project's name and the wheel, so selecting text there takes Shift as you drag; elsewhere the terminal and tmux keep it.
From the keyboard, Ctrl+O opens Claude's transcript view, where j/k move a line and Ctrl+u/Ctrl+d half a page; PgUp and PgDn also work where a keyboard has them.

A background Claude Code session (started with `claude --bg`, or backgrounded) opens with `claude attach`, which never starts a second copy.
Ctrl+Z also leaves it.
A chat only ever shows the agent it was opened on: `←` on an empty prompt, which would open Claude's own list of sessions, does nothing, and if the chat reaches that list another way, such as double Ctrl+C, treetop opens the agent's chat again at once and says so in the status line.

An agent with an `attach` command in its `agent.json` opens the same way.
An agent running in a tmux pane, such as an interactive `claude`, belongs to that pane and cannot be opened elsewhere: Enter goes to the tree instead, which inside tmux switches to its pane.

### Normal and Insert

A window with the keys is in one of two modes, as in vim, and the bottom bar names it at its left, as Neovim's status line does: `NORMAL` in green, or `INSERT` in blue; with a panel holding the keys it names the panel, such as `PANEL 2`, or how many trees are marked, such as `3 MARKED`, in grey.
The border of what has the keys takes the same colour.
The bar offers `^P menu` and `? keys`, except in Insert, where it says the key back to Normal, and over a question, where it says the keys that answer it; a diff or a PR with the keys lists its own on its own bar, and `?` is not read there.
`?` shows them all; on a screen too short for them `j` and `k`, or the arrows, scroll them, as the bottom of its box says.

**Normal** gives the keys to treetop.
`[` and `]` (`prev_tab`, `next_tab`), or `←` and `→`, step through the window's tabs, from a chat as from any other.
`j` and `k` scroll a line and `d` and `u` half a page, on the chat's history as on the diff and the PR, whose other keys work as ever.
`i` (`insert`) or Enter on a chat or shell starts Insert.
`I` (`issue`) opens the tree's issue, as on [2] Trees, and `?` (`help`) shows every key.
`w` (`workspaces`) opens the workspaces, giving the keys back to the panel.
`2` to `4` give the keys to that panel, as from the panels.
Esc, `q` (`leave`) or Ctrl+Q gives the keys back to the panel that had them.

**Insert** gives every key to the chat or shell, Esc too, which interrupts Claude Code.
**Ctrl+Q** drops back to Normal.
A Caps Lock remapped to an F key, such as F19 (with keyd on Linux or Karabiner-Elements on a Mac, on the machine whose keyboard you type on, over SSH too), does all Ctrl+Q does in one key once `[keys]` gives that key to `to_window` as well, `to_window = ["ctrl+q", "f19"]` (see [Keys](#keys)), while Esc still interrupts Claude Code.
Ctrl+P keeps working as before, and a shell keeps it for itself.

`i` on a tree gives its chat's window the keys in Insert at once.
Ctrl+Q from the panels, and Enter on a tree, land in Normal, so nothing typed reaches an agent by accident; a second Enter starts Insert, and a click in the chat lands in Insert, ready to type.
The diff, PR, run and info tabs have nothing to type into, so they are only ever in Normal.
In Insert the bar at the bottom says the key back to Normal.
The mouse wheel over a window scrolls what it shows, from the panels and from Normal on a chat or shell; on a diff or PR with the keys, the terminal keeps the mouse, so text selects there as ever.

## The assistant and dispatch

treetop is where agents are sent out, and the assistant is who keeps track of them for you.

`n` opens the compose box in the window, the one the cursor drives where there are two, for a new agent in the tree under the cursor, started in as it is.
`N` opens it for a new agent in a fresh tree from the pool instead, leased with `treehouse get --lease` when the job runs, so two quick dispatches never share one.
`:` opens it to the assistant, about the tree under the cursor (see below).

Enter sends it, Alt+Enter breaks the line (or Shift+Enter, as on Windows, where Windows Terminal takes Alt+Enter for fullscreen), Esc cancels, Ctrl+U clears the text and Ctrl+W a word; a paste keeps its line breaks.
The text wraps and the box grows with it.

### The assistant

`:` sends what you type to the assistant with the tree under the cursor as context.
It answers in its chat, which `A` opens.
A message that starts with `@` goes to an agent instead, not the assistant: `@17 put it in branding/` types it into tree 17's agent's chat, as `m` would.
`@` takes a tree number, `main`, or the start of an agent's words, `@fix-log` for "fix the login redirect", and several `@`s send to each; one that names no tree, or more than one, opens the box again on what you typed, with the status line saying why.
On the Issues screen, `:` (`ask`) opens the box with the issue under the cursor as context.

It is `claude --bg --name treetop-assistant`, started in the main checkout the first time you send it something, with a system prompt that makes it the pool's assistant rather than a coder.
A message to it is sent the way `m` sends one, typed into its chat behind the screen.
treetop finds it again by its name: while it runs, and for a day after it stops, through `claude attach`, which starts it again with its conversation kept.
After that a new one starts.
A coordinator from before the assistant, named `treetop-coordinator`, is never taken for it, since it acts itself; it is left off the rows, and a new assistant starts beside it.
It is never a tree's agent: a badge at the right of the bottom bar shows it instead, `assistant · answering` while it works on your message, `asks you`, `idle` or `stopped`, and none before it first starts.

It sees and manages the other agents through treetop commands it may run without asking.
Anything they do not cover, such as returning a tree with work left in it, stays a request to you, for you to carry out with treetop's keys:

| Command | Does |
|---|---|
| `treetop status` | prints JSON: each held tree's branch, uncommitted and unpushed counts and ports, its agents with their state and what each last said, each background agent's latest report (the question it is waiting on while it still asks, else its last message in its own words, never a status line), its PR's stage as `ship`, and its issue as `issue`; idle trees are only counted, and `ready` lists the issues the merged trees' issues leave ready; `summary` comes first: the held trees, the PRs by stage, `needs_you`, each tree waiting on you and why, and `ship_error`, why some PRs could not be read |
| `treetop tickets [--mine] [words]` | prints the repository's open issues |
| `treetop dispatch <new\|main\|N> <task>` | starts an agent on a task in a fresh tree, the main checkout or tree N |
| `treetop resume <tree\|job>` | starts a stopped or failed agent again in its tree, with its conversation and the flags it was started with, as `R` does |
| `treetop send <tree\|agent> <message>` | types a message into an agent's chat, as `m` does |
| `treetop return <tree>` | gives a tree back to the pool, as `r` does, when the guard below lets it |

`treetop status` answers in milliseconds while treetop is open on the workspace or `treetop serve` serves it: each writes the workspace's status every two seconds once it has read the pool, under `$XDG_CACHE_HOME/treetop`, and `status` prints that when it is under ten seconds old.
With neither running it reads the pool itself, which takes seconds, `treehouse status` most of them.

`treetop return` never stops a process for whoever runs it.
It refuses a tree that any live process works in, other than the caller's own: a process standing in it, or an agent treetop places in it.
Beyond that, the caller may return the tree its own agent works in, or, when it is no agent, the tree it stands in; any other tree only once its PR has merged or it is on no branch, with nothing uncommitted and nothing unpushed.
It also refuses a tree a [keel run](#keel-runs) holds, active or paused, whoever asks, and says to stop the run with `keel run stop` first.
treehouse's own `--if-lease-holder` checks only the name it is handed, so this is the check to go through; everything it refuses is yours to return with `r`, whose dialog names what would be lost.
`treetop guard <tree>` gives the same verdict without acting, and `--in-tree` the verdict on a command that acts on the tree it runs in, which the caller may run only in a tree it holds, or in one back in the pool that nothing runs in.

### The guard hook

Agents give trees back with `treehouse return` and `destroy` as often as through treetop, so `treetop hook pre-tool-use` holds their shell commands to the same guard as Claude Code's PreToolUse hook.
It splits a Bash command into the commands it runs, following `cd`s and `sh -c`, and denies, with the guard's reason for the agent to read:

- `treehouse return` or `destroy` of a tree `treetop return` would refuse;
- `treehouse return --all` and `destroy --all`, which take every tree in the pool;
- a command `[guard] in_tree` names (see [Config](#config)), run in a tree the agent does not hold.

Anything else gets no answer, so Claude Code's own permissions decide as before; the hook never allows what they would not.
It reads words, not what a shell would run, so it is a guard rail against an agent's mistake rather than a sandbox.
Register it in `~/.claude/settings.json`:

```json
"hooks": {
  "PreToolUse": [
    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "treetop hook pre-tool-use" }] }
  ]
}
```

`treetop pick` remains, for you and any other agent, from any shell.
Each command prints only what it is asked for, so a question costs the assistant one small read rather than a crawl through every transcript.

### Scratch chats

`C` lists scratch chats: Claude Code sessions for thinking something through, tied to no tree.
The first line starts a new one, idle, and opens its chat as soon as it runs; Enter or `l` on a chat opens it again, starting it if it stopped, and `x` twice deletes it with `claude rm`; Esc or `h` closes the list.
Each line shows how old the chat is and what it last said.
They all run in one folder, `$XDG_STATE_HOME/treetop/scratch` (else `~/.local/state/treetop/scratch`), outside every repository, so they never land on a tree, never open as asks, are left out of the summary, and are the same list in every workspace.
Claude Code runs a background session only in a folder you have trusted, so the first chat you start, scratch, planning or issue, shows Claude Code's trust prompt for that folder and starts once you accept.

### New agents

Every tree is leased with `treetop` as the holder, and a tree treetop leases always gets a branch: `<git user.name>/<slug>`.
A free tree left on a detached HEAD gets its branch from the base branch's tip, fetched first, or from where it stands when that holds commits on no remote branch.
The lease also sets the branch's `gh-merge-base` to its base branch, unless it has one, so `gh pr create` with no `--base` opens the PR against it.
The compose box's branch line says it is named from the task when it starts; Down moves to that line to name it yourself, starting from the task's words, and Up comes back; a tree someone already holds keeps its branch.
Ctrl+V in the box pastes a screenshot off the clipboard as `[image 1]`, as in the box for a new issue, and the task the agent gets ends with where each image was saved, for it to read.

A branch you did not name, and the agent, are named by a small model that reads the task: `can you scan he project and cmpiel a list` shows as "Scan project for useful tools" on `<user>/scan-project-tools`, not under its first words.
It is `claude -p` on Haiku with no tools, no saved session and no user settings, given the task on its standard input, and the start never waits for it: the agent starts under the task's first words, and the answer, a few seconds later, renames the branch while nothing has been pushed from it and gives the agent its title.
treetop keeps the titles in `titles.json` under its state directory and shows them wherever it names the agent; Claude Code's own `claude agents` keeps the first words, since a running session's name cannot change.
When the model cannot answer within ten seconds, or its answer names a branch that exists or git would refuse, the task's own words stay.
A ticket's name and branch, and a branch you edited, are always kept.
A fresh tree from `N` also has a base line under it: the branch the tree is cut from, the pool's base unless you pick another.
On it, `←` and `→` step through the repository's branches, local and on origin, the pool's base first and the rest most recently committed first.
Typing there narrows them to those that start with what you type, then those that contain it, ignoring case, and `←` and `→` step through the matches; Backspace and Ctrl+U widen them again.
It only ever names a real branch: when what you type matches none, the line says so, and Enter keeps the box open until it does.
treetop leases the tree with `treehouse get --lease --base <branch>` and records the base in the tree's `treetop.json`, so its diff goes against it and the info tab says `from <branch>`.
`rename`, from Ctrl+P or the key `[keys]` gives it, renames the branch of the tree under the cursor, or names one on a detached HEAD.

The agent is `claude --bg --name <the task's first words> -- <task>`, which Claude Code's own agent view lists too; `TREETOP_NEW_AGENT` names another command, which gets the task as its last argument.
An empty task starts the agent idle and opens its chat as soon as it shows up, so its first message is typed there.

A start runs as steps, each with its own timeout: lease the tree (`treehouse get --lease --branch`), check it is a clean worktree, name the branch, write `treetop.json`, start the agent, and wait for `claude agents` to list it, since `claude --bg` exits as soon as the session is queued.
The window the box was written in follows the start as it runs: each step ticked as it ends, one it did not need marked as such, and the one under way, then its chat, once the agent runs and its tree is listed, with the keys; the row of a fresh tree is marked `◐` in [2] Trees meanwhile.
A step that fails is marked in the window with why, until Esc; Esc while it runs hides it, and the start carries on, its chat left for Enter.
The window holds no keys while a start runs, so a second start can follow the first at once.
When a step fails, the ones before it are undone in reverse: the agent stopped, the record removed, the branch deleted and the tree returned.
The row reads `failed: agent start` and the status line which step failed and why.
The start's log ends with how long each step took, such as `took 1.4s: lease 0.0s branch 0.0s record 0.0s agent 1.4s attach 0.0s`, so a slow start says which step was slow.
Up to four actions run at once, each on its own tree, so a slow one never holds up the rest.

### Messages

`m` opens the compose box to write to the agents in the marked trees, or the tree under the cursor.
A running agent gets it typed into its chat, the same `claude attach` that Enter opens, behind the screen if the chat is not open.
treetop reads the chat's screen as it goes, by the patterns the agent's plugin gives: it waits for an empty input box, pastes the text, presses Enter once the paste shows, and counts it sent once the box empties again.
A dialog on screen, or a draft already in the box, stops it rather than typing into either, and the status line says which; so does a box that never shows, or a paste or Enter that does not land within a few seconds.
An agent mid-turn queues it, as Claude Code queues anything typed while it works.
A cold agent gets it through its plugin instead, which for Claude Code is `claude --bg --resume`: the session starts again with the message as its next turn, under the same job.
Agents with no chat to type into, such as an interactive session or a bare process, are left out, and the status line says how many.

### Handoffs

An agent whose context has filled with more than its work needs can hand that work to a fresh one, in the same tree and on the same branch, rather than compacting.
`H` on its tree types a request into its chat, as `m` would, asking it to write the prompt it would want to be handed to `.treetop-handoff-<time>.md` in the tree, and to stop there.
The row is marked `◐` meanwhile, and `H` again stops waiting.
Once the agent has stopped working and you are free on the list, treetop reads the file, takes it out of the tree, and opens it in the compose box, which grows to the screen for it and shows it from the top until you type, which brings its end into view.
Read it over there, add to it, or press Ctrl+E to edit it in `$VISUAL`, else `$EDITOR`; Enter starts the new agent on it, and Esc drops it.
The new agent runs under the old one's name, and once it runs, the tree's `treetop.json` names it and the old one is stopped, so `R`, the reports and keeping the tree awake follow the new one.
The old conversation is kept: `claude attach <id>`, with the id the info tab's last action names, opens it.
A start that fails leaves the old agent working, as it was.
Only a tree treetop leased can hand off, since its `treetop.json` is what moves the tree to the new agent, and only a running background agent can be asked; a stopped one is started again with `R` first.
With `TREETOP_NEW_AGENT` set, a handoff is refused before it starts anything, since treetop cannot name a custom command's agent in the tree.
In an agent's chat, from 75% of its context the sidebar says so: `H` on [2] Trees, which Ctrl+Q drops to Normal for and gives the keys back to from there.

### What agents say

Every background agent's latest report is read from Claude Code's job files under `~/.claude/jobs` and marks its tree's row: `●` with its question under it while it needs you, `○` once it is done.
What it said, the question it waits on, else its last message in its own words, is in the info tab, and a question opens its chat (see [Asks open their chat](#asks-open-their-chat)).
Only Claude Code's own word makes an agent ask: its session `waiting`, or its job `blocked` with a question in `needs` or `needsAsk`.
A job blocked with neither is your message arriving before the agent has asked anything, and reads as working.
A blocked job stops asking once it is answered, by a prompt typed to its session, a tool call the session made after the report or a reply of its well after it, and then reads as working, or done once its session is idle.
A report belongs to the tree whose `treetop.json` names its job, or where its agent runs now, so a recycled tree never shows the last agent's words.
An agent sitting at a question dialog or permission prompt needs you too, though its report still says working, since only its chat can answer it.
Trees waiting on you come first in the list, and the cursor stays on its tree as rows move.
An agent whose process died stays on its tree as a cold agent, so Enter starts it again with its conversation, as the tree keeping it awake also does.
Finished, stopped and failed reports go after a day; working and waiting ones stay.
The assistant's own reports are left off its row, since it speaks through its chat, which `A` opens.

### Asks open their chat

An agent that asks you something, a question or a permission prompt, gets its chat opened for you with the keys, in the window, so you answer it there in full.
It waits until you are free on the list: never over a chat, one read in Normal too, the compose box, a filter, the diff, a dialog or the Issues screen.
Giving the keys back from the window, with Ctrl+Q from Normal, opens the next ask, so once you are done with other work they come to you one after another until none is left.
Each ask opens once: one you have seen, opened for you or asked while its chat was open, stays shut until that agent asks something new, and its row keeps its `●` for Enter.
A finished agent never opens, nor does a busy one whose last report still asks, nor one with no chat here, such as `claude` in a tmux pane.
A filter that hides the asking tree is cleared, so the cursor lands on it.
Opening treetop, or coming back to a workspace, opens only what is waiting there that you have not seen yet.
What you have seen is kept per workspace under `$XDG_STATE_HOME/treetop` (else `~/.local/state/treetop`), so neither a switch nor a restart opens it again.

### The info tab

The window's info tab shows the tree under the cursor in full: where it is, who holds it, its agents, ports and processes, everything its agent last said with its latest steps, its PR, and the outcome of its last action.
Only this workspace's agents open their chat.
The summary counts the trees that need you.
A question more than a day old whose session no longer runs counts nowhere, since its process ended without saying so and nothing is left to answer it.
These job files are internal to Claude Code, like its session files, so a release that changes them blanks those marks until treetop catches up.

## keel runs

[keel](https://github.com/anthonyb8/keel) records each routed task as a run: the playbook it follows, the step it is on and its stage, its goal, the issues it works on, and the decisions flagged for attention.
treetop reads them with `keel status --json` every 5 seconds, which only reads keel's files, and joins each run to the tree whose path it names.
The RUN column, the info tab's `run` line and the phone's tree screen show it; with no `keel` on PATH there is no column and nothing is asked again.
keel keeps a tree whose run is active or paused out of its own sweeps and hooks, since its steps are not done even with every change pushed.
treetop's return dialog and the phone's sheet warn of such a run, and `treetop return` and the guard hook refuse the tree to agents until `keel run stop` ends the run.

## After the agent

Once an agent is done, its tree's work still has a PR to get through: checks, review, the merge.
[4] Info's PR row follows it, from the repository's ship plugins, so treetop knows no forge, CI or gate of its own.

- **GitHub**, built in and the default, reads the PRs of each tree's branch with a `gh pr list` of its own, up to eight at once, the newest PR winning where a branch has several.
  It uses your own `gh` login, so treetop holds no token, and it only reads: it never pushes, opens, merges or reviews a PR.
  The column shows `#12 draft`, `#12 ci …` while checks run, `#12 ✗ ci`, `#12 conflicts`, `#12 changes`, `#12 review`, `#12 approved`, `#12 queued`, `#12 ✗ queue`, `#12 merged` or `#12 closed`; the info tab adds the link, the checks and the review.
  Services that report through a PR's checks are read apart from its CI, from the same call: Mergify's merge queue shows `#12 queued`, and `#12 ✗ queue` when the queue takes the PR out, which `F` sends to the agent with Mergify's reason; CodeRabbit reviewing never reads as CI still running.
  The info tab adds a line for each Mergify check, CodeRabbit's review, a branch behind or conflicting with its base, and GitHub's auto-merge.
  With no `gh`, no login or no GitHub remote, the column stays empty and the info tab says why.
- **no-mistakes**, built in and used only where `ship` names it, reads the branch's pipeline run with `no-mistakes axi status` in its tree, whoever started it: `S`, the agent, or a `git push` through the gate.
  While the run is under way the column shows its step, `nm review …`, or `nm review ⏸` when it waits at a gate; a run that failed on the commit the tree is still on shows `nm ✗ review`.
  Once the run ends, the next plugin's answer shows, so `ship = ["no-mistakes", "github"]` follows a tree from its gate to its merge.

treetop asks every minute, at once when a push lands in the repository's refs, and after `F` or `S`, but never twice within 15 seconds; a plugin it cannot reach is asked every five minutes instead.
A failed check, a review asking for changes, a gate and a failed run need you: the tree sorts to the top and the summary counts it.

`F` sends what failed to the tree's agents, as `m` sends a message: a line saying what it is, such as `CI failed on #12. Fix it and push.`, then the failing checks with the end of each failed Actions run's log, or the review's requested changes and its comments on lines, or the pipeline step's log.
A cold agent gets it through its plugin, which starts it again.

`S` starts a ship run of the tree's branch through the first of the repository's ship plugins that can, after a dialog naming the branch, the plugin and the intent, since the run pushes the branch and opens its PR.
The intent is the tree's issue, its title and text, else the task its agent was dispatched with, which `treetop.json` records as `task`.
On a tree whose run is under way, `S` opens the run in the popup instead, `no-mistakes attach` for no-mistakes, which is where a gate is answered; Ctrl+Q comes back.

A merged tree says so in the return dialog, and `/merged` filters the list to merged trees to mark and return together.
When a tree that records its issue merges, treetop follows it up in the background: it marks the issue done where its source sets `finish = true`, then reads the issues it blocks, and names each one with nothing else blocking it and nobody working on it in the status line, `END-1 merged · END-2 ready`.
Those show `ready` in the Issues screen's WORK column, where `P` picks one up.

## The PR view

`v` shows the PR of the tree under the cursor in the window's PR tab with the keys, read afresh each time, since review comments land without a push; the last read shows while the new one comes in.
It has four tabs, which `h` and `l` step through, since `1` to `4` go to the panels; `j` and `k` move between items, and `d` and `u` scroll through one too long for the screen.

- **Overview**: who wants to merge what, where its checks, review, CodeRabbit, open threads and merge stand, and its description.
- **Checks**: each check with its workflow and how long it ran, failures first and cancelled runs after them; a failed one shows the end of its log below, read for the first five failures, and Enter opens a check on GitHub.
- **Comments**: each review thread with the lines of code it is on, coloured as the diff colours them, and each comment on the whole PR, its Markdown drawn as the description's is; a resolved thread folds to one line until it is selected.
- **CodeRabbit**, on a repository CodeRabbit reviews: its comments as issues and suggestions, each with its severity, place and title, and the selected one with its text and suggested change. Its nitpicks fold into one line, which `z` (`nitpicks`) opens.

`f` (`pr_send`) sends the selected item to the tree's agents, as `m` sends a message: a failed check with its log, a thread with its code and replies, or a CodeRabbit comment as the prompt CodeRabbit writes for agents.
`F` (`pr_send_all`) on the CodeRabbit tab sends every open comment but the nitpicks at once.
`O` (`open_pr`) opens the PR in the browser, Ctrl+R (`reload`) reads it again, and Esc, `q` (`leave`) or Ctrl+Q (`to_window`) gives the keys back to the panels, the PR staying in its tab.
`[` and `]` (`prev_tab`, `next_tab`) step the window's tabs, and `w` (`workspaces`) lists the workspaces, as from a window in Normal.

It reads through the repository's first ship plugin that answers `view`: GitHub's reads `gh pr view`, the PR's review threads over GraphQL, and the failed checks' logs, with your own `gh` login, and still only reads.
CodeRabbit's comments are read from the markers it leaves in them; one it writes in a shape treetop does not know shows as a plain comment rather than going missing.

## Issues

treetop has two screens, Trees and Projects; Tab goes between them, and `treetop issues` opens straight onto Projects.
Projects, the Issues screen elsewhere in this README, opens on where the work stands, read from the repository's issue source in the config (see [Config](#config)), in two panels that `1` and `3` go between:

- **[1] Projects**: every project not completed, under its status in Linear, in Linear's order: those under way, then planned, then the backlog, so a workspace that calls them Now, Next and Later reads that way. Each says when it is due, red once late and yellow within two weeks, how many issues are left, and who leads it; what does not fit is counted at the bottom, and the cursor scrolls to it.
  It lists those you lead and those with no lead, under the Mine tab in its title; `m` (`issue_mine`) switches to All, every project, and back.
  `s` (`issue_status`) gives the project under the cursor another status, from those the workspace has, and `a` (`issue_assignee`) another lead, you first, then no lead, then the team: it changes at once, and the roadmap is read again once Linear answers.
  Beside them, on a terminal of at least 90 columns, is **[2]**, the open issues of the project under the cursor: when it is due, what is left, who has it, then those in progress, in review and to do, each with its priority when that is high or urgent, its status and who it is on.
- **[3] Sprint**, across the bottom: its issues done, in review, in progress and to do, and whether as many are done as days have gone by; then a row for each person, you first, with how many of theirs are done, the issue in progress they changed last with its status, and what stands out, such as `no change in 6 days`.

`j` and `k` move one cursor through both, and Enter, `2` or a click lists the issues of what it is on: a project's open ones, or the sprint's or a person's in any state.
On the panels, from 120 by 31, the cursor goes into **[2]**, the issues on the right, which stay as they are with the projects and the sprint still beside them, so `s`, `a`, `p`, `v`, `P` and the rest act on the issue it is on; `1`, `3` and Esc go back.
The sprint's and a person's show there too, those done folded to a heading that Enter opens.
A click on a listed issue puts the cursor on it, and a second one opens it.
Esc comes back, and `m` on [3] lists your issues.
The roadmap is read again when it is over a minute old, and at once on `r`.
A source whose plugin has no projects opens on its list instead.

The list shows your own open issues first when nothing else was picked, the most recently updated at the top.
For a source with no projects, in the panels layout, from 120 by 31, it is [1], in the columns ID, PRI, TITLE, STATUS (unless grouped by it), ASSIGNEE and WORK under the filter line, and [2] beside it goes between your issues and all open ones.
On a smaller screen the list is on its own, with the issue under the cursor below it.
The title over the list has a tab for each issue source, the one shown in the cursor's grey, then how many issues it lists, and treetop's bar shows the keys of the panel that has them.
From the list `[` and `]` (`prev_tab`, `next_tab`) show the issue source before or after, as they move between [1]'s tabs on Trees; with one source they do nothing.
Everything loads in the background, and an issue's description and comments are kept once read, so moving the cursor never waits on the network.
Each issue picked up in a tree shows it in the WORK column, with its agent's state, `4 · waiting` in the warning colour when the agent waits on you.
Enter or `→` opens the issue under the cursor on the whole screen, to scroll with j/k, Space and PgUp, g and G, or the mouse wheel; Esc or `←` goes back to the list.
On the panels it opens in the list's place, with the projects still beside it.
The keys that change an issue work the same from the list and from inside it.
An open issue lists the issues it is linked to: its parent, its sub-issues, the ones it blocks or is blocked by, related ones and duplicates, and the issues of its team its text mentions.
Tab moves between those links and the issue's images, and Enter or a click opens the one marked: an issue opens in its place, and Esc goes back along the issues opened, then to the list.
Images show in the text, read with the source's key, in the terminal's own graphics where it has them (Kitty, Ghostty, WezTerm, iTerm2, foot, through tmux with `allow-passthrough on`) and in coloured blocks anywhere else.
In the text an image takes at most a third of the issue's height, so a large screenshot shows beside the words around it.
An image opened fills the screen, as one clicked on the panels does; `←` and `→` go to the issue's other images, and `o` opens it in the browser.
The preview below the list scrolls with the mouse wheel over it, `J` and `K` a line, and `PgDn` and `PgUp` a page, so an issue can be read without opening it; the wheel over the list moves through the issues.
On the panels, which have no preview, those keys move through the list.
On the Issues screen treetop takes the mouse, so selecting text there takes Shift as you drag.
`w` (`issue_source`) switches to the next issue source, so a work and a personal workspace are one key apart, `o` (`issue_browser`) opens the issue in the browser, and `q` (`quit`) quits.

Number keys switch between views on a screen too small for the panels; on the panels they move between the panels, and the filters on `f` do what the views did.
The views are: `1` your open issues and `2` everyone's, both grouped by status as Linear groups them, `3` grouped by project, `4` grouped by status in the team's workflow order, and `5` the current cycle.
Views of your own go on `6` to `9`, in name order, from `[views]` in the config, each a line of filters: `mine`, and `assignee:`, `creator:` (a name, or `me`), `priority:` (`urgent`, `high`, `medium`, `low` or `none`), `label:`, `state:` (a status, or `any`), `project:` and `cycle:` (`current` or a number), a value with spaces in double quotes, other words searched for, and `group:project` or `group:status`:

```toml
[views]
bugs = "label:Bug group:status"
review = "mine state:\"In Review\""
filed = "creator:me priority:urgent"
```

The line above the list says what it shows: whose issues, which status, and whatever else narrows them, such as `my issues · open · label Bug · “login”`.
`/` (`filter`) searches: the list narrows as you type, by id, title, label and assignee, and once typing rests Linear is searched too, by title or issue number, so older issues show; Enter keeps the search and Esc clears it.
Tab in the search asks AI for the issues about what you typed, whatever words they use and done ones included: those it finds are listed closest first, each with a few words on why, then those that only have the words, which stay listed while it looks.
It asks `claude -p` with Sonnet, with no tools and none of your settings, given the title, status, labels and project of up to 1,000 of the team's issues, but not their descriptions; Esc goes back to the list.
`f` (`issue_filters`) opens the filters: assignee (anyone, you, nobody, or a teammate), status (open, all, or one), priority, creator (anyone, you, or a teammate), label, project, cycle, and grouping, each picked from the team's own with Enter, the list following at once; `x` clears one and `c` all of them.
In a grouped list, `z` (`issue_fold`) folds the group under the cursor to its heading and `z` or Enter on the heading opens it again, as Linear folds a status; `Z` (`issue_fold_all`) folds every group, or opens them all.
`m` (`issue_mine`) switches between yours and everyone's, `r` (`issue_reload`) reads the list and the team again, and `?` (`help`) shows these keys; on the panels it shows treetop's keys, with an Issues group for these.

`s` (`issue_status`) changes the issue's status, `l` (`issue_labels`) its labels, `a` (`issue_assignee`) its assignee, `v` (`issue_project`) its project and `p` (`issue_priority`) its priority, each from a picker that narrows as you type, `1` to `9` picking the choice so numbered at once; labels are marked and unmarked with Tab and applied together with Enter, and the assignee picker offers you first, then nobody, then everyone else.
On the panels the picker opens over [1]; the filters on `f` cover the whole screen.
The change shows on the row at once and is sent behind it; if Linear refuses it, the row goes back to what it was and the bar says why.
`x` (`issue_mark`) marks the issue under the cursor and moves down, and `X` (`issue_mark_all`) marks every issue shown, or unmarks them all.
While issues are marked, `s`, `a`, `v` and `p` set the status, assignee, project or priority of every one of them at once, sent to Linear as one batch; any it refuses go back as they were, the marks clear once it is sent, and Esc clears them without changing anything.
`c` (`issue_comment`) writes a comment on the issue: Markdown, Alt+Enter for a new line, Enter to post it under the issue's other comments; one Linear refuses opens again with its text, so nothing written is lost.
On the panels the comment box sits at the bottom of the issue's panel, under the issue it is on, and the bar says Insert with its keys.

`n` (`issue_new`) opens a form for a new issue, and `e` (`issue_edit`) the same form on the issue under the cursor.
It fills the screen: the title, the status, priority, labels, assignee and project, and the description in a box below.
On the panels it takes the list's place instead, titled with what it makes or edits, such as `New issue in ANB` or `Edit ANB-123`, its border in Insert's colour and its keys on treetop's bar, with [2] still beside it.
Tab and Shift+Tab move between the fields; on a field set from a list, Enter or typing opens its picker.
The description takes Markdown as it is typed, Enter for a new line, and Ctrl+E writes it in your editor (`$VISUAL`, else `$EDITOR`, else `vi`, or Notepad on Windows) instead.
Ctrl+S saves: a new issue needs a title and starts in the team's first open state, assigned to you; an edit sends only what changed.
Esc closes the form, and once something is written in it, asks for a second Esc first.
A new issue appears at the top of the list once Linear has it, and one Linear refuses, new or edited, opens again in the form as it was written.

A Linear source gets all of this; an issue source on another ticket plugin lists and reads through the plugin contract, and its edits say they cannot be made.

`P` (`pick_up`) picks the issue up, from the list or from inside it, in one step:

1. a fresh tree is leased on the branch the ticket system names for the ticket (Linear's `branchName`), or on that branch as it already is, here or on `origin`, when the ticket was picked up before;
2. an agent starts there, its session named for the ticket (`END-123 fix the login redirect`), its first message the ticket's id, title, text and link;
3. once it runs, the ticket is marked started and assigned to you.

The tree's `treetop.json` records the ticket, so [3] Issues shows it, the filter finds it, and `P` on a ticket already in a tree goes to that tree rather than starting a second agent.
On the trees, `I` opens the issue the tree under the cursor works on, on the whole screen, and Esc comes back to the trees.
A tree started without an issue gets one the same way: `I` on it shows the Issues list to choose from, with search and filters, and Enter records the issue in the tree's `treetop.json`, so [3] Issues shows it at once.
A step that fails undoes the ones before it, as any start does; marking the ticket started is the exception, and a failure there only shows in the info tab, since the agent is already working.
`treetop pick END-123` does the same from a shell.

The first message comes from `prompt` in the config when it is set, with `{id}`, `{title}`, `{description}`, `{url}` and `{branch}` filled in:

```toml
prompt = "Work on {id}: {title}\n\n{description}\n\n{url}"
```

## Workspaces

A workspace is a repository with a treehouse pool, shown by its main checkout.
`w`, or in the panels a click on the project's name in [2] Trees' title, opens a list of every repository treetop has been opened in, most recent first, with how many trees each holds and has free, and the one on screen marked; `/` narrows it by name; the cursor starts on the last other one, so `w` and Enter go back and forth between two.
Enter or `l` switches the whole screen to that pool, `d` takes a repository other than the one on screen off the list and leaves its files alone, Esc or `h` closes the list, and the badge at the end of the bottom bar names the workspace on screen.

treetop adds a repository to the list the first time it is opened there.
To add one from inside treetop, press `a` in the list: it lists the git repositories in your home folder and one level under it, and Enter switches to the one picked, which adds it.
treehouse needs no setup in a repository, so nothing is written there.
The list lives in `$XDG_CACHE_HOME/treetop/workspaces.json` (else `~/.cache/treetop`); a repository that has been deleted drops off it.
treetop never scans treehouse's own directories for pools, keeping to treehouse's CLI.

A switch waits while an action is running in the pool on screen.
A workspace you come back to in the same treetop is as you left it: the screen, board, panel, window tab, filter, folds and the tree under the cursor.
The chats left open in the old pool are ended, which leaves their agents running.
Each workspace has its own assistant; a stopped one is only ever taken up again in the pool it works in.

## On your phone

`treetop serve` puts treetop on your phone as an app on its home screen: every tree grouped by the base it was cut from, as [2] Trees has a board per base, though not split by status as [2] is, each card its row in [2] Trees, the mark, the task and the second line while it needs you, with its git state, ports and PR, the trees waiting on you first.
A tree's screen and chat are headed with the issue it works on, as [3] Issues has it first, and its branch's last segment, such as `END-123 fix-login`; a tree on no issue shows the segment alone.
It is a web app served by treetop itself, with nothing to install on the phone but Tailscale.
The Issues tab beside the trees is the Issues screen for your thumb: the same views and sources, who is working on each issue, status, assignee, labels, comments and new issues, and Pick up to put an agent on one.

On the server, name your Tailscale login in the config, since the server answers no one else:

```toml
[mobile]
owner = "you@example.com"   # `tailscale status --json` shows it as LoginName
port = 7777                 # the default
```

Then install it as a service, which starts it now, at every boot and again after a crash:

```sh
treetop serve --install
```

It runs in the workspace treetop would open where you run this, with the `PATH` you ran it with, since systemd's own lacks `~/.local/bin` and the commands the server starts.
A service has none of your shell's variables, so a key an issue source names in `key_env` goes in `~/.config/treetop/env` instead, as `NAME=value` lines, and treetop reads it wherever a variable is not set:

```sh
install -m 600 /dev/null ~/.config/treetop/env
echo 'LINEAR_API_KEY_WORK=lin_api_...' >> ~/.config/treetop/env
```

treetop refuses the file while anyone else can read it.
It says whether lingering is on, which the service needs to run at boot and while you are logged out; `loginctl enable-linger` turns it on.
It then shares the port with your tailnet over HTTPS, which iOS needs before it installs a web app, with the `share` the config names, `tether share` by default, and prints the address and a QR code to scan.
Where sharing fails, it says why and the server keeps running on 127.0.0.1.

The service is the systemd user unit `~/.config/systemd/user/treetop-serve.service`, which runs this binary; a unit of that name you wrote yourself is left alone, and the install stops and says so.
After installing a new treetop, `systemctl --user restart treetop-serve` picks it up without stopping your agents.
`treetop serve --uninstall` stops and removes it, and leaves the port shared until `tether unshare <port>`.
`--port N` picks another port for the service.

To run it in a terminal instead, `treetop serve` shares itself the same way and stops when you stop it.
Without tether it says sharing failed and serves on 127.0.0.1, and this shares it instead:

```sh
tailscale serve --bg --https 7777 http://127.0.0.1:7777
```

`treetop serve` listens on 127.0.0.1 only and shows the pool treetop would open where it is started, with every workspace a tap away.
It reads another workspace's pool only while the phone asks for it, and lets it go five minutes after the last ask; the one it opens on keeps reading, so its checkout keeps up.
It answers a request only when `tailscale serve` names the owner as the one asking, in `Tailscale-User-Login`; anyone else on the tailnet gets nothing.
A process on the server itself can reach the port and claim to be anyone, but those already run as you.

On the iPhone:

1. Install Tailscale, sign in to the same tailnet, and turn it on.
2. Scan the QR code `treetop serve --install` printed with the camera, which opens Safari, or open its address there, such as `https://server.your-tailnet.ts.net:7777`.
3. Tap Share, then Add to Home Screen, then Add.
4. Open treetop from its icon. It runs full screen, and a new treetop on the server reaches it the next time it opens.

Tap a tree for what the terminal's info tab says about it: its agent and what it asks or last said, its git state, the ports it serves and what serves them, its PR with its checks and a link to it, and its agent's timeline, each status line it wrote once.
Back, the button or the phone's own gesture, lands on the pool where you left it.

A port is a button wherever it shows: on a tree's card, beside the main checkout, on the tree's screen and at the top of its chat.
A tap shares it as `p` does, with the `share` the config names, and opens it; where the phone holds that window back, a link to it stays at the foot of the screen to tap instead, as does why, if it could not be shared.
Only a port one of the pool's trees is serving can be shared this way, and it stays shared until `tether unshare <port>`.

On the tree's screen, `Public link` beside a port puts it on the internet as `P` does, with the `publish` the config names, for sending to someone off the tailnet.
The link is copied as it arrives, and the foot of the screen shows it with `Share`, which opens the phone's share sheet to text or post it, and `Stop`, which takes it down with the `unpublish` the config names.
A public port's button reads `Public`, in green, and a tap opens the share sheet with its link straight away.
Only a port one of the pool's trees is serving can go public, as with sharing.

Swipe a card left and let go to park the tree, as `x` does, or swipe a parked card to bring it back; a short swipe springs back.
Park and Unpark are also at the top of the tree's screen.

Open chat, on a tree whose agent is a background Claude Code session, shows its conversation as it happens, read from the session's transcript on the server: what you sent, what Claude wrote, and each tool call folded to one line, such as `Edited src/guard.ts +12 −4` or `Ran the tests ✗`, that opens to what it printed.
Scrolled to the end it follows new messages; scrolled up, it stays put and a pill says how many came in.
While the agent works, dots at the foot of the chat say what it is doing, such as `Run the tests` or `Editing src/guard.ts`; a message that comes in eases into place, and a new reply from Claude comes up word by word, pausing a little at commas, full stops and the ends of paragraphs, with the chat gliding after it.
Claude Code writes a reply down only once it is finished, so this paces the finished reply rather than following it as it is made, for four seconds at most; what the agent did next waits for the reply before it, so a burst reads in the order it happened, and asking the phone for less motion shows each at once.
A line typed at the bottom goes to the agent as `treetop send` sends it, typed into its chat, or starting a stopped agent again with it; it shows at once as sending, and as failed with why and a retry if it could not go.
What you were typing is kept when you leave the chat.
While the agent waits on you, what it waits on sits above the box, and you answer it there.
A question with options shows them as buttons, several questions at once each under its header, and Answer sends your picks; a command it wants to run, or a file it wants to change, shows with Allow and Deny.
Typing in the box answers in your own words instead.
Allow and Deny press Enter and Esc in the agent's session, and only once its screen shows the prompt has the keys; an option, or your own words, put the prompt away with Esc and go in as a message, so an answer holds however Claude Code lays its options out.
Each answer attaches to the session only for that moment, so the chat popup on your desktop keeps its size.

New agent, at the foot of the pool, starts an agent on a task in a fresh tree cut from the base you pick, as `N` does, and opens its tree once it is going; New agent here, on a tree, starts one in that tree on its branch, as `n` does.
On a tree whose agent has stopped or died, Resume starts it again with its conversation, as `R` does.
Return… gives the tree back to the pool, as `r` does, after a sheet that names its branch and what it holds that is not pushed or committed, and warns of a keel run that holds it; its agents are stopped first.
Anything else running in the tree, such as a dev server, keeps it from the phone, and the refusal says what, since stopping it is a call to make at treetop with the return dialog's list of what would stop.
The pool refreshes every five seconds while the app is open, and when you pull down.

With the server out of reach while it is open, it shows the pool as it last saw it and says so.
It keeps no copy of itself on the phone, so every open loads the treetop the server runs now; with the server out of reach, it does not open at all.
If it has not started 8 seconds after opening, it clears anything an older treetop left on the phone and tries once more, and then says it did not start rather than showing a blank screen.

### Working on the app

The app is Svelte and TypeScript in `web/`; `npm run build` there builds it into `web/dist`, which the next `cargo build` embeds.
A treetop built without it serves a page saying so.
`npm run dev` serves it on port 5173 with live reload, passing `/api` to a `treetop serve` on 7777, so with `TREETOP_SHARED=1 npm run dev` and `tether share 5173` each save shows on the phone.
`npm run check` type-checks it, and `npm run e2e` runs its journeys in a browser at an iPhone's size against the built app, which on a server without a browser's libraries runs in Playwright's image as `web/playwright.config.ts` shows.

## Entering a tree

`t` goes to the tree under the cursor, and Enter does too on a tree whose agent has no chat to open here, or no agent at all.

Inside tmux, a tree with an agent switches to the pane that agent runs in, in whichever session it is, and never opens a new one.
The pane is the one whose process is the agent, its parent or its grandparent, so a pane an agent once used and something else uses now is never mistaken for it.
`prefix` `l` comes back to treetop.

Otherwise it opens the tree in a new window named for its branch (the part after the last `/`), or `tree N` when it has none, and treetop stays open in its own window.
When a window of the session already has a pane in that tree, it switches to it instead of opening another.

Outside tmux, treetop suspends and opens `$SHELL` in the tree; `exit` comes back.
The list does not refresh while that shell is open.
