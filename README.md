<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Lamproom/brand/main/lockups/waybill-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Lamproom/brand/main/lockups/waybill-light.svg">
    <img alt="Waybill" src="https://raw.githubusercontent.com/Lamproom/brand/main/lockups/waybill-dark.svg" height="64">
  </picture>
</p>

<p align="center">
  <img src="docs/assets/hero.svg" width="100%" alt="A dark desktop under a floating Gantry bar of frosted pills, whose Waybill dot is dim. In a terminal an agent runs waybill ask with two options for a launch discount, and the dot turns amber with a 1 beside it. A click opens the Waybill drawer out of it: three tasks wait on you, the decision first with its options as buttons, then a backup disk to swap and a foley recording, over a sparkline of the week's finished tasks. A click on the first option writes the ruling: the decision leaves the drawer, the drawer says Ruled, the lamp goes dim, and in the terminal the agent's waybill next starts that task with the ruling on it as a visit. A click outside closes the drawer.">
</p>

<p align="center">
  <b>A board for Taskwarrior on a desk where agents do the building.</b><br>
  Six views of one task list, redrawn as your sessions write to it,<br>
  a lamp in your bar that turns amber only when the work is waiting on you,<br>
  one command that holds the whole pick-up protocol for your agents,<br>
  and an Android app that carries the same board in your pocket.
</p>

<p align="center">
  <a href="https://github.com/Lamproom/waybill/releases/latest"><img src="https://img.shields.io/github/v/release/Lamproom/waybill?color=88c0d0&amp;label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/Linux%20%C2%B7%20macOS%20%C2%B7%20Windows%20%C2%B7%20Android-a3be8c" alt="Linux, macOS, Windows and Android">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-b48ead" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/assets/screens/android/now.png" width="24%" alt="Waybill on Android, Now: a room strip, one Hero next move to take the launch discount, Quick Clicks with Approve all, Send atlas, Playtest the lantern level with a fan-out rail and 2/5 checks, and running sessions.">
  <img src="docs/assets/screens/android/desk.png" width="24%" alt="Waybill on Android, the Desk: 12 tasks wait on you, 4 of them hold up 8 others, then the tasks that free the most and two decisions with their options as buttons.">
  <img src="docs/assets/screens/android/lines.png" width="24%" alt="Lines on the phone: each dependency chain drawn as a rail line running down the screen, square stops for you and round ones for agents.">
  <img src="docs/assets/screens/android/pulse.png" width="24%" alt="Pulse on the phone: tiles for finished today and this week, six weeks of finished and added tasks, and who the open work waits on.">
</p>

<!-- docs -->
<p align="center"><a href="https://lamproom.github.io/waybill/"><b>Docs</b></a>: setup, every command and every config key, on one page.</p>
<!-- /docs -->

A waybill is the paper that rides with every freight car: what it carries,
where it is bound and who handled it at each stop.
[Switchyard](https://github.com/Lamproom/switchyard) dispatches your
work, [Roundhouse](https://github.com/Lamproom/roundhouse) says whether
the machine is fit to run it, and Waybill says what each piece of work is and
who is carrying it.

## Why

My task list stopped being a to-do list in October. Agents add the cards,
start them, log a line on every visit and close them: 1,993 tasks in six
weeks, across 31 projects. My part is the playtests, the art, the accounts
and the rulings.

I was watching all of that in vit. One report, sorted by urgency. Every visit
an agent logged collapsed into a `[3]`. The long-form note sat behind a key I
bound myself, which left the list for nvim. A dependency was a column of ids,
and nothing told me that playtesting one build would start three others.
vit is a fine keyboard front end for one person's list. It was never meant to
show one person what a room full of sessions is doing.

Waybill is organized around the one split my list cares about: work an agent
can take, and work that needs **my hands**.

- **Your queue, shortest first.** 30 of my 76 open tasks wait on me, and four
  of those hold up seven others. Desk sorts my tasks by what closes behind
  them.
- **Which project can an agent take?** The Board opens on every project,
  one row and one verdict each: send an agent, your call, your hands, running, or
  waiting. Send copies the line that sets a fresh session working through
  that project's ready lane.
- **It redraws itself.** The board watches the task database and rereads it
  when a session writes, so cards move while you look at them.
- **A ruling is one click.** An agent files a decision with its options and
  the one it would take. I take the pick (or another option), on the board,
  in the bar drawer or for a whole project at once, and the ruling is written the
  way my agents already write it: a visit that starts with my name.
- **Somebody holds every started task.** `waybill next` starts a task under a
  **claim** naming the session. When that session is gone the card says so,
  and the next pick stops it.
- **Charts that answer something.** Are we finishing more than we add? Who
  is the open work waiting on? When does the work happen?
- **Nothing to memorize.** Every button prints its key, a card drags to the
  lane you mean, and `/` takes plain words: "high", "wait until friday",
  "done shipped it".
- **It goes where you go.** The Android app shows the same six views and
  the drawer, and a decision an agent files reaches your phone as a
  notification whose buttons are its options. See
  [On your phone](#on-your-phone).
- **Still plain Taskwarrior.** Every read is `task export` and every write is
  a `task` command. Waybill keeps no database, so `task` and vit work beside
  it.

## The views

<p align="center">
  <img src="docs/assets/screens/now.png" width="100%" alt="The Now view on a made-up list: a room status strip, a Hero card spotlighting the top 5-second pick, three effort cards (Quick Clicks with a 100% pick gauge, Send an Agent with freight cars for atlas, and Your Hands with a fan-out rail and 2/5 checklist bar for Playtest the lantern level), and a running sessions strip.">
</p>

<p align="center"><sub><b>Now (tab 0).</b> What should I do right now? One zero-thought Hero move on Enter, flanked by Quick Clicks, Send an Agent, and Your Hands cards so you can act by energy level without reading the whole list.</sub></p>

<p align="center">
  <img src="docs/assets/screens/pulse.png" width="100%" alt="The Pulse view on a made-up list: four tiles with sparklines for finished today, finished this week, visits and open tasks, a six-week chart of tasks finished and added per day, a ring comparing the two this week, open work split by who it waits on, a heat map of visits by weekday and hour, projects with their sparklines, and how long tasks live.">
</p>

<p align="center"><sub><b>Pulse.</b> Six weeks of what was added and finished, open work split by who it waits on, when the work happens, where it goes and how long a task lives. Hover any chart for the numbers.</sub></p>

<table>
  <tr>
    <td width="50%" valign="top"><img src="docs/assets/screens/board.png" alt="The Board view on its Projects face: a centered list of projects grouped by verdict (send an agent, take picks, running), each with a lane bar, its counts, the card it is about and a Send or Take button."><br><b>Board.</b> Where is everything right now? It opens on every project and what it needs: which ones an agent can take (Send copies the line that starts one), which have picks waiting, which need your call or your hands, and which are running. <code>p</code> swaps to the lanes: ready for agents, doing, needs you, held, done today, where a card drags to the lane you mean.</td>
    <td width="50%" valign="top"><img src="docs/assets/screens/desk.png" alt="The Desk view: the user's tasks ranked by how many others each one frees, decisions with their options as buttons, and a ring of who the open work waits on."><br><b>Desk.</b> What is waiting on me, and what does it free? My tasks ranked by how much agent work each one releases, and decisions with their options as buttons.</td>
  </tr>
  <tr>
    <td valign="top"><img src="docs/assets/screens/lines.png" alt="The Lines view: dependency chains drawn as rail lines with round and square stops."><br><b>Lines.</b> What has to happen in what order? Every dependency chain is a rail line. Round stops are for agents, square stops need you, and the travelled track is the work already done.</td>
    <td valign="top"><img src="docs/assets/screens/log.png" alt="The Log view: a week of visits by the hour above a list of visits, rulings and finished tasks."><br><b>Log.</b> What happened while I was away? Every visit, ruling and finished task, newest first, under a week of activity by the hour.</td>
  </tr>
  <tr>
    <td valign="top"><img src="docs/assets/screens/card.png" alt="A card open over the board: buttons for start, done, visit and park with their keys, what it frees, its note with a checklist and its visits."><br><b>A card.</b> Click anything to open it. Start, finish, log a visit, park it, change its priority, hand it to the agents or take it, edit the note or copy its id, each one a button with its key on it.</td>
    <td valign="top"><img src="docs/assets/screens/drawer.png" width="62%" alt="The drawer: the tasks that wait on the user, decisions first, and a sparkline of finished tasks."><br><b>The drawer.</b> A click on the bar lamp opens the short version: what waits on you, decisions you can settle on the spot, and how the week is going.</td>
  </tr>
</table>

These are screenshots of `waybill-board --demo`, a made-up studio's list you
can open without touching your own.

## On your phone

Waybill for Android is the board for when you are away from the desk. It
shows the same six views with the same cards in the same order and the
same colors, because it decides nothing itself: `waybill serve` on the desk
sends it what the board would draw, and it sends back the words the board's
`/` line reads. A lane rule, a button or a `/` word added to the desk works
on the phone as soon as the desk runs the new build, with no change to the
app.

<table>
  <tr>
    <td width="33%" valign="top"><img src="docs/assets/screens/android/now.png" alt="Now on a phone: a room strip, the top Hero pick with Take and Skip, Quick Clicks, Send atlas, Playtest the lantern level with a fan-out rail and checklist bar, and running sessions."><br><b>Now</b> is home: one Hero move, Quick Clicks with Approve all, Send an idle project, and your top unblocked hands task.</td>
    <td width="33%" valign="top"><img src="docs/assets/screens/android/desk.png" alt="The Desk on a phone: the headline, the projects with their verdicts and Send buttons, then the tasks that free the most with bars."><br><b>Desk</b>: which project an agent can take (Send copies the go line), what waits on you, and what each of those frees. A decision's options are one tap each.</td>
    <td width="33%" valign="top"><img src="docs/assets/screens/android/board.png" alt="The Board on a phone: a strip of lanes with their counts and the Doing lane's cards, each naming who holds it."><br><b>Board</b>, one lane at a time. Swipe a card right to finish it, left to start or stop it.</td>
  </tr>
  <tr>
    <td valign="top"><img src="docs/assets/screens/android/lines.png" alt="Lines on a phone, running top to bottom."><br><b>Lines</b> run down the screen, so a long line scrolls instead of shrinking.</td>
    <td valign="top"><img src="docs/assets/screens/android/log.png" alt="The Log on a phone: a week of visits by the hour with the newest hours in amber, then the day's visits, rulings and finished tasks."><br><b>Log</b> counts what came in since you last looked.</td>
    <td valign="top"><img src="docs/assets/screens/android/pulse.png" alt="Pulse on a phone: tiles, the six-week chart, the ring of who the work waits on and when the work happens."><br><b>Pulse</b>, stacked: the same numbers the board charts.</td>
  </tr>
</table>

Outside the app:

- **Decisions as notifications.** A new decision shows up with up to three
  of its options as buttons, or two and a reply in your own words. A tap
  writes the ruling, signed with your name, just as a click on the board
  does. An alarm comes first, in red.
- **The drawer as a widget.** The lamp, the headline, the top of your
  queue and the day's count, on the home screen, with the time the desk last
  answered. When the desk can't be reached the lamp goes out and it says so.
- **The lamp as a tile.** A Quick Settings tile lit while something waits
  on you.

The phone looks at the desk every 15 minutes for the widget, the tile and
notifications (Android's shortest period), and follows it live while the
app is open.

### Setting it up

On the desk, start the server and pair the phone:

```sh
systemctl --user enable --now waybill-serve   # or leave `waybill serve` running
waybill pair       # prints a QR code: scan it with the phone's camera
```

Install the APK from the [latest release](https://github.com/Lamproom/waybill/releases/latest),
or build it with `./gradlew assembleRelease` in `android/`. It needs Android
10 or newer. The service comes with the package; from a source build, copy
`packaging/waybill-serve.service` to `~/.config/systemd/user` first.

The phone has to reach the desk: the same Wi-Fi, or a VPN to your home
network. Without a certificate `waybill serve` speaks plain HTTP, which
anyone on that network can read; set `serve.cert` and `serve.key` (a LAN
DNS name with a Let's Encrypt certificate works) and it speaks HTTPS.
`waybill doctor` says whether a phone is paired and whether the
certificate loads, and `waybill pair --new` unpairs the old phone.

These screenshots are drawn by `./gradlew recordRoborazziDebug` from the
same made-up list as `waybill-board --demo`.

## Install

**On Arch**, add [Lamproom/pkgbuilds](https://github.com/Lamproom/pkgbuilds#install) to your paru config once, then:

```sh
paru -Sy --pkgbuilds && paru -S lamproom-waybill-bin
waybill doctor
```

Each [release](https://github.com/Lamproom/waybill/releases/latest) has
the two binaries for Linux (they need GTK 4.12 or newer, gtk4-layer-shell and
Taskwarrior 3). To build them yourself you also need Rust:

```sh
git clone https://github.com/Lamproom/waybill && cd waybill
cargo build --release
sudo install -Dm755 target/release/waybill target/release/waybill-board -t /usr/local/bin
sudo install -Dm644 packaging/io.github.nathanielinman.Waybill.desktop -t /usr/local/share/applications
sudo install -Dm644 docs/assets/mark.svg /usr/local/share/icons/hicolor/scalable/apps/lamproom-waybill.svg
waybill doctor
```

The bar, launchers and systemd all look in `/usr/local/bin`, which they often
don't do for `~/.local/bin`.

Waybill keeps a task's marker in a `ref` field and a dropped task's reason
in `resolution` and `dupof`, so the taskrc needs:

```ini
uda.ref.type=string
uda.ref.label=Ref
uda.resolution.type=string
uda.dupof.type=string
```

`waybill doctor` checks those, Taskwarrior 3 and its data location, the
config, the notes folder, the bar, GTK 4 and gtk4-layer-shell, and
the launcher entry (that a launcher can find the board), and exits 1 when
something is broken.

Then `waybill-board`, or `waybill-board --demo` to look around first.

### Windows and macOS

The `waybill` command builds and runs on Windows and macOS: every command
agents use (`next`, `start`, `visit`, `done`, `drop`, `ask`, `lint`, `show`
and the rest), claims and `waybill serve` for the phone. It needs
Taskwarrior 3 as `task` on the `PATH` (or `task.command` in the config).
`cargo build --release -p waybill` builds just the command.

| Piece | Linux | Windows | macOS |
|---|---|---|---|
| `waybill` CLI and agent protocol | yes | yes | yes |
| Claims (who holds a task) | `/proc` | Toolhelp and process times | `proc_pidinfo` |
| `waybill serve` (the phone) | yes | yes | yes |
| Board window (`waybill-board`) | GTK 4 | not yet | not yet |
| Desk drawer (`waybill toggle`) | layer-shell | not yet | not yet |
| Bar lamp (`waybill bar`) | Gantry, waybar | no bar to sit in | no bar to sit in |

The board and the drawer are GTK 4 and layer-shell pieces of a Linux
desktop, so `waybill-board` says so and exits, `waybill toggle` says the
drawer is not here, and `waybill doctor` reports the desktop as not on this
platform. The config lives in `%APPDATA%\waybill` on Windows and
`~/.config/waybill` on macOS.

## Doing things on the board

Open a card and the pane shows what you can do, each button with its key:

| Key | Does |
|---|---|
| `s` | Start it, or stop it |
| `d` | Finish it, with an optional closing line |
| `x` | Drop it: `w` won't do, `i` invalid, `u` duplicate of another card |
| `v` | Log a visit |
| `w` | Park it until a date, or bring it back |
| `h` `m` `l` | Set the priority |
| `t` | Take it (it needs your hands), or hand it to the agents |
| `e` | Edit the note |
| `y` | Copy its short uuid, to name the task to an agent |
| Enter | On a decision: take the agent's pick (on a button, press it) |
| `k` | On a card whose agent went ahead on a fork: keep its picks |
| `a` `b` `c` | On a decision: choose another option. `o` writes your own ruling |

On **Now** (tab `0`) with no card open, `Enter` runs the spotlighted Hero move,
`a` approves waiting picks and heads-ups, `g` copies the go line of the top
idle project, and `s` starts the top unblocked hands task. External read-only
feeds (pending Signal Box grant touches, unread GitHub notifications from
Switchyard's `gh-inbox` probe, and optional `[feeds.custom]` entries) appear
as ephemeral cards ranked by unblocks per minute without entering Taskwarrior.
`waybill queue [--demo] [--json]` prints the same ranked queue on the command line. On the Board with no
card open, `p` swaps between the projects and the lanes, and `g` copies the go
line of the first project to send. `0` opens Now, `1` to `5` change the other
views, and `Tab` and `Shift+Tab` step through all six (from a field too, as in
every drawer of the suite); `n`
starts a new task and `/` goes to the line
at the bottom. Type there to find a card, or with a card open say what to do:
`high`, `mine`, `hand to agent`, `wait until friday`,
`visit tried it, feels slow`, `done shipped in a1b2c3d`,
`won't do: plans changed`, `duplicate of 1a2b3c4d`.

### Done, or dropped

Not every card you close was work. **Drop** closes one without doing it and
says why: **won't do** (real, but you chose not to), **invalid** (already
fixed, can't reproduce, filed by mistake) or **duplicate** (another card
covers it, and the dropped one links to it). Each has its own color and
mark, `⊘` `✕` `⧉`, and a dropped card is dashed with its title struck
through, so a glance at Done today tells shipping from tidying.

The charts count only finished work as finished. Flow hangs the drops
below its line by reason, cycle time draws them as outlines beside the
finished bars, and each project shows its share dropped. The Log can show
one outcome at a time. A card closed as done that turns out not to have
been work can still be dropped from its pane; it keeps the day it closed.

`Esc` closes the innermost thing open: it leaves the line, a note you are
editing or the new-task form first, then closes the card, and with nothing
open closes the board (right-click the lamp to bring it back). The letters
never act with Ctrl, Alt or Super held, and holding one acts once.

What you write is signed. A visit typed on the board is logged as
"Nate: ...", the same way an agent records something you told it.

## For agents

```sh
waybill next --project detour-33   # clear abandoned starts, pick, start, claim
waybill visit 551e6a8e "handshake done; clock sync next (a1b2c3d)"
waybill done  551e6a8e "built in baab3e7"      # prints what that freed
waybill drop  7d2210c4 --invalid "already fixed in 51c83b0"
```

`waybill next` is the pick-up protocol in one command. It stops starts whose
session is gone, lists the ones that have run for over 12 hours, picks the
most urgent task that is ready (not yours, not a decision, not held, not
started, not parked), starts it and leaves a claim. What it prints is the
brief: the uuid, the note's path, the marker, the visits so far, what the
task frees. Add `--json` to any of these for JSON. A flag a command does not
know is refused before anything changes; text that starts with `--` goes
after a bare `--`.

```sh
waybill ask --project etb --pick "Keep 4 s" --why "every class was balanced on it" \
  --option "Lower it to 2 s" --context "The MUD waits 4 s between basic attacks." \
  -- "Settle the global cooldown"
```

`waybill glance` prints every project's verdict, and `waybill go PROJECT`
prints the line Send copies, so `claude "$(waybill go waybill)"` starts a
session that works the project's ready lane until it runs dry.

When a fork is cheap to undo the agent doesn't wait:
`waybill ask ID --proceed --pick ... -- "question"` notes the fork on the
task it is working and it keeps going. Those land under "Picks to look over"
on the Desk, where you keep them or overturn one, which files a task to redo
the work your way. One you never look at settles itself after three days.

`waybill ask` files a decision for you with its options and the one the
agent would take. That pick shows first on every screen, Enter takes it
in the card, and one click on the roster takes every pick in a project. A
choice that needs your judgment goes in as `--open --why "..."` instead. `waybill add` adds a
task with its note in one command, `waybill find` searches titles, visits and
notes before you add, `waybill edit` changes a task's priority, tags, project,
title or ref, `waybill note` prints, replaces or adds to a task's note,
`waybill show` prints a task in full,
`waybill drop` closes a task that was not done (`--wont`, `--invalid` or
`--dup-of ID`; it frees what waited on it and leaves each a visit saying
why), `waybill lint` lists open tasks that break the house rules (a title
over 50 characters, an unknown tag, no project) and recent closes whose
closing line reads like a drop, and `waybill --help` has the rest.
`add` and `ask` refuse a new task that lint would flag, so a bad card never
reaches the list; `--force` files it anyway.

A task is named by its uuid or the first 8 characters of it. Waybill never
uses Taskwarrior's numbers, which change whenever a task closes.

## The bar

[Gantry](https://github.com/Lamproom/gantry) shows Waybill's lamp on its own
once Waybill is installed. On waybar, add the module:

```jsonc
"custom/waybill": {
  "exec": "waybill bar",
  "restart-interval": 5,
  "return-type": "json",
  "on-click": "waybill toggle",
  "on-click-right": "waybill-board",
  "tooltip": true
}
```

The lamp is amber when a task of yours holds other work up or a decision is
open, and shows how many. It turns red while a task tagged `alarm` is open:
something broke and should be looked at first, like a nightly job that
failed, or while Waybill can't read the list or its own config. Otherwise it
is calm, and dim. A task you parked stays quiet until its date.

A click opens the drawer at the icon; a right-click opens the board. In the
drawer the arrows walk the cards, Enter opens one, and `1` to `3` settle a
decision. `waybill show`, `waybill hide` and `waybill toggle --center` are
there for a key binding. The waybar module's class is `calm`,
`needs-you`, `alarm` or `error`:

```css
#custom-waybill.calm { color: #616e88; }
#custom-waybill.needs-you { color: #ebcb8b; }
#custom-waybill.alarm { color: #bf616a; }
#custom-waybill.error { color: #bf616a; }
```

## A board that lives on a workspace

Out of the box the board is an ordinary window: start it when you want it,
close it when you are done. It can also be the thing that is always open on
one workspace, the way a terminal list used to be. That is a choice for your
compositor's config, and Waybill is built to be used that way:

- **One board.** A second `waybill-board` does not open a second window. It
  hands itself to the one already running, which comes forward. So the bar
  lamp's right-click, the drawer's "Open the board" and a click on a drawer
  row all land on the board you already have, on the card you clicked,
  whatever workspace it lives on.
- **A stable class.** The window's app id is
  `io.github.nathanielinman.Waybill`, for window rules.
- **Fullscreen, if you want it.** `waybill-board --fullscreen`, or
  `fullscreen = true` under `[board]`, covers the bar. Without it the window
  fills whatever the compositor gives it.

On Hyprland, for a board that is always on workspace 6:

```ini
exec-once = [workspace 6 silent] waybill-board
windowrule = workspace 6, class:io.github.nathanielinman.Waybill
```

On Niri, the same in `config.kdl`:

```kdl
spawn-at-startup "waybill-board"
window-rule {
    match app-id="^io\\.github\\.nathanielinman\\.Waybill$"
    open-on-workspace "tasks"
}
```

(`workspace "tasks"` has to be declared there too.) Coming forward across
workspaces is asked of the compositor (Hyprland, sway and Niri today); elsewhere the board asks for attention and stays where it is.

## Config

`~/.config/waybill/config.toml`. Every key is optional
([`packaging/examples/config.toml`](packaging/examples/config.toml) has them
all with their defaults). The one worth setting is the tag that marks a task
as yours:

```toml
[tags]
hands = ["nate"]        # these tasks need my hands; agents leave them
decision = "decision"   # blocked on a choice of mine
alarm = "alarm"         # something broke: the lamp goes red, the card too
```

A task with a `hands` tag or the `decision` tag lands in **Needs you**. A
visit that opens with the first hands tag ("Nate: full game $5") is a
**ruling**, and the log marks it.

Notes are `<uuid>.md` files in `notes/` under Taskwarrior's `data.location`;
set `notes.dir` if yours live elsewhere. A decision's options are the bullets
under an `## Options` heading in its note. The board and the drawer wear
the look every drawer in the suite shares; `~/.config/bar-anchor/style.css`
restyles all of the drawers at once, and `~/.config/waybill/style.css`
Waybill alone. An edit to either shows at once, without a restart.
`theme.font` sets the font.

[`docs/design.md`](docs/design.md) is the spec.
