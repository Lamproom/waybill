//! Board: every open task in the lane it stands in, plus what closed today.
//! Dragging a card to another lane does what the lane means.

use super::{Tx, open};
use crate::charts::{self, Canvas};
use crate::shell::Msg;
use crate::theme::{self, Rgba};
use crate::ui::{self, chip, hbox, label, vbox};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use waybill_core::agent::go_line;
use waybill_core::claim::HoldState;
use waybill_core::clock;
use waybill_core::model::{Card, Lane, Outcome, ProjectGlance, Snapshot, Verdict};
use waybill_core::plan::{self, Roster};
use waybill_core::say::{Action, dropped};

/// A bar split into colored parts.
type Split = Canvas<Vec<(f64, Rgba)>>;

struct Column {
    lane: Lane,
    count: gtk::Label,
    mix: Split,
    list: gtk::Box,
}

/// Where each card stands and whether it is the user's, for a drop to read.
type Standing = Rc<RefCell<HashMap<String, (Lane, bool)>>>;

/// How wide the overview's column is.
const OVERVIEW_WIDTH: i32 = 1000;

pub struct BoardView {
    pub root: gtk::Box,
    columns: Vec<Column>,
    standing: Standing,
    tx: Tx,
    /// The overview: every project and what it needs, centered.
    projects: gtk::Box,
    /// The overview and the lanes, one shown at a time.
    stack: gtk::Stack,
    bars: RefCell<Vec<Split>>,
    /// The project the first Send tile is for, for `g`.
    first_send: RefCell<Option<(String, bool)>>,
    clocks: ui::Clocks,
}

const COLUMNS: [(Lane, &str, &str, &str); 5] = [
    (
        Lane::Ready,
        "Ready for agents",
        "accent",
        "Nothing is waiting for an agent.",
    ),
    (Lane::Doing, "Doing", "go", "Nothing is started."),
    (
        Lane::Yours,
        "Needs you",
        "caution",
        "Nothing needs your hands.",
    ),
    (
        Lane::Held,
        "Held",
        "plain",
        "Nothing waits on another task.",
    ),
    (
        Lane::Done,
        "Done today",
        "done",
        "Nothing has closed yet today.",
    ),
];

impl BoardView {
    pub fn new(tx: Tx) -> BoardView {
        let outer = vbox(12);
        let root = hbox(12);
        root.add_css_class("board");
        root.set_homogeneous(true);
        root.set_vexpand(true);
        let standing: Standing = Rc::new(RefCell::new(HashMap::new()));
        let columns = COLUMNS
            .iter()
            .map(|(lane, title, class, _)| {
                let col = vbox(8);
                col.add_css_class("lane");
                let head = hbox(8);
                head.add_css_class("lane-head");
                head.append(&label("●", &["lamp", class]));
                head.append(&label(title, &["lane-title"]));
                head.append(&ui::spring());
                let count = label("0", &["lane-count", "num"]);
                head.append(&count);
                let mix = Canvas::new(0, 6, Vec::new(), |f, parts: &Vec<(f64, Rgba)>| {
                    charts::split(f, parts)
                });
                mix.area.set_tooltip_text(Some(if *lane == Lane::Done {
                    "The day's closes by how they ended: done, won't do, invalid, duplicate"
                } else {
                    "The lane by priority: high, medium, low"
                }));
                let list = vbox(8);
                list.add_css_class("lane-list");
                col.append(&head);
                col.append(&mix.area);
                col.append(&ui::scrolled(&list));

                let drop = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
                let (tx, standing, to) = (tx.clone(), standing.clone(), *lane);
                drop.connect_drop(move |_, value, _, _| {
                    let Ok(uuid) = value.get::<String>() else {
                        return false;
                    };
                    let Some((from, yours)) = standing.borrow().get(&uuid).copied() else {
                        return false;
                    };
                    let msg = match dropped(&uuid, from, yours, to) {
                        Ok(Some(action)) => Msg::Do(action),
                        Ok(None) => return false,
                        Err(why) => Msg::Did(Err(why.to_string()), None),
                    };
                    let _ = tx.send_blocking(msg);
                    true
                });
                col.add_controller(drop);
                root.append(&col);
                Column {
                    lane: *lane,
                    count,
                    mix,
                    list,
                }
            })
            .collect();
        // The two faces of the Board: every project and what it needs,
        // centered and read top to bottom, or the lanes. `p` swaps them.
        let projects = vbox(6);
        projects.add_css_class("overview");
        projects.set_halign(gtk::Align::Center);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&projects)
            .build();
        scroll.set_vexpand(true);
        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        // Neither face makes the other wider than it needs to be.
        stack.set_hhomogeneous(false);
        stack.add_named(&scroll, Some("projects"));
        let lanes = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&root)
            .build();
        stack.add_named(&lanes, Some("lanes"));
        stack.set_visible_child_name("projects");

        let legend = hbox(12);
        legend.add_css_class("bar-legend");
        for (class, name) in [
            ("go", "doing"),
            ("accent", "ready"),
            ("violet", "decision"),
            ("caution", "hands"),
            ("plain", "held"),
        ] {
            let item = hbox(5);
            item.append(&label("●", &["lamp", class]));
            item.append(&label(name, &[]));
            legend.append(&item);
        }

        let modes = hbox(0);
        modes.add_css_class("modes");
        let mode_buttons: Vec<gtk::Button> = [("Projects", "projects"), ("Lanes", "lanes")]
            .iter()
            .map(|(text, name)| {
                let b = gtk::Button::with_label(text);
                let (stack, name) = (stack.clone(), *name);
                b.connect_clicked(move |_| stack.set_visible_child_name(name));
                modes.append(&b);
                b
            })
            .collect();
        {
            let buttons = mode_buttons.clone();
            let leg = legend.clone();
            stack.connect_visible_child_name_notify(move |st| {
                let on = st.visible_child_name().map(|n| n.to_string());
                leg.set_visible(on.as_deref() == Some("projects"));
                for (b, name) in buttons.iter().zip(["projects", "lanes"]) {
                    if on.as_deref() == Some(name) {
                        b.add_css_class("active");
                    } else {
                        b.remove_css_class("active");
                    }
                }
            });
            mode_buttons[0].add_css_class("active");
        }
        let bar = hbox(8);
        bar.add_css_class("board-bar");
        bar.append(&legend);
        bar.append(&ui::spring());
        bar.append(&modes);
        bar.append(&label("p", &["key"]));
        outer.append(&bar);
        outer.append(&stack);
        let view = BoardView {
            root: outer,
            columns,
            standing,
            tx,
            projects,
            stack,
            bars: RefCell::new(Vec::new()),
            first_send: RefCell::new(None),
            clocks: ui::Clocks::default(),
        };
        view.apply_scale();
        view
    }

    pub fn update_time(&self, now: i64) {
        self.clocks.update(now);
    }

    pub fn apply_scale(&self) {
        self.projects
            .set_size_request(ui::scaled(OVERVIEW_WIDTH as f64).min(1260), -1);
    }

    /// Swaps between the projects and the lanes (`p`).
    pub fn swap(&self) {
        let lanes = self.stack.visible_child_name().as_deref() == Some("lanes");
        self.show_lanes(!lanes);
    }

    pub fn show_lanes(&self, lanes: bool) {
        self.stack
            .set_visible_child_name(if lanes { "lanes" } else { "projects" });
    }

    /// Copies the go line for the first project there is to send (`g`).
    pub fn send_first(&self) -> bool {
        let Some((p, trusted)) = self.first_send.borrow().clone() else {
            return false;
        };
        send(&self.root, &self.tx, &p, trusted);
        true
    }

    fn set_projects(&self, s: &Snapshot) {
        let r = plan::roster(s);
        ui::clear(&self.projects);
        let (lead, rest) = r.headline();
        self.projects.append(&label(&lead, &["headline"]));
        if let Some(rest) = rest {
            self.projects
                .append(&label(&rest, &["dim", "overview-sub"]));
        }
        let mut bars = Vec::new();
        let mid_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let first = r.rows.iter().position(|g| g.verdict == Verdict::Send);
        for v in Verdict::ALL {
            let rows: Vec<(usize, &ProjectGlance)> = r
                .rows
                .iter()
                .enumerate()
                .filter(|(_, g)| g.verdict == v)
                .collect();
            if rows.is_empty() {
                continue;
            }
            let head = hbox(8);
            head.add_css_class("overview-head");
            head.append(&label(
                &v.name().to_uppercase(),
                &["section", verdict_class(v)],
            ));
            head.append(&label(&rows.len().to_string(), &["section", "dim"]));
            self.projects.append(&head);
            for (i, g) in rows {
                let (row, bar) = row(s, &r, g, first == Some(i), &self.root, &self.tx, &mid_group);
                self.projects.append(&row);
                bars.push(bar);
            }
        }
        if !r.waiting.is_empty() {
            let head = hbox(8);
            head.add_css_class("overview-head");
            head.append(&label("WAITING", &["section", "plain"]));
            head.append(&label(&r.waiting.len().to_string(), &["section", "dim"]));
            self.projects.append(&head);
            for g in &r.waiting {
                let (row, bar) = row(s, &r, g, false, &self.root, &self.tx, &mid_group);
                row.add_css_class("quiet");
                self.projects.append(&row);
                bars.push(bar);
            }
        }
        if r.rows.is_empty() && r.waiting.is_empty() {
            self.projects
                .append(&label("No project has an open task.", &["empty"]));
        }
        *self.bars.borrow_mut() = bars;
        *self.first_send.borrow_mut() = r
            .rows
            .iter()
            .find(|g| g.verdict == Verdict::Send)
            .map(|g| (g.project.clone(), g.trusted));
    }

    pub fn set(&self, s: &Snapshot) {
        self.clocks.clear();
        self.set_projects(s);
        let pal = theme::current();
        *self.standing.borrow_mut() = s
            .cards
            .iter()
            .filter(|c| c.ended.is_none())
            .map(|c| (c.uuid.clone(), (c.lane, c.yours)))
            .collect();
        for (col, (_, _, _, empty)) in self.columns.iter().zip(COLUMNS) {
            let cards = s.lane(col.lane);
            col.count.set_label(&cards.len().to_string());
            if col.lane == Lane::Done {
                // The day's closes by how they ended.
                col.mix.set(
                    Outcome::ALL
                        .iter()
                        .map(|&o| {
                            let n = cards.iter().filter(|c| c.outcome == Some(o)).count();
                            (n as f64, pal.outcome(o))
                        })
                        .collect(),
                );
            } else {
                let of = |p: char| cards.iter().filter(|c| c.priority == p).count() as f64;
                let rest = cards.len() as f64 - of('H') - of('M') - of('L');
                col.mix.set(vec![
                    (of('H'), pal.bad),
                    (of('M'), pal.fg.with_alpha(0.55)),
                    (of('L') + rest, pal.dim.with_alpha(0.45)),
                ]);
            }
            ui::clear(&col.list);
            if cards.is_empty() {
                col.list.append(&ui::wrapped(empty, &["empty"], 3));
            }
            for c in cards {
                col.list.append(&card(s, c, &self.tx, &self.clocks));
            }
            if col.lane == Lane::Held {
                let parked = s.lane(Lane::Parked);
                if !parked.is_empty() {
                    let head = hbox(8);
                    head.add_css_class("sub-head");
                    head.append(&label("Parked until later", &["dim"]));
                    head.append(&ui::spring());
                    head.append(&label(&parked.len().to_string(), &["dim", "num"]));
                    col.list.append(&head);
                    for c in parked {
                        let b = card(s, c, &self.tx, &self.clocks);
                        b.add_css_class("parked");
                        col.list.append(&b);
                    }
                }
            }
        }
    }

    pub fn play(&self) {
        for c in &self.columns {
            c.mix.play();
        }
        for b in self.bars.borrow().iter() {
            b.play();
        }
    }
}

pub(crate) fn keyed_small(text: &str, key: &str) -> gtk::Box {
    let inner = hbox(6);
    inner.append(&label(text, &[]));
    inner.append(&label(key, &["key"]));
    inner
}

/// Copies a project's go line and says so in the footer.
pub(crate) fn send(w: &impl IsA<gtk::Widget>, tx: &Tx, project: &str, trusted: bool) {
    w.as_ref().clipboard().set_text(&go_line(project, trusted));
    let _ = tx.send_blocking(Msg::Said(format!(
        "Copied the go line for {project}: paste it into a new session"
    )));
}

/// The chip color for a verdict.
pub fn verdict_class(v: Verdict) -> &'static str {
    match v {
        Verdict::Send => "go",
        Verdict::Picks | Verdict::Call => "violet",
        Verdict::Hands => "caution",
        Verdict::Running => "accent",
        Verdict::Waiting => "plain",
    }
}

/// A project's open cards by lane, drawn to the roster's one scale.
fn lane_parts(r: &Roster, g: &ProjectGlance) -> Vec<(f64, Rgba)> {
    let pal = theme::current();
    let n = |v: usize| v as f64;
    vec![
        (n(g.doing), pal.ok),
        (n(g.ready), pal.accent),
        (n(g.decisions), pal.violet),
        (n(g.hands), pal.warn),
        (n(g.held), pal.fg.with_alpha(0.3)),
        (n(g.parked), pal.dim.with_alpha(0.3)),
        (n(r.most.saturating_sub(g.open())), pal.fg.with_alpha(0.0)),
    ]
}

/// One project on the overview: its name, its open cards on the shared
/// scale with what they count, the card the verdict is about (a click
/// opens it), and Send or Take when there is something to do.
fn row(
    s: &Snapshot,
    r: &Roster,
    g: &ProjectGlance,
    first: bool,
    root: &gtk::Box,
    tx: &Tx,
    mid_group: &gtk::SizeGroup,
) -> (gtk::Box, Split) {
    let line = hbox(18);
    line.add_css_class("glance-row");
    line.add_css_class(g.verdict.id());

    let name = ui::project(&g.project);
    name.add_css_class("glance-name");
    name.set_width_chars(18);
    name.set_max_width_chars(18);
    line.append(&name);

    let mid = vbox(5);
    mid.set_valign(gtk::Align::Center);
    mid_group.add_widget(&mid);
    let bar = Canvas::new(
        ui::scaled(BAR_WIDTH as f64),
        ui::scaled(8.0),
        lane_parts(r, g),
        |f, parts: &Vec<(f64, Rgba)>| charts::split(f, parts),
    );
    bar.area.set_halign(gtk::Align::Start);
    mid.append(&bar.area);
    let counts = label(&plan::counts(g), &["small", "num"]);
    counts.set_ellipsize(gtk::pango::EllipsizeMode::End);
    counts.set_width_chars(38);
    counts.set_max_width_chars(58);
    counts.set_tooltip_text(Some(&plan::counts(g)));
    mid.append(&counts);
    line.append(&mid);

    let lead = g.lead.as_deref().and_then(|u| s.card(u));
    let text = match lead {
        Some(c) => match &c.pick {
            Some(p) if g.verdict == Verdict::Picks => format!("{}: {p}", c.title),
            _ => c.title.clone(),
        },
        None => String::new(),
    };
    let l = label(&text, &["lead-title"]);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_hexpand(true);
    l.set_valign(gtk::Align::Center);
    if let Some(c) = lead {
        l.set_tooltip_text(Some(&format!("{}: open it", c.title)));
    }
    line.append(&l);

    let act = gtk::Button::new();
    act.add_css_class("act");
    act.set_valign(gtk::Align::Center);
    match g.verdict {
        Verdict::Send => {
            act.add_css_class("go");
            if first {
                act.set_child(Some(&keyed_small("Send", "g")));
            } else {
                act.set_label("Send");
            }
            act.set_tooltip_text(Some("Copy the line that sets a new session to work here"));
            let (tx, root, p, trusted) = (tx.clone(), root.clone(), g.project.clone(), g.trusted);
            act.connect_clicked(move |_| send(&root, &tx, &p, trusted));
        }
        Verdict::Picks => {
            act.add_css_class("pick");
            act.set_label(if g.picks.len() == 1 {
                "Take it"
            } else {
                "Take all"
            });
            let tip: Vec<String> = g
                .picks
                .iter()
                .map(|p| {
                    let title = s.card(&p.uuid).map(|c| c.title.as_str()).unwrap_or("");
                    format!("{title}: {}", p.option)
                })
                .collect();
            act.set_tooltip_text(Some(&tip.join("\n")));
            let (tx, picks) = (tx.clone(), g.picks.clone());
            act.connect_clicked(move |_| {
                for p in &picks {
                    let _ =
                        tx.send_blocking(Msg::Do(Action::Rule(p.uuid.clone(), p.option.clone())));
                }
            });
        }
        _ => {
            // Keeps the column of buttons lined up.
            act.set_label("Send");
            act.set_opacity(0.0);
            act.set_can_target(false);
            act.set_can_focus(false);
        }
    }
    line.append(&act);

    // A click anywhere else on the row opens the card it is about.
    if let Some(c) = lead {
        ui::named(&line, "glance", &c.uuid);
        let click = gtk::GestureClick::new();
        let (tx, uuid) = (tx.clone(), c.uuid.clone());
        click.connect_released(move |_, _, _, _| open(&tx, &uuid));
        line.add_controller(click);
    }
    (line, bar)
}

/// How wide each project's lane bar is drawn.
const BAR_WIDTH: i32 = 260;

/// One task as a card. The whole card is a button that opens it, and it can
/// be dragged to another lane.
pub fn card(s: &Snapshot, c: &Card, tx: &Tx, clocks: &ui::Clocks) -> gtk::Button {
    let body = vbox(7);
    let gone = c.outcome.filter(|o| o.dropped());
    body.append(&match gone {
        Some(o) => ui::struck(&c.title, o, &["card-title", "struck"], 3),
        None => ui::wrapped(&c.title, &["card-title"], 3),
    });

    let meta = hbox(6);
    meta.append(&ui::project(&c.project));
    if let Some(p) = ui::priority(c.priority) {
        meta.append(&p);
    }
    if c.alarm {
        meta.append(&chip("alarm", "stop"));
    }
    if c.decision {
        meta.append(&chip("decision", "violet"));
    }
    for t in c.tags.iter().take(2) {
        meta.append(&chip(t, ui::tag_class(t)));
    }
    meta.append(&ui::spring());
    match c.lane {
        Lane::Doing => {
            if c.yours {
                meta.append(&chip("you", "caution"));
            }
        }
        Lane::Done | Lane::Past => {
            if let Some(o) = gone {
                meta.append(&ui::outcome(o));
            }
            if let Some(end) = c.ended {
                meta.append(&label(&ui::when(s, end), &["num", "dim"]));
            }
        }
        _ => {
            if !c.frees.is_empty() {
                let (word, class) = if c.yours {
                    ("frees", "caution")
                } else {
                    ("opens", "accent")
                };
                meta.append(&chip(&format!("{word} {}", c.frees.len()), class));
            } else if c.blocked {
                meta.append(&chip(&format!("waits on {}", c.waits_on.len()), "plain"));
            }
        }
    }
    body.append(&meta);
    // A drop carries its reason in its own words.
    if gone.is_some()
        && let Some(why) = c.visits.last()
    {
        body.append(&ui::wrapped(&why.text, &["why", "small"], 2));
    }

    let doing = c.lane == Lane::Doing;
    if doing {
        // Who has it, or that nobody does.
        let hold = hbox(6);
        let state = c.hold.as_ref().map(|h| h.state);
        let stale = state == Some(HoldState::Stale);
        let lamp = label("●", &["lamp", if stale { "stop" } else { "go" }]);
        if !stale {
            ui::beat(&lamp);
        }
        hold.append(&lamp);
        let who = match (&c.hold, state) {
            (Some(h), Some(HoldState::Held)) => h.who.clone(),
            (Some(h), Some(HoldState::Stale)) if !h.who.is_empty() => format!("left by {}", h.who),
            (_, Some(HoldState::Stale)) => "left from before the last boot".to_string(),
            _ => "no claim".to_string(),
        };
        let since = c.started.unwrap_or(c.entry);
        let l = label(
            &format!(
                "{} · {who}",
                match ui::age(s, c).as_str() {
                    "now" => "just started".to_string(),
                    age => format!("held {age}"),
                }
            ),
            &["num", "small", if stale { "stop" } else { "go" }],
        );
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        clocks.watch(&l, move |now| {
            format!(
                "{} · {who}",
                match clock::span(now - since).as_str() {
                    "now" => "just started".to_string(),
                    age => format!("held {age}"),
                }
            )
        });
        hold.append(&l);
        body.append(&hold);
    }
    if !c.visits.is_empty() && !matches!(c.lane, Lane::Done | Lane::Past) {
        let foot = hbox(6);
        let n = c.visits.len();
        let last = c.visits.iter().map(|v| v.at).max().unwrap_or(c.entry);
        let ago = ui::ago(s.now - last);
        let last_lbl = label(
            &format!(
                "{n} {} · last {ago}",
                if n == 1 { "visit" } else { "visits" }
            ),
            &["dim", "small"],
        );
        clocks.watch(&last_lbl, move |now| {
            format!(
                "{n} {} · last {}",
                if n == 1 { "visit" } else { "visits" },
                ui::ago(now - last)
            )
        });
        foot.append(&last_lbl);
        foot.append(&ui::spring());
        if c.activity.iter().any(|v| *v > 0) {
            let bars = Canvas::new(
                ui::scaled(48.0),
                ui::scaled(12.0),
                c.activity.clone(),
                |f, d: &Vec<u16>| charts::activity(f, d),
            );
            bars.area.set_valign(gtk::Align::Center);
            foot.append(&bars.area);
        }
        body.append(&foot);
    }

    let b = ui::row_button(&body, &["card"]);
    ui::named(&b, "card", &c.uuid);
    if c.yours {
        b.add_css_class("yours");
    }
    if c.alarm {
        b.add_css_class("alarm");
    }
    if doing {
        b.add_css_class("doing");
    }
    if let Some(o) = gone {
        b.add_css_class("dropped");
        b.add_css_class(o.id());
    }
    let (tx, uuid) = (tx.clone(), c.uuid.clone());
    b.connect_clicked(move |_| open(&tx, &uuid));
    if c.ended.is_none() {
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        drag.set_content(Some(&gdk::ContentProvider::for_value(&c.uuid.to_value())));
        b.add_controller(drag);
    }
    b
}
