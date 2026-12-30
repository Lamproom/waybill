# Waybill design

Waybill is a board for a Taskwarrior list that agents write and a person
steers. It reads the list through `task export`, sorts it by who each task is
waiting on, and draws it six ways in a GTK4 window that rereads the list
whenever the database changes.

This document is the reference for how it works and why. The README is the
tour; this is the spec.

## Goals

1. **Show who the work waits on.** Every open task is waiting on an agent,
   on the user, on another task or on a date. That split is the layout.
2. **Rank the user's queue by what it frees.** The first thing on the desk
   is the task whose closing starts the most other work.
3. **Stay current without being asked.** A change to the database shows up
   on the board within about a second.
4. **Make the record readable.** Visits, rulings, commits and notes are
   shown as history and prose, not as counts.
5. **Draw the numbers.** Flow, open work, working hours and lifetimes are
   charts you can hover, not reports you run.
6. **Ask nothing of memory.** Everything is reachable with the pointer, and
   every key is printed where it applies.
7. **Leave Taskwarrior in charge.** Waybill keeps no database of its own:
   it reads through `task export` and writes through `task` commands.
8. **Hold the protocol for the agents.** Picking up, logging and finishing a
   task are single commands with JSON out, so the rules live in one binary
   instead of in every session's instructions.

## Non-goals

- **Not a Taskwarrior replacement.** `task` owns the data, urgency, sync and
  hooks.
- **Not a team tracker.** One person, their machine, their agents.
- **Not a terminal UI.** It is a window, drawn with GTK and cairo.

## Vocabulary

| Term | Meaning |
|---|---|
| Card | One task as the board shows it. |
| Lane | Where an open card stands: ready, doing, yours, held or parked. Closed cards are done (today) or past (this week). |
| Outcome | How a closed card ended: done, or dropped as won't do, invalid or duplicate. A drop with no reason recorded is plain dropped. |
| Drop | Closing a task without doing it: Taskwarrior's delete, with a `resolution` saying why. |
| Hands tag | A tag that means the task needs a person: `tags.hands` in the config. |
| Yours | A task with a hands tag or the decision tag. |
| Visit | An annotation: one line an agent or the user logged while working the task. |
| Ruling | A visit that opens with the user's name ("Nate: ..."): a decision, recorded. |
| Frees | The open tasks that cannot start until this one closes, however far down the chain. |
| Line | A group of tasks tied together by `depends`, drawn as a rail line. |
| Stop | One task on a line. |
| Note | The task's long-form Markdown file, `<uuid>.md`. |
| Snapshot | Everything the views draw, built in one pass from one export. |
| Verdict | What a project needs, as the roster says it: running, send, your call, your hands or waiting. |
| Roster | Every project with an open card, by its verdict. |
| Go line | The words that set a fresh session to work through one project's ready lane. |

## Architecture

```mermaid
flowchart LR
  T["task export<br/>(Taskwarrior 3)"] --> C["waybill-core<br/>model, lines, pulse"]
  N["notes/&lt;uuid&gt;.md"] --> C
  C -- "Snapshot" --> B["waybill-board<br/>GTK4 window"]
  C -- "Snapshot as JSON" --> L["waybill CLI<br/>next, visit, done, bar"]
  L -- "task start, annotate, done" --> T
  B -- "task commands" --> T
  L <-- "claims" --> R["runtime dir"]
  W["file watch on<br/>data.location"] -. "reread" .-> B
```

Three crates, and one shared with the sibling apps:

- **`waybill-core`**: pure functions from exported tasks to a `Snapshot`.
  No UI and no clock of its own: callers pass `now` and a `Zone`, which is
  what makes it testable and lets the demo and screenshots be exact.
- **`waybill`**: the CLI and the waybar module.
- **`waybill-board`**: the window, and with `--drawer` the Desk drawer.
- **`bar-anchor`**: where the bar icon is, for the drawer, from the
  shared [bar-anchor](https://github.com/Lamproom/bar-anchor) crate.

There is no daemon to ask. The board reads the list itself on a worker
thread, claims are files that anyone can judge, and what stays running only
reads: `waybill bar`, which waybar keeps alive, the drawer once it has been
opened, and `waybill serve` when there is a phone. A change goes straight to
`task` from whichever of them made it, under the write lock (below).

### Reading the list

One command reads everything:

```
task rc.verbose=nothing rc.gc=off rc.confirmation=off rc.json.array=on \
     rc.exit.on.missing.db=on export
```

`rc.gc=off` matters: without it a report can renumber task ids as a side
effect, and looking at the list would change it. Waybill addresses tasks by
uuid and never by id.

`rc.exit.on.missing.db=on` matters as much: Taskwarrior otherwise makes an
empty database wherever it finds none, so a disk that is not mounted or a
folder that moved would read as an empty list with a calm lamp, and the next
task would go in it. A read says there is no list instead (`load::NoList`),
and so does anything said about a card that is still on a screen. The first
task added makes one, and nothing else does. A config that did not load runs
no `task` command at all.

`task.command` may carry arguments (`task rc:~/work.taskrc`). On a fresh
machine with no `TASKRC`, no `rc:` override in `task.command`, and neither
`$XDG_CONFIG_HOME/task/taskrc` nor `~/.taskrc` present, Waybill creates a
minimal default taskrc (at `~/.config/task/taskrc`, or `~/.taskrc` on Windows)
pointing `data.location` at `$TASKDATA` or `$XDG_DATA_HOME/task` and defining
`ref`, `resolution`, and `dupof`, because Taskwarrior 3.6 refuses to create
one when run with `rc.confirmation=off`. It makes the empty list with it. The notes folder is `notes/` under
`task _get rc.data.location` unless `notes.dir` names another. Only the names
of the note files are read up front; a note's text is read when its card is
opened.

A failed read becomes a snapshot with `error` set, and the board shows the
reason in a banner over whatever it drew last. A control character in the
export (Taskwarrior writes them unescaped, which JSON forbids) reads as a
space rather than failing the whole list.

### Staying current

The board, the drawer, `waybill bar` and `waybill serve` each watch
`data.location`, the notes folder, the claims and the config. A change wakes
the reader, which waits 350 ms for the burst to finish and reads once. A
write that lands while a read is running is heard too, and read next.

Some things change with no write. A snapshot knows when it goes out of date
by the clock alone (`Snapshot::outdated`): at midnight, when the next parked
task comes due (`next_due`), and a minute after a read that failed, so one
bad read never sticks. A read that fails after that date forgets it, or it
would be read again without a pause. Each reader checks that at least once a minute, which
also bounds how late it is after the machine slept. A `data.location` that
could not be found is asked for again at each read, and a config that changes
is taken up without a restart. Elapsed times ("held 12 min") are counted in
place, without a reread. A read of `task` that takes over 30 seconds is
stopped and counts as failed; a write is never cut short.

Reading the database touches its files: the shared-memory index (`-shm`)
every time, and an empty journal. Those never count as a change
(`load::reader_file`, for the board, the bar and `serve` alike), and neither
does closing any of the database's files, or two readers would wake each
other forever on an idle list. The files are watched before the first read,
so a write during it is not missed. So is the taskrc, which says where the
list is (`load::Folders`): when it or the config changes, or a read has
failed, the folders are looked up and watched anew. Some moves nothing
announces: the folder is a link that now points elsewhere, a disk was mounted
over it, or a file the taskrc includes names another. Each reader looks for
those once a minute (the folder's device and inode, and each settings file's
time and size) and asks Taskwarrior again only when one has changed. The
drawer reads every
minute only while it is open (bar-anchor's `Drawer::every`); closed, it notes
that the list changed and reads when it next opens.

Views that are not on screen are marked stale and redrawn when they are
next shown, the Board's hidden face included. A reread that found nothing new
redraws nothing until the minute turns, a card in a lane keeps its widget
while it says the same, and the open card is drawn again only when it, its
note or a card it names has changed, so text selected in it stays selected.
A redraw keeps each list's scroll, sideways too, and puts the keyboard back on
the row or button it was on before another key can arrive (`ui::Place`). A
button is that one only while it would still do the same, and one that rules
only while it is about the same question or picks (`ui::asked`). When it is
gone the keyboard is on nothing, and an Enter then only puts it back on the
page: the key meant for that button must not do what Enter does elsewhere. A
click on a button leaves the keyboard where it was, a click on a tab included,
and another view starts with it on the page. From there an arrow goes to the
first thing in the view. What pulses does so only while it is on screen, on
one timer about eight times a second (`ui::pulse`), so a started task does not
hold the window at the display's frame rate.

## The model

### Lanes

An open task (pending, or Taskwarrior 2's `waiting`) goes to the first lane
that fits:

| Lane | Rule |
|---|---|
| Doing | It has a `start`. |
| Parked | Its `wait` date is in the future. |
| Yours | It has a hands tag or the decision tag. |
| Held | One of its `depends` is still open. |
| Ready | None of the above: an agent can pick it up. |

A closed task, finished or dropped, is **done** if it closed since local
midnight and **past** if it closed in the last seven days. Past cards are
not on the board; they exist so the log and the card pane can open them.
Older closed tasks have no card.

### Outcomes

Every closed card has an **outcome**, read from Taskwarrior:

| Outcome | Taskwarrior | Means |
|---|---|---|
| Done | `status:completed` | Finished. Only this counts as finished work. |
| Won't do | `status:deleted resolution:wont` | Real, and the user chose not to do it. |
| Invalid | `status:deleted resolution:invalid` | Wrong from the start: already done, can't be reproduced, filed by mistake. |
| Duplicate | `status:deleted resolution:duplicate dupof:<uuid>` | Another task covers it. |
| Dropped | `status:deleted`, no reason | Deleted by hand, or before outcomes existed. |

Each one has a color (done the running color, won't do blue, invalid
orange, duplicate teal, a plain drop dim) and a mark (`●` `⊘` `✕` `⧉` `?`),
so the outcomes read apart without color too. A dropped card is drawn
dashed, its title struck through in its reason's color, with its closing
line under it.

`resolution` and `dupof` are UDAs: the taskrc needs
`uda.resolution.type=string` and `uda.dupof.type=string`. Without them
Taskwarrior would read `resolution:wont` as a new title, so a drop refuses
to run until they are there, and `waybill doctor` checks for them.

A card of yours that is also blocked stays in Yours, with `blocked` set, so
the desk shows everything that will need the user and says which of it
cannot start yet.

Lane order: Doing by start time; Done by finish time, newest first; Yours
by how many tasks it frees, then unblocked first, then priority, then
urgency; the others by Taskwarrior's urgency.

### The roster

Every project with an open card gets one **verdict**, the first that fits,
the way a card gets the first lane that fits (`model::glance`):

| Verdict | Rule |
|---|---|
| Take picks | It has open decisions, and every one carries the asking agent's pick. |
| Running | One of its started cards is held by a live session, a hands card included, or started with no claim since the boot. A card the user started at the board does not count: an agent can still be sent. |
| Send | It has ready cards. |
| Your call | It has an open decision with no pick. |
| Your hands | It has a hands card that nothing holds. |
| Waiting | None of the above: parked, held by other work, or the user's cards can't start yet. |

Take picks comes first because taking every pick is one click and frees
whatever the decisions held, running session or not. Send comes before
Your call and Your hands because the roster's first
question is where an agent can go; a Send row still says "+1 decision" or
"+2 of yours" when the user has something there too. Each row carries the
project's counts by lane, the card the verdict is about (the one running,
the most urgent ready card, the decision or hands card that frees the
most) and what that work frees: the union of what the ready cards free when
sending, of what the user's cards hold otherwise.

`plan::roster` orders them: Send, Take picks, Your call, Your hands,
Running, each by
what it frees, then by ready cards, then by size. Waiting projects are only
named. Every row's lane bar is drawn to one scale, the largest project's
open count.

The **go line** (`agent::go_line`) is what Send copies: "Work the
`<project>` project: run `waybill next --project <project>`, finish what it
hands you, and keep going until nothing is ready" (for cards with no project,
"Work my task list: run `waybill next`"), with the rule to file a
fork as `waybill ask --pick` and move on rather than ask in the chat. Every
brief `waybill next` and `waybill start` print repeats that rule as
`asking`.

### What a card frees

`frees` is the transitive closure of open dependents: everything that waits
on this task directly or through other open tasks. `waits_on` is the direct
open dependencies. A closed dependency holds nothing, finished or dropped.

The header lamp is red while an alarm that is not parked is open or when the
list could not be read, and amber when a task of the user's frees anything or a decision is
open.

### Lines

Open tasks joined by `depends` form groups (union-find over the edges). A
finished dependency stays on its line for 14 days, with what it waited on in
turn, so a line shows the track already travelled. One that nothing open
waits on any more is on no line, and a group with one stop is not a line.

Each stop gets:

- a **column**: the longest run of stops that must close before it;
- a **track**: the tallest child (the one with the longest run after it)
  continues its parent's track, and every other branch takes the next free
  track. The trunk therefore runs straight and branches peel off below it;
- a **state**: done, doing, next (nothing open before it), waiting or parked.

A line is named for the title prefix its stops share ("Netplay: handshake",
"Netplay: clock sync" make **Netplay**, and the prefix is dropped from the
stop names) when at least two stops and half the line share one. Otherwise
it is named for where it ends ("To: ...") or, when it fans out, where it
starts ("From: ...").

### The log

Every visit, close and add from the last seven days, newest first, capped
at 2,000 entries. A close is `done` or `dropped`, with its outcome; a
duplicate's entry carries the title of the task that covers it. Commit ids are pulled out of visit text: lowercase hex
words of 7 to 12 characters, where a word of digits only counts unless it
is longer than 8 or reads as a date (`20261118`).

### The pulse

Counted over 42 local days ending today:

- per day: finished, dropped by reason, added, visits, and the open tasks
  at the end of the day split into yours and agents' (using each task's tags
  as they are now);
- visits by weekday and hour over the last four weeks;
- per project: open, yours, started, finished this week, finished and
  dropped over the six weeks, a two-week sparkline of finished per day, and
  how many rulings took the asking agent's pick and how many took another
  option (counted from the rulings' marks, below);
- how long closed tasks lived from added to closed, in six buckets, finished
  and dropped apart;
- the share of visits that name a commit, the median hours a decision waited
  (from the asking to the ruling, however old the task it was asked about and
  however long the work it led to stays open), how the six weeks' decisions
  closed, and how many of the user's tasks hold others up.

"Finished" means done everywhere: a drop never counts as finished work. The
Flow chart draws drops as bars hanging below its base line, stacked by
reason; the cycle chart draws them as dashed outlines beside the finished
bars; each project row shows its share dropped.

Days are counted in the user's zone, daylight saving included: a task
finished at 03:00 UTC belongs to the evening before in Chicago.

## The board

A normal GTK4 application window (`io.github.nathanielinman.Waybill`), not a
layer-shell drawer: six views need room. The header has the lamp, the lane
counts, the tabs and a two-week sparkline of finished tasks. The footer says
what the current view is for and prints the keys.

| View | Key | Question |
|---|---|---|
| Now | 0 | What should I do right now? |
| Board | 1 | Where is everything right now? |
| Desk | 2 | What is waiting on me, and what does it free? |
| Lines | 3 | What has to happen in what order? |
| Log | 4 | What happened while I was away? |
| Pulse | 5 | How is the work flowing? |

Clicking a card, a desk row, a log row or a stop opens the **card pane**,
which slides over the right edge of the view so the view under it never
reflows, and marks the open card `.selected` in the view behind it. `Esc` closes it, after leaving any field in it (a note being
edited, the new-task form), and with no card open closes the board. The
keys follow the convention every drawer shares (bar-anchor's `keys`):
`Tab`/`Shift+Tab`, `0` (for Now) and `1` to `5` switch views, from a field too, `/` goes to
the line, and a card's letters never act with Ctrl, Alt or Super held or
again on a key's repeat. It shows the card's state, what it frees and
waits on (each a button to that card), the note and the visits.

The window opens on **Now** (tab 0), built by `plan::now` from the snapshot
with no extra database or metadata. A room strip counts running sessions, idle
projects ready to send, 1-click picks and heads-ups, and unblocked bottlenecks
beside a lane-mix bar. Below it sits one Hero move with `Enter` to run it and
`Next →` to skip transiently, chosen by the first matching tier:

1. **Alarm**: open task carrying the alarm tag (highest urgency).
2. **Stale session**: started non-person task whose claim is stale.
3. **Resume**: started task marked as started by the user.
4. **Quick click**: first open decision with an agent pick, else first heads-up.
5. **Send**: top idle `Send` project from the roster.
6. **Hands bottleneck**: top unblocked `Yours` card that frees other work.
7. **Open call**: first open decision with no pick.
8. **Standalone hands**: remaining unblocked `Yours` cards.

Hands suggestions always filter out blocked cards (`!c.blocked`), so Tab 0 never
suggests work that still waits on another task. When nothing matches, Now shows
an all-clear state with the live running sessions and a two-week sparkline.
Under the Hero sit three effort cards: **Quick Clicks** (`a` approves all picks
and heads-ups, with a pick-match gauge), **Send an Agent** (`g` copies the top
go line, with ready tasks drawn as freight cars and runner-up project pills),
and **Your Hands** (`s` starts the top unblocked hands task, with a mini fan-out
rail and note checkbox progress), followed by a clickable strip of running
sessions. When an alarm holds the Hero slot, crashed sessions stay visible in a
dashed stop bar directly below it and the effort cards dim.

The Board view has two faces, swapped with `p` or the switch at its top
right. It opens on **Projects**: the roster in one centered column, headed
by a color legend (`doing`, `ready`, `decision`, `hands`, `held`) and
two sentences ("13 projects have work an agent can take. 5 need your
hands.") and grouped under each verdict. A project is one row: its name,
its open cards as a bar on the roster's shared scale with the line
`plan::counts` writes under it ("6 ready · frees 9 · +1 decision"), the
card the verdict is about (a click on the row opens it), and Send or Take
when there is something to do. Waiting projects come last, dimmed.
**Lanes** is the kanban: the five lanes below. With no card open `g`
copies the go line of the first project to send.

On **Lines**, chains with four or more columns span the full width above
the two-column grid so stops never crowd, and hovering a stop shows its
details in a tooltip.

The note is laid out by `note.rs`, which reads headings, paragraphs,
bullets, `- [ ]` checkboxes, fenced code, inline code and bold. It is not a
Markdown implementation and does not try to be.

### One board, wherever it lives

The board on the real list is a single window. `waybill-board` first takes
the lock beside `$XDG_RUNTIME_DIR/waybill/board.sock` (bar-anchor's
`control`): if a board already holds it, the new process sends
`{"present": {"card": <uuid or null>}}` there and exits. The running board
opens that card, presents itself and asks the compositor to focus it
(over Hyprland, sway or niri IPC via bar-anchor), because a Wayland
window cannot bring itself forward from
another workspace. Without a compositor it knows how to ask, it only
presents itself.

This is what lets a board live permanently on one workspace: the drawer
and the bar do not need to know where it is, and never open a second one.
Where it lives and whether it starts at login belong to the compositor's
config (an autostart line and a window rule on the app id
`io.github.nathanielinman.Waybill`); Waybill has no default for either.
`--fullscreen`, or `board.fullscreen = true`, opens it fullscreen;
`--windowed` overrides the config.

`--demo`, `--snapshot`, `--shot` and `--drawer` are always their own
processes and do not hand off.

### Drawing

Everything that is drawn rather than laid out lives in `charts.rs` as a
`Canvas`: a drawing area that owns its data, grows in when its view comes on
screen (700 ms, ease-out) and knows where the pointer is, so each chart
draws its own hover state and tooltip. Charts obey GTK's "enable
animations" setting.

Chart text uses cairo's own text calls with the palette's font, so the
charts carry the same face as the widgets around them.

### Theme

The board and the drawer wear the look every drawer in the suite shares,
bar-anchor's `look`: its palette as `@ba_*` tokens and a base stylesheet for
the window, panels, tabs, tooltips, entries and scrollbars. Waybill's
`style.css` styles only its own widgets, in those tokens. `Palette` in
`waybill-core` is the same palette (`bar_anchor::palette`) for the charts,
which cannot read CSS, and for the phone; the drop reasons' hues (`blue`,
`orange`, `teal`) are Waybill's own and reach the stylesheet as `@wb_*`
tokens. It no longer follows waybar's colors or font: the font is
`theme.font`, or the shared monospace. `~/.config/bar-anchor/style.css`
(every drawer) and then `~/.config/waybill/style.css` are layered on top at
user priority; they restyle widgets but not charts, and an edit to either
applies live.

Color has fixed meanings: the accent is agents' work, amber is the user's,
green is started or finished, violet is a decision, red is high priority or
a failure. A project's color is separate: a stable pick from six hues,
shared by a dotted family (`plos.db` and `plos.origins`).

The board watches its config and takes a new `theme.font` when it changes.
It also watches `~/.config/bar-anchor/config.toml` and applies the active
suite scale (`default`, `comfort`, or `large`) live to both CSS
(`scale-comfort` / `scale-large` classes) and Cairo chart dimensions and
labels.

## Config

`~/.config/waybill/config.toml`. Unknown keys are an error. While the file
does not parse, the lamp is red and every screen says why: the defaults may
name another list, and calm would be a guess.

| Key | Default | Meaning |
|---|---|---|
| `task.command` | `"task"` | The Taskwarrior command, with any arguments. |
| `notes.dir` | `""` | Notes folder; empty means `notes/` under `data.location`. |
| `tags.hands` | `["me"]` | Tags that mean the task needs the user. |
| `tags.decision` | `"decision"` | The tag for a task blocked on a choice. |
| `tags.alarm` | `"alarm"` | The tag for something broken to look at first: the lamp turns red while one is open and not parked. |
| `tags.heads_up` | `"headsup"` | The tag on a task whose note holds a fork its agent settled itself, waiting to be looked over. |
| `lint.title` | `50` | The longest a card title may be. |
| `lint.tags` | `["research", "bug", "verify"]` | Tags allowed besides the hands and decision tags. |
| `lint.projects` | `[]` | Known projects; empty allows any. |
| `bar.format` | `"● {holding}"` | The bar module's text when something waits on the user. Fields: `{lamp}` `{holding}` `{you}` `{ready}` `{doing}` `{done}` `{dropped}` `{alarms}` `{send}` (projects with ready work and nobody on it). |
| `bar.format_calm` | `"●"` | The same, when nothing does. |
| `bar.format_alarm` | `"● {alarms}"` | The same, while an alarm is open. |
| `board.fullscreen` | `false` | Open the window fullscreen. |
| `theme.font` | the drawers' monospace | Font family for the window, the drawer and the charts. |
| `serve.listen` | `"0.0.0.0:8446"` | Where `waybill serve` listens. |
| `serve.url` | `""` | The address the phone uses; empty means this machine's LAN address and the port. |
| `serve.cert`, `serve.key` | `""` | A PEM certificate and key: with them the server speaks HTTPS. |

`WAYBILL_CONFIG_DIR` moves the config folder, `WAYBILL_RUNTIME_DIR` the
claims and the drawer's socket, and `WAYBILL_STATE_DIR` what outlives a
reboot (`state/` in the runtime folder when only that one is set).
The config folder is `$XDG_CONFIG_HOME/waybill` (`~/.config/waybill`) on
Linux and macOS and `%APPDATA%\waybill` on Windows.

## Changing the list

Every change is a `task` command, built in `act.rs`: `start`, `stop`, `done`,
`annotate`, `modify`, `add`, and for a drop `modify resolution:<why>
dupof:<uuid>` followed by `delete`. Taskwarrior stays in charge of urgency, hooks
and its sync format, and `task` and vit see exactly what Waybill did.

A change reads the list, decides and writes under the **write lock**
(`act::lock`, an exclusive lock on `write.lock` in the runtime directory), so
two sessions cannot pick up one task or write over each other's lines. It
waits up to 30 seconds for the one before it. `task` itself does not take the
lock, so a pick-up still tries the next card when one will not start.

These rules keep a write from touching more than it should:

- **A config that did not load writes nothing**, and reads nothing: its
  defaults may name another list. `waybill serve` does not start, and keeps
  the config it had when one breaks while it runs.
- A task is named by its **full uuid**, checked for shape before the command
  runs. A number or a filter in that position could match many tasks.
- **A closed card stays closed.** Start, stop, park, priority, hands and a
  ruling act on an open card as it stands now, not as the screen last showed
  it, and `start` filters on the open statuses because Taskwarrior would
  reopen a finished one. A ruling also needs a decision still waiting.
- Text (a visit, a title) goes after `--`, so nothing in it is read as an
  attribute, as one line with control characters taken out. Taskwarrior
  decodes backslashes, `U+` codes and outer quotes there, each only
  sometimes, so such text goes in with stand-ins and is then set word for
  word through `task import`.
- Each attribute change is one checked argument: a priority is `H`, `M`, `L`
  or empty, a tag is letters, digits and underscores and starts with a
  letter, a project or marker is one word that is not the name of one of
  Taskwarrior's fields (`project:status` would file it under "pending"), and
  a date to park until is later than now.
- A field the taskrc does not define is refused (`ref`, `resolution`,
  `dupof`): Taskwarrior would write it over the title.

The command line takes the first 8 characters of a uuid and resolves them
against the snapshot; an ambiguous or unknown prefix is an error.

What the user writes on the board is signed with their name ("Nate: ..."),
which is how agents already record what the user told them, so both read the
same in the log.

## Claims

`waybill next` and `waybill start` leave a **claim**: a JSON file in
`$XDG_RUNTIME_DIR/waybill/claims/<uuid>.json` naming who holds the task. A
task the user started at a screen has its claim in
`$XDG_STATE_HOME/waybill/claims` (`~/.local/state`, or
`%LOCALAPPDATA%\waybill` on Windows) instead, which a reboot leaves alone.

| Field | Meaning |
|---|---|
| `pid`, `born` | The session's process and its start time, so a reused pid is not mistaken for it. Linux reads `/proc/<pid>/stat`, macOS `proc_pidinfo`, Windows a Toolhelp snapshot and the process times (`process.rs`). |
| `who` | "claude in waybill (main)": the command, the folder and the branch. |
| `session` | `WAYBILL_SESSION`, else `T3CODE_THREAD_ID`, `CLAUDE_CODE_SESSION_ID` or `CLAUDE_SESSION_ID`. |
| `since`, `touched` | When it was taken and last used. |
| `ns` | The pid namespace `pid` counts in (Linux). |
| `person` | The user started it themselves, at a screen. |

The session's process is the nearest agent above the `waybill` command
(`claude`, `codex` and the like), else the nearest ancestor that is not a
shell or a wrapper (`bash`, `env`, `timeout`, `bwrap`, `lowprio` and the
like; on Windows also `cmd`, `powershell`, `pwsh` and `conhost`). A
service manager (`systemd`, `init`, `launchd`) ends the search: it outlives
every session it starts, so a chain that reaches one unnamed has no process,
and its claim is judged by its last touch. The branch is read from
`.git/HEAD`, following a worktree's `.git` file.

On Windows the claims live in `%LOCALAPPDATA%\waybill\run\claims`, which a
reboot does not empty; a claim there is judged by its process, which a
reboot ends anyway, and the boot time comes from the uptime.

A started card is one of three things:

| State | When |
|---|---|
| **Held** | Its claim's process is alive (same pid, same start time, and not a zombie), or the user started it at a screen, which holds until they stop it. A claim whose process cannot be looked up (none was found, or it is in another pid namespace) is alive for 12 hours after its last touch. |
| **Unclaimed** | It has no claim and was started since the machine booted: started by hand, or by a session that does not use Waybill. |
| **Stale** | Its claim is dead, or it has no claim and was started before the boot. |

A claim taken before the card's current start was for an earlier one and
says nothing about it.

The runtime directory is emptied by a reboot, so no agent's claim outlives
the machine's session, and nothing an agent started before the boot can still
be running. The user's own claims do outlive it: their work was never a
process. `waybill visit` touches the claim; `done` and `stop` remove it. When
a session is resumed it is a new process under the same session id, and its
next command moves the claim to that process, if the old one is gone.

## The agent protocol

`agent.rs` holds the protocol as functions; the command line prints what
they return.

**`next`**, in order:

1. Every stale start that is not the user's is stopped and annotated
   ("stopped: the session that started it is gone (...); check its repo for
   leftover work before resuming"), and its claim removed. They come back as
   `cleared`. The user's own starts are never stopped for them, and neither
   is one this same session took before it was restarted: its claim moves to
   the new process.
2. Started tasks with no visit and no start in the last 12 hours come back
   as `long_running`, untouched: a long session can still own one.
3. The pick is the first card of the Ready lane (highest urgency) that
   starts, within `--project` when given. A family name matches every project under it
   (`plos` matches `plos.db`).
4. Heads-ups that waited `SETTLE_DAYS` (3) with nobody looking are
   settled as kept: each gets "Settled <date>: nobody overturned it." in
   the note and a visit, its card loses the tag once nothing waits, and
   they come back as `settled`.
5. It is started and claimed, and returned as a **brief**: uuid, title,
   project, priority, tags, marker, the note's path and whether it exists,
   the visits, what it frees and waits on, who holds it, and the asking
   rule.

A task that was just cleared is not picked in the same call: somebody should
look at its repo first.

`--peek` says what it would do ("Would stop an abandoned start") and changes
nothing.

**`start`** claims a named task. One a live session holds is refused unless
`--take` is given, which logs "taken over by another session".
**`visit`** annotates and touches the claim. **`done`** logs an optional
closing line, finishes the task, drops the claim and returns the tasks that
waited only on it. **`stop`** logs why, stops it and drops the claim.

**`drop`** closes a task without doing it: `waybill drop ID --wont`,
`--invalid` or `--dup-of ID`, with an optional closing line. It checks the
taskrc's fields first, then logs the line, records the reason and deletes
the task, and drops the claim. Each task that waited only on it is freed and
gets a visit naming what was dropped and why, so nobody builds on a plan
that changed. It finds the task anywhere in the list, closed long ago
included: a task closed as done becomes a drop and keeps the time it closed,
and a drop can change reason. Agents close work that was not done this way,
never with `done`.

### Decisions

`waybill ask` files a decision for the user: a task with the first hands tag
and the decision tag, and a note whose `## Options` section lists the
choices. Given an existing task instead of a title, it tags that task and
appends the options to its note, under the question when one follows `--`. A
started task is put back first, so that it reaches the user, and a visit
("asked: QUESTION") says when it was asked. A second ask on a task starts
over: the last `## Options` section is the question.

Almost every time, the user takes the option the asking agent would have
taken, so an ask carries that **pick**: `--pick O` (with `--why TEXT`) puts
O first in the list, marked `(pick)`, with a `Why:` line under the list.
A choice that really needs the user's judgment says so instead with `--open
--why TEXT`, written as an `Open:` line. An ask with neither is refused.
Whatever is said under the options ends the list: bullets added below it
later are not options.

```markdown
## Options

- Keep 4 s (pick)
- Lower it to 2 s

Why: every class was balanced against 4 s.
```

A ruling on a decision says how it went, so the Pulse can count the
decisions and how often the picks are taken: "Nate: Keep 4 s (the pick)",
"Nate: Lower it to 2 s (not the pick: Keep 4 s)", or "Nate: Lower it to 2 s
(open question)" when there was no pick. The Desk shows "35 of 39
rulings took the agent's pick". A project is **trusted** once at least 20
rulings over six weeks took the pick 90% of the time or more; its go line
then tells the session to go ahead on its own pick unless a fork is costly
to undo.

#### Heads-ups

Most forks are cheap to undo and the user would take the pick anyway, so
the agent need not wait. `waybill ask ID --proceed --pick O --why TEXT
--option ... -- QUESTION` writes the fork into the note of the task the
agent is working, tags it `tags.heads_up`, logs "went ahead: QUESTION: O"
and returns; the agent keeps working on O.

```markdown
## Went ahead 2026-11-29: Pick the rounding rule

- Round half to even (pick)
- Give the odd cent to the largest line

Why: the ledger already rounds that way.
```

Its options are the first run of bullets in the section, and the first one
marked `(pick)` is the pick. Whatever else is added under it later (progress,
a list, a code block) is not part of it. A line that starts with "Kept",
"Overturned" or "Settled" and a date closes it; Waybill writes that line
right under the options and the why.

A heads-up blocks nothing and does not light the lamp. Each read fills in
`heads_ups` on tagged cards: the ones with no closing line, filed in the
last `SETTLE_DAYS`. The Desk lists them under "Picks to look over", the
card pane under "Went ahead", and the roster's line counts them. The user:

- **keeps** them (`k` in the card pane, `keep` on the `/` line, `waybill
  keep ID`): each gets "Kept <date>." and a ruling "Nate: kept O for
  QUESTION (the pick)";
- or **overturns** one (`overturn <option>`, `waybill overturn ID OPTION`;
  `OPTION :: QUESTION` when two forks on the card offer the same option, as
  the buttons always say): it gets "Overturned <date>: OPTION.", a ruling marked "(not the pick:
  O)", and a new task "Rework: QUESTION" in the same project, with a note
  saying what to redo. While the card is still open the rework waits on
  it, so it starts once the first pass is done.

The tag comes off once nothing on the card waits. One nobody looks at for
three days settles itself at the next `waybill next`.

`note::choices` reads the section; each read of the list fills in
`pick` (and `left_open`) on open decision cards from their notes, so the
roster, the board, the drawer and the phone all know the pick. Every screen
shows it first and set apart, the card pane binds it to Enter and shows the
why, and a Take picks tile on the roster rules every decision of that
project with its pick in one click.

A ruling (`waybill rule`, an option button, or `o` in the card pane):

1. logs a visit "Nate: <choice>";
2. appends `## Decided <date>` with the choice to the note;
3. removes the decision and hands tags, so the task returns to the Ready
   lane for an agent to act on.

### Edit

`waybill edit ID [--priority P] [--tag T]... [--untag T]... [--project P]
[--title TEXT] [--ref R]` changes an open task through `act::modify`. Each
change is judged on its own field (`lint::change`), so a card that already
breaks a rule elsewhere can still be edited; `--force` skips the check. It
logs a visit, "edited: priority H, +bug", and touches the claim. A title goes
to Taskwarrior after `--`, so words like `+bug` or `project:x` in it stay
words. Taskwarrior works out a project or marker that holds one of its field
names (`end-card` would be filed as "-card"), so those are set through
`task import`, word for word.

### Note

`waybill note ID` prints the note's path without creating it (`--json` adds
the text). `--set TEXT` or `--set-file F` replaces the note and `--append
TEXT` adds a section to its end. A note that does not open with a heading
gets the card title as one, as `add` does. `--set` refuses to drop what
still waits on the user: an open heads-up, or an open decision's options.
Writing touches the claim but logs
no visit: the note is the state, visits are the history. A note that is
there but can't be read as text is never written over: every command that
would add to it stops before it changes anything.

### Find

`waybill find [--project P] [--all] WORDS...` searches before adding. Every
word must appear, case aside, in the title, the ref, the project, a visit or
the note; the result names where they turned up. Open tasks come first by
urgency, then with `--all` closed ones, finished and dropped, latest first,
each with its outcome. One export feeds the search and the lane each hit reports.

### Lint

`waybill lint` checks every open task: `title-long` (over `lint.title`
characters), `title-period`, `tag-unknown` (not a hands tag, the decision
tag or one of `lint.tags`), `no-project`, `project-unknown` (when
`lint.projects` is set; a dotted project passes if its family is listed) and
`no-priority` (the hands, decision, alarm and heads-up tags are always
allowed). It flags `ask-no-pick` on an open decision whose note
neither marks a pick nor says `Open:` why. It also reads the closing line of every task closed as done in
the last 14 days and flags `done-as-drop` when it reads like a drop
("superseded", "won't do", "already fixed", "duplicate of" and the like, as
whole words), naming the `waybill drop` that fixes it. A line written more
than a minute after the close, like a heads-up settled days later, is not the
closing line. `waybill add` and `waybill ask` hold a new task to the same
rules (`lint::new_task`) and refuse it unless `--force` is given. The board's
own add form does not: the person typing there decides.

## Acting from the board

The card pane has a button for every action, each with its key printed on
it; the keys work while the pane is open and nothing is being typed.

| Key | Action |
|---|---|
| `s` | Start (claimed as "Nate, at the board") or stop |
| `d` | Finish, after an optional closing line |
| `x` | Drop: opens the three reasons, then asks for a closing line. `w` won't do, `i` invalid, `u` duplicate of (the other card's id, then why). While the reasons are open their keys win, so `w` is "won't do" there and not Park |
| `v` | Log a visit |
| `w` | Park until a date, or unpark |
| `h` `m` `l` | Priority |
| `t` | Add the hands tag, or drop it. Handing over an open decision hands over the choice: the decision tag goes too, with a visit that says so |
| `e` | Edit the note in place |
| `y` | Copy the short uuid |
| Enter | On a decision with a pick: take the pick. On a button: press it, at once, so that a redraw cannot swallow it. It waits half a second after the card opens, changes or sends something, or Next turns the Hero, so a second press never rules |
| `k` | On a card with heads-ups: keep its agent's picks |
| `a` `b` `c`, `o` | On a decision: rule with that option, or in your own words |

`n` opens the pane as a new-task form. A lane is a drop target:

| Drop on | Means |
|---|---|
| Doing | Start |
| Done today | Finish |
| Needs you | Take it |
| Ready | Stop a started card, unpark a parked one, hand off one of yours |
| Held | Refused: a task is held by what it waits on |

A finished card in the pane still offers Drop, for a close that turns out
not to have been work; a dropped card offers nothing and shows a stamp with
its reason, its closing line and, for a duplicate, the card that covers it.
The Log has a row of filters to read one outcome at a time.

The `/` line at the bottom finds cards as you type (every word must match
the title, project, a tag or the start of the uuid) and, with a card open,
reads a few plain words as actions: `start`, `stop`, `done [line]`,
`visit <line>`, `rule <line>`, `high`, `medium`, `low`, `mine`,
`hand to agent`, `park`, `unpark`, `wait until <date>`, and the drops:
`won't do [line]`, `invalid [line]`, `duplicate of <id> [line]` (each may
start with `drop`). A view's name goes
to it and `new <title>` opens the form. An action names the card it would be
done to, always the one showing. Words that find nothing and mean nothing stay
on the line, and the footer says why nothing happened.

The buttons, the words and the drops all live in `say.rs` in the core:
`offers` lists the buttons a card shows (label, key, the words they send),
`parse` reads the words and `perform` runs the action. Every screen that
acts on the list calls these, so a new button or word is added once.

Actions run on a worker thread and come back as one line in the footer; the
list is reread at once. While the user is typing in the pane, or Drop's
reasons are open, a reread does not rebuild it. What is typed on a card (the
line a button asks for, or the note) is kept with it until the action it was
sent with has gone through, or until Esc or Cancel: open another card, log a
visit, and it is there again when the card is. The same card opened again
leaves what is being typed on it as it is. A new task is kept the same way
when a card is opened over it or another task is begun, until `n` is pressed
again. One on its way comes back that way only if it was refused: `n` before
the answer starts the next. An answer that comes back
clears away only what it answers, and never while the user is typing in it or
has changed it since: the next task can be typed while the last one is being
added. It moves the keyboard only when that rests on the pane, to a line that
did not go through. When the open card changes under the user, a key that did
something else until then (`s` was Start and is Stop, `a` is another option or answers
another question) does nothing for half a second and says so. The drawer's digits wait the same
way. A ruling from a pane held back by what is typed in it, while the agent
asked something else, is not sent: the pane says so and shows the new
question, with the typing still in it. A note saved over one that changed
meanwhile keeps what was added to its end and refuses anything else. The
demo list and a saved snapshot are read-only.

## The bar and the drawer

`waybill bar` is the waybar module. It stays running: it reads the
list, prints one JSON line (`text`, `tooltip`, `class`) and reads again when
the list changes or goes out of date (see
[Staying current](#staying-current)); where there is no inotify it looks at
the files' modification times every 2 seconds. It prints only when the line
changes and exits when the bar is gone. [Gantry](https://github.com/Lamproom/gantry)
runs it for you; waybar needs the module from the README.

The lamp follows one rule, shared with the window's header (`lamp.rs`):
`error` when the list or the config cannot be read; `alarm` while any open task
that is not parked carries the alarm tag, with the alarms' titles in the tooltip; `needs-you` when a task of
the user's frees anything or a decision is open; `calm` otherwise. A parked
task asks for nothing until its date, whatever it holds up. Calm is drawn dim
on every screen: a lamp that is lit always means something.

An alarm is for something that broke and should be looked at before
anything else, such as a nightly job that failed. Whatever files it (a
script, a hook) adds the tag and closes the task when the thing works
again; Waybill only shows it. It is not a hands tag: an agent may pick an
alarm up, find the cause and refile it under the right project.

The tooltip ends with the projects an agent can be sent to ("Send an agent:
atlas, android, homelab"), the first three and a count when there are more
than four.

`waybill toggle` asks the compositor where the pointer is (`bar-anchor`, a
copy of Tablet's) and sends `{"toggle": <anchor>}` to
`$XDG_RUNTIME_DIR/waybill/drawer.sock`. If nothing answers it starts
`waybill-board --drawer` and tries again for 4 seconds. The drawer holds the
lock beside that socket (bar-anchor's `control`), so a second
`waybill-board --drawer` finds it held and exits. A SIGTERM or SIGINT gives
the compositor its mouse binds back before the drawer exits.
`waybill show` and `waybill hide` send `{"show": <anchor>}` and
`{"hide": true}`, for a script or a key that must not flip it, and
`--center` (on `toggle` and `show`) opens it centered rather than under the
pointer. When Gantry is running the drawer opens at its edge without waiting
for a click on the bar. Until the first read arrives the drawer says it is
reading, with no lamp lit.

The drawer is a layer-shell overlay (namespace `waybill`) holding one panel,
placed at the anchor and opened out of the icon by bar-anchor's
`drawer::Drawer`, which every drawer in the suite shares (along with its
`scale`, `auto_width`, `scrim`, and `panel_alpha` settings). Its header carries the roster's tally ("3 to send · 1
running"), with the projects to send in its tooltip, and an `Open board` button (`b`). Open alarms come first, under a red "Something broke." in the
headline, then decisions with their rationale (`Why the pick:` or `Left to you:`) and up to three option buttons (stacked when labels are long or there are three), then the
user's tasks by what they free, each with a recessed mark badge and a one-line `then:` summary of what it unblocks. The arrows (or `j` and `k`) walk the rows, Enter opens the one the keyboard is
on, and on a decision `1` to `3` settle it with that option; a digit does
nothing anywhere else, nor once the card it was on has left the list. The shared footer shows those keys and action toasts. A
click on a row opens the board on that card (`waybill-board --card <uuid>`).
Esc closes the drawer and `b` opens the board.
Under a compositor without layer-shell it opens as a plain window.

A click anywhere outside the panel, on any monitor, closes the drawer and
still lands where it was aimed (`bar_anchor::outside`). The surface takes the
pointer on the panel only; while the drawer is open Hyprland binds the mouse
buttons to a non-consuming event, which reports presses elsewhere, and closing
gives up the keyboard and the pointer before the close animation. A press on
the bar icon closes the drawer, and the toggle the bar then sends for that
press is dropped. Without Hyprland's Lua config (0.55), or with a touch
screen, the surface takes the pointer everywhere: a click on its own monitor
closes it and is spent.

## The phone

The phone app is a second screen for the same model. It never reads
Taskwarrior and decides nothing: `waybill serve` sends it what the board
would draw, and it sends back the words the board's `/` line reads.

```mermaid
flowchart LR
  C["waybill-core<br/>model, plan, say, theme"] --> W["wire.rs<br/>Screen, Glance, Page"]
  W --> S["waybill serve"]
  S -- "JSON over HTTP(S)" --> P["Android app"]
  P -- "words: rule Keep 4 s" --> S
  S -- "say::perform" --> T["task commands"]
```

Three things moved into the core so every screen shares them:

- **`say.rs`**: the actions, `offers` (the buttons a card shows, each with
  its label, its key on the board and the words it sends), `parse` (the
  `/` line), `dropped` (what a drop on a lane means) and `perform`.
- **`plan.rs`**: where each view puts its cards: the lanes in board order,
  the Desk's three sections, what fits in the drawer, the headline, the
  roster's order and each row's line.
- **`theme.rs`**: the palette, the drawers' shared one, each
  project's color and each outcome's.

`wire.rs` builds what goes over the wire from those:

| Payload | Holds |
|---|---|
| `Screen` | The snapshot, the lamp, the headline, the columns, the Desk, the drawer, the views, every open decision's options, the palette, each project's color, each outcome's name, mark and color, the roster (each project's verdict, counts, chip name, line and, for Send, its go line), and `now`: Tab 0's room counts, Hero queue, quick clicks, open calls, idle send moves with ready-car summaries, unblocked hands queue and running sessions. The phone opens on `Now`. |
| `Glance` | Every alarm and open decision in full (a missing one means it is settled), the drawer's other cards, the lamp, the lane counts, the week's finished and dropped and two weeks of finished tasks: what the widget, the tile and notifications need, and the palette's colors for them (`tint`). |
| `Page` | One card's note, laid out by `note.rs` into blocks of spans, and the buttons it offers (Drop with its three reasons as `choices`). |

Every field the outcomes added is optional on the phone's side, so an older
phone reads a newer server; the `wire` number did not move.

Words said to a card stay that card's: what was typed for one survives a turn
of the phone, and is dropped when Android ends the app in the background and
another card is opened. Words on their way when the app is left are still
sent, and are not brought back later: the desk may have them. Why the desk
refused something stays on the screen until the next thing you do; why the
desk is not heard from stays until it is, by any answer.

The phone keeps the last `Glance` with the time it came. The widget always
shows that time. When a look at the desk fails, the desk cannot read its list,
or 50 minutes pass without a look, the widget and the tile stop showing the
lamp's color and say so: out of reach, unreadable, or that the desk refused
the phone's token. Calm is never shown for a desk nobody has heard from. The
widget sets itself an alarm for those 50 minutes, one that wakes no sleeping
phone.

A press belongs to what the finger went down on. Every button that says
something about a card is keyed by the card and the words, so a new screen
that lands before the finger lifts loses the press and never moves it to
another card. A swipe on the Board counts when it is let go, once. A decision
asked again with other options gets a new notification in place of the old
one, and an answer the desk did not take comes back in its notification, which
says "Not sent", or "No answer yet" when it left and the desk may have done it.

A `wire` number in each payload goes up when a change would break an
older phone. The phone reads that number even when it can read nothing else,
says that the app needs an update, and asks once a minute.

### `waybill serve`

A small HTTP/1.1 server in the `waybill` binary, one thread per request.
Every request carries `Authorization: Bearer <token>`; the token is made on
first use and kept in `phone.token` beside the config (mode 0600), and read
from there for each request, so a new one counts at once, a request already
waiting for news included. A request's head is
at most 16 KiB, it has 20 seconds to arrive, the TLS handshake included, and
48 are served at a time, 12 of them from one address. Answers are gzipped when the client takes it.

| Route | Answers |
|---|---|
| `GET /v1/hello` | The wire version, the list's version, who the user is, whether it is the read-only demo. |
| `GET /v1/screen?after=N` | The `Screen`. With `after`, it waits up to 25 seconds for a version other than `N`, so an open app follows the list without polling. |
| `GET /v1/glance` | The `Glance`. |
| `GET /v1/card/<uuid>` | The card's `Page`. |
| `POST /v1/say` | `{"text", "card", "id"}`: the words go through `say::parse`; an action runs through `say::perform` and the answer says what happened. A view's name answers with the view. The optional `id` names the request: one that went through is answered the same when it is sent again, and not done twice. |
| `POST /v1/add` | `{"title", "project", "priority", "mine", "note", "id"}`: a new task. |

It rereads the list the way the bar module does, after each write it runs,
and on the hour. When the config or the theme changes the phone gets the new
colors at once. A read that fails keeps the cards it had, with the reason.
A reread that finds
nothing new keeps the version, so a waiting phone is not woken for
nothing. Every answer says what time it is on the desk (`Waybill-Now`, in
seconds), since a kept `Screen` holds the time it was made; the phone counts
on from there by itself. The
version starts from the clock, so a number from before a restart is never
this run's.

With `serve.cert` and `serve.key` it speaks HTTPS (rustls), and takes up a
renewed certificate when the files change. Without them
it is plain HTTP, which anyone on the network can read; `waybill pair` says
so. `--demo` serves the made-up list read-only, for screenshots.

`waybill pair` prints `waybill://pair?url=<url>&token=<token>` and, when
`qrencode` is installed, a QR code of it. The phone's camera opens the
link in the app, which says which desk it is for and pairs on a yes: any
page or app can open such a link. `--new` makes a new token, which unpairs
the old phone.

## Command line

`waybill --help` lists every command. Those that work a task or look at the
list take `--json`; `snapshot`, `lanes`, `glance`, `go`, `bar` and `serve`
also take `--demo`. Each command lists what it takes (`COMMANDS` in
`main.rs`) and refuses any other flag, a word it has no use for (`next beta`)
or a flag given twice before it touches the list; only `--tag`, `--untag`,
`--option` and `--after` repeat. `--help` anywhere only prints the help. A value may be written `--project=P`, and text
that starts with `--` goes after a bare `--`. A failed command prints one
line to stderr and exits 1.

`waybill glance` prints the roster: the tally, then a line per project with
its verdict, what it counts and the card the verdict is about.
`waybill keep ID` and `waybill overturn ID OPTION` record what the user
said about a heads-up, the way `waybill rule` records a ruling.
`waybill go PROJECT` prints the go line, for a launcher or a shell alias
(`claude "$(waybill go waybill)"`).

`waybill doctor` checks the setup, one `ok`, `fail` or `info` line each:
the config, `task _version` (3 or newer), `data.location`, an export, the
`ref` UDA, the drop fields (`resolution`, `dupof`), the notes folder, the bar (Gantry when it is running, else the waybar config
and the `waybill bar` process under it), the compositor, `waybill-board` beside `waybill`, GTK 4 and
gtk4-layer-shell, the launcher entry (and that a launcher, running with
the systemd user manager's `PATH`, can find what its `Exec` names), and the phone (paired or not, and
whether the HTTPS certificate loads). Where there is no list yet it says so,
and it counts recurring tasks, whose next ones Taskwarrior adds only when a
report runs without `rc.gc=off`. It only reads, makes nothing, and exits 1
when a check fails.

`waybill-board` takes `--demo`, `--demo-queue`, `--card <uuid>`, `--fullscreen`, `--windowed`
and `--drawer`, and for
screenshots `--snapshot <file>`, `--shot <png>`, `--tab <view>`,
`--open <title text>`, `--do <words>` (type on the `/` line and press Enter),
`--press <keys>` (press the open card's keys one by one, as `--press xu`
opens Drop's reasons and the duplicate's prompt) and `--size <w>x<h>`. `--shot` draws every chart fully grown, forces the
size on the page (a headless display may be smaller than the window) and
exits after one frame.

## External 10-minute queue feeds (`[feeds]`)

`Now` (`tab 0`) and `waybill queue [--demo] [--json]` surface ephemeral,
read-only human blockers alongside Taskwarrior cards without writing to
Taskwarrior: pending Signal Box grant asks (`broker_asks_dir`), Switchyard's
`gh-inbox` probe when unread notifications are reported (`switchyard_state_dir`),
and optional `[[feeds.custom]]` entries (`json` or `markdown_checks`, file or
TTL-cached shell-free command). Items rank urgent blockers first (Signal Box
touch prompts ahead of other urgent items), then by exact integer
unblocks-per-minute ratio, then unblocks, duration, and wait age. Only
`http://` and `https://` URLs are accepted for browser actions, and test runs
with `WAYBILL_RUNTIME_DIR` or `WAYBILL_CONFIG_DIR` overridden skip live XDG
feed directories unless overridden explicitly.
