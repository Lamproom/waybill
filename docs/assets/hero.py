#!/usr/bin/env python3
"""Writes docs/assets/hero.svg: the README's animated hero.

A 13 second loop on the suite's desk, the same Tuesday afternoon every
Lamproom hero shows, under the real waybar. An agent in a terminal files a
decision with `waybill ask` and the Waybill lamp turns amber with a 1; a
click opens the drawer out of it, with the decision first and its options
as buttons; a click on an option writes the ruling, the lamp goes dim, and
the agent's next `waybill next` picks the task up with the ruling on it. A
click outside closes the drawer.

The bar, the drawer's look and the desk come from dot-files' herokit
(docs/bar/herokit, beside this checkout; DOT_FILES=<dir> points elsewhere):
the bar is drawn from the real waybar config, the drawer's sizes and colors
from bar-anchor's look.css and palette.rs and from this repo's
crates/waybill-board/src/style.css. The drawer below is built widget for
widget the way crates/waybill-board/src/drawer.rs builds it, so the hero and
the drawer change together. dot-files' desktop tour runs the part above
the panel mark to show this drawer in its own hero.

Pure CSS animation inside the SVG, so GitHub plays it in an <img>. With
reduced motion it is a still of the open drawer with the decision waiting.

    python3 docs/assets/hero.py
"""

import os
import sys
from dataclasses import dataclass
from pathlib import Path

sys.dont_write_bytecode = True  # leave no __pycache__ in dot-files
if "herokit" not in sys.modules:  # dot-files' build.py has it loaded already
    sys.path[:0] = [p for p in [os.environ.get("HEROKIT") or os.path.expanduser("~/Sites/herokit"), os.path.join(os.environ.get("DOT_FILES", os.path.expanduser("~/Sites/dot-files")), "docs/bar")] if os.path.isdir(p)]
import herokit as kit  # noqa: E402

APP = Path(__file__).resolve().parents[2]

# ---------------------------------------------------------------- the drawer
# crates/waybill-board/src/drawer.rs, widget for widget. The look is
# bar-anchor's with Waybill's own stylesheet on top, as the drawer loads it.

LOOK = kit.Look(app_css=APP / "crates/waybill-board/src/style.css")
DRAWER_W = 460  # drawer.rs WIDTH
SPARK_DAYS = 14

# waybill-core's theme.rs: a project's dot is one of six colors, by a hash
# of its name's first part.
PROJECT_COLORS = ["#88c0d0", "#b48ead", "#8fbcbb", "#d08770", "#81a1c1", "#a3be8c"]


def project_color(name: str) -> str:
    h = 0x811C9DC5
    for b in name.split(".")[0].encode():
        h = ((h ^ b) * 0x01000193) & 0xFFFFFFFF
    return PROJECT_COLORS[h % 6]


@dataclass(frozen=True)
class Card:
    title: str
    project: str
    priority: str = "M"
    decision: bool = False
    frees: int = 0
    alarm: bool = False
    options: tuple = ()  # a decision's options, the asking agent's pick first
    pick: str = ""
    then: str = ""


@dataclass(frozen=True)
class Desk:
    """What the drawer shows: the header's lamp and the roster's tally, the
    headline, the cards (decisions first), the week, and what the last
    click said."""
    status: str  # the header lamp: "go" (calm), "caution" (needs you), "stop"
    tally: str
    count: str
    holding: str = ""
    cards: tuple = ()
    more: int = 0
    spark: tuple = ()
    today: int = 0
    week: int = 0
    added: int = 0
    said: str = ""


DISCOUNT = Card("Pick the launch discount", "storefront", "M", decision=True,
                options=("10% for the first week", "No offer at launch"), pick="10% for the first week")
BACKUP = Card("Swap the failing backup disk", "homelab", "H")
FOLEY = Card("Record the bell chime foley", "moonlight", "M")
WEEK = (9, 14, 11, 6, 5, 16, 21, 18, 23, 12, 7, 19, 22, 4)
# The story's two moments, for the hero here and the dot-files tour. The
# decision is the only thing waiting that a click can settle, so ruling on
# it calms the lamp. The tallies, the order and the layout are what
# `waybill-board --drawer --shot` drew for a scratch list holding these
# tasks (dot-files' docs/bar/README.md, "Checking a hero against its drawer").
ASKED = Desk("caution", "1 to send \u00b7 1 with picks \u00b7 1 your hands \u00b7 2 running",
             "3 tasks wait on you.", cards=(DISCOUNT, BACKUP, FOLEY), spark=WEEK, today=4, week=107, added=9)
RULED = Desk("go", "1 to send \u00b7 1 your hands \u00b7 3 running", "2 tasks wait on you.", cards=(BACKUP, FOLEY),
             spark=WEEK, today=4, week=107, added=9, said="Ruled: 10% for the first week")


def card_row(c: Card, spot: str) -> kit.Button:
    """Drawer::row: the recessed mark badge, the title over project, priority
    and decision chip, plus the optional `then:` line."""
    if c.alarm:
        mark = kit.Label("\u25cf", "stop")
    elif c.frees:
        mark = kit.Label(str(c.frees), "big num caution")
    elif c.decision:
        mark = kit.Label("\u25c6", "violet")
    else:
        mark = kit.Label("\u25a0", "caution small")
    mark.vexpand, mark.valign, mark.xalign = True, "center", 0.5
    badge = kit.VBox([mark], 0, "d-mark", valign="center")
    badge.size = (32, 32)
    meta = [kit.Label([("\u25cf", project_color(c.project)), (f" {c.project}",)], "project", ellipsize=True),
            kit.chip(c.priority, f"pri-{c.priority.lower()}")]
    if c.decision:
        meta.append(kit.chip("decision", "violet"))
    mid_rows = [kit.Label(c.title, "row-title", ellipsize=True), kit.HBox(meta, 6)]
    if c.frees and c.then:
        mid_rows.append(kit.Label(f"then: {c.then}", ["dim", "small"], ellipsize=True))
    mid = kit.VBox(mid_rows, 2, hexpand=True)
    return kit.Button(kit.HBox([badge, mid], 10), "row", spot=spot)


def options(c: Card) -> kit.Box:
    """A decision's options as buttons, the pick first (at most three)."""
    shown = c.options[:3]
    fits_row = len(shown) <= 2 and all(len(o) <= 22 for o in shown)
    buttons = []
    for k, o in enumerate(shown):
        if fits_row:
            label = kit.Label(o, ellipsize=True, max_chars=24, xalign=0.5)
        else:
            label = kit.Label(o, ellipsize=True, max_chars=46, xalign=0.0)
        buttons.append(kit.Button(label, ["act", "pick" if o == c.pick else "choice"], spot=f"option:{k}"))
    if fits_row:
        return kit.HBox(buttons, 6, "options")
    return kit.VBox(buttons, 5, "options")


def panel(d: Desk) -> kit.Drawn:
    open_board = kit.HBox([kit.Label("Open board"), kit.Label("b", "key")], 6)
    header = kit.header("WAYBILL", sub=d.tally, status=d.status,
                        extra=[kit.Button(open_board, "act", valign="center", spot="board")])
    headline = kit.Label([(d.count,)] + ([(f" {d.holding}", "caution")] if d.holding else []), "headline",
                         wrap=True, lines=3, hexpand=True)
    rows, i = [], 0
    for c in [c for c in d.cards if c.alarm] + [c for c in d.cards if c.decision and not c.alarm]:
        rows.append(card_row(c, f"decision:{i}" if c.decision else f"alarm:{i}"))
        if c.decision and c.options:
            rows.append(options(c))
        i += 1
    for k, c in enumerate(c for c in d.cards if not c.alarm and not c.decision):
        rows.append(card_row(c, f"task:{k}"))
    if d.more:
        rows.append(kit.Label(f"and {d.more} more on the board", "dim small"))
    week = kit.HBox([
        kit.Spark(d.spark[-SPARK_DAYS:], width=150, height=32, status="go", slots=SPARK_DAYS, valign="center"),
        kit.Label(f"{d.today} finished today, {d.week} this week. {d.added} added.", "small", wrap=True, lines=2,
                  hexpand=True),
    ], 12, ["tile", "drawer-spark"])
    tail = kit.footer(toast=d.said) if d.said else kit.footer(hints=[("\u2191\u2193", "pick"), ("Enter", "open"), ("1-3", "settle"), ("Esc", "close")])
    body = [header, headline, kit.VBox(rows, 6), week, tail]
    return kit.Panel(LOOK, "waybill", DRAWER_W, body, spacing=10).draw()


# Each look by name, for `preview.py --panel waybill asked` in dot-files.
PANELS = {"asked": lambda: panel(ASKED), "ruled": lambda: panel(RULED)}


def draw_drawer(d: Desk):
    """One state of the drawer, for dot-files' tour: (svg, height, spots),
    spots as (x, y, w, h) in the drawer's own coordinates: board (Open the
    board), decision:<i> and task:<i> (the rows), option:<i> (the first
    decision's options)."""
    p = panel(d)
    return p.svg, p.h, p.spots


def center(spot):
    x, y, w, h = spot
    return x + w / 2, y + h / 2


# ---- end of the panel ----
# dot-files' bar hero (docs/bar/apps.py) runs everything above this line
# to draw the panel in its own tour, so keep the panel's code above it and
# the story below it.

from svgkit import CAUTION, DIM, FG, FROST, GO, Svg, at, visible_points  # noqa: E402

T = 13.0  # loop seconds
ASK = 1.2  # the agent's `waybill ask` lands
CLICK_LAMP, OPEN = 2.6, 2.68
CLICK_OPTION = 4.8
LAG = 0.1  # a click becomes a task command, and the list is read again
NEXT = 6.6  # the agent runs `waybill next`
CLICK_OUT = 10.4
RESET = 12.2
STILL = 3.6  # reduced motion: the drawer open, the decision waiting

# The README's alt text says the same.
ALT = (
    "A dark desktop under a floating Gantry bar of frosted pills, whose Waybill dot is dim. In a terminal an agent runs waybill ask "
    "with two options for a launch discount, and the dot turns amber with a 1 beside it. A click opens the "
    "Waybill drawer out of it: three tasks wait on you, the decision first with its options as buttons, then a "
    "backup disk to swap and a foley recording, over a sparkline of the week's finished tasks. A click on the "
    "first option writes the ruling: the decision leaves the drawer, the drawer says Ruled, the lamp goes dim, "
    "and in the terminal the agent's waybill next starts that task with the ruling on it as a visit. A click "
    "outside closes the drawer."
)

hero = kit.Hero(T, STILL, ALT, changes={
    # The bar names the focused window: the agent's terminal.
    "hyprland/window": [(0.0, "storefront")],
    "custom/waybill": [(ASK, "needs"), (CLICK_OPTION + LAG, "calm")],
})
# The camera: the lamps, the drawer above them and the terminal beside it,
# a faithful crop of the 1920x1080 desk.
hero.view(kit.View(290, 1080 - 1172 * kit.CANVAS_H / kit.CANVAS_W, 1172))

# The terminal the agent works in.
TX, TY, TW, TH = 330, 520, 520, 380
hero.window(TX, TY, TW, TH, "kitty \u00b7 claude \u00b7 ~/Sites/storefront")
svg: Svg = hero.svg


def term(y, s, color=FG, spans=None, bold=False):
    """A terminal line, shown during `spans` (always, without)."""
    if spans:
        name = svg.keyframes("opacity", visible_points(spans, fade=0.05, loop=T))
        svg.add(f'<g class="a" style="animation-name:{name}" opacity="{1 if at(spans, STILL) else 0}">')
    svg.text(TX + 20, y, s, 13.5, color, 700 if bold else 400)
    if spans:
        svg.add("</g>")


y = TY + 70
term(y, "\u25cf The launch needs a discount, and that call is yours.", DIM)
y += 30
cmd = [(0.3, RESET)]
term(y, "$ waybill ask --project storefront \\", FROST, cmd)
term(y + 22, '    --pick "10% for the first week" \\', FROST, cmd)
term(y + 44, '    --option "No offer at launch" \\', FROST, cmd)
term(y + 66, '    -- "Pick the launch discount"', FROST, cmd)
term(y + 92, "Asked Me: Pick the launch discount", CAUTION, [(ASK, RESET)])
term(y + 114, "\u25cf Filed. I'll take something else until you rule.", DIM, [(ASK + 0.5, RESET)])
term(y + 148, "$ waybill next --project storefront", FROST, [(NEXT, RESET)])
term(y + 172, "Started:", GO, [(NEXT + 0.5, RESET)], bold=True)
term(y + 194, "Pick the launch discount", FG, [(NEXT + 0.5, RESET)], bold=True)
term(y + 216, "  held by   claude in storefront (main)", DIM, [(NEXT + 0.5, RESET)])
term(y + 238, "  visit     Me: 10% for the first week", GO, [(NEXT + 0.5, RESET)])

# The drawer: open on the decision, ruled after the click.
asked, ruled = panel(ASKED), panel(RULED)
drawer = hero.panel("custom/waybill", [(0.0, asked), (CLICK_OPTION + LAG, ruled)], OPEN, CLICK_OUT + 0.05)
hero.click(CLICK_LAMP, "custom/waybill")
hero.click(CLICK_OPTION, drawer.point("option:0", CLICK_OPTION))
hero.press(drawer, "option:0", CLICK_OPTION)
hero.click(CLICK_OUT, (TX + TW + 6, TY - 40))
hero.rest = hero.to_canvas((TX + TW - 60, TY + TH - 40), 0)

out = hero.render()
Path(__file__).with_name("hero.svg").write_text(out, encoding="utf-8")
print(f"wrote hero.svg ({len(out) // 1024} KB); drawer {DRAWER_W}x{asked.h:.0f} at ({drawer.x:.0f}, {drawer.bottom - asked.h:.0f})")
