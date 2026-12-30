//! Now (Tab 0): Direction A, the Signal Board. One zero-thought Hero move,
//! three visual effort cards (Quick Clicks, Send an Agent, Your Hands), a
//! live running ticker, and clear Alarm / Calm states.

use super::board::{keyed_small, send};
use super::{Tx, open};
use crate::charts::{self, Canvas, FreightCars, MiniRail};
use crate::shell::Msg;
use crate::theme::{self, Rgba};
use crate::ui::{self, chip, hbox, label, vbox};
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;
use waybill_core::clock;
use waybill_core::model::{Card, Snapshot};
use waybill_core::plan::{self, Hero, NowPlan, QuickItem};
use waybill_core::say::Action;

/// Centered width of the Signal Board column (matches Board overview).
const NOW_WIDTH: f64 = 1080.0;

pub struct NowView {
    pub root: gtk::ScrolledWindow,
    body: gtk::Box,
    hero_box: gtk::Box,
    stale_box: gtk::Box,
    queue_box: gtk::Box,
    room_box: gtk::Box,
    calm_box: gtk::Box,
    deck: gtk::Box,
    ticker: gtk::Box,
    snap: RefCell<Rc<Snapshot>>,
    plan: RefCell<NowPlan>,
    skip: Cell<usize>,
    /// The Hero's Next button.
    next: glib::WeakRef<gtk::Button>,
    /// When it last put another card there.
    turned: Cell<Option<Instant>>,
    first_hero_key: RefCell<Option<String>>,
    /// Play callbacks for canvases built on the latest `set`.
    plays: RefCell<Vec<Box<dyn Fn()>>>,
    hero_plays: RefCell<Vec<Box<dyn Fn()>>>,
    tx: Tx,
    clocks: ui::Clocks,
    hero_clocks: ui::Clocks,
}

fn asked(s: &Snapshot, uuid: &str) -> String {
    s.card(uuid).map(ui::asked).unwrap_or_default()
}

/// What a click on it does, and about what.
fn quick_key(s: &Snapshot, q: &QuickItem) -> String {
    match q {
        QuickItem::Pick { uuid, option } => format!("rule:{uuid}:{option}:{}", asked(s, uuid)),
        QuickItem::HeadsUp { uuid } => format!("keep:{uuid}:{}", asked(s, uuid)),
    }
}

fn hero_key(s: &Snapshot, h: &Hero) -> String {
    match h {
        Hero::Alarm { uuid } => format!("alarm:{uuid}"),
        Hero::Queue { id } => format!("queue:{id}"),
        Hero::Stale { uuid } => format!("stale:{uuid}"),
        Hero::Resume { uuid } => format!("resume:{uuid}"),
        Hero::Pick { uuid, option } => format!("pick:{uuid}:{option}:{}", asked(s, uuid)),
        Hero::HeadsUp { uuid } => format!("headsup:{uuid}:{}", asked(s, uuid)),
        Hero::Send { project, .. } => format!("send:{project}"),
        Hero::Hands { uuid } => format!("hands:{uuid}"),
        Hero::Call { uuid } => format!("call:{uuid}"),
    }
}

/// Adds `b` to `flow`, where the arrows go to it and not to the cell GTK
/// puts around it.
fn put(flow: &gtk::FlowBox, b: &gtk::Button) {
    flow.insert(b, -1);
    if let Some(cell) = b.parent() {
        cell.set_focusable(false);
    }
}

fn pip(shape: &str, color: &str) -> gtk::Label {
    let glyph = match shape {
        "sq" => "■",
        "dia" => "◆",
        "x" => "✕",
        _ => "●",
    };
    label(glyph, &["pip", color])
}

impl NowView {
    pub fn new(tx: Tx) -> Rc<NowView> {
        let body = vbox(12);
        body.add_css_class("now-page");
        body.set_halign(gtk::Align::Center);
        body.set_valign(gtk::Align::Start);

        let room_box = vbox(0);
        let hero_box = vbox(0);
        let stale_box = vbox(0);
        let queue_box = vbox(0);
        let calm_box = vbox(10);
        let deck = hbox(12);
        deck.set_homogeneous(true);
        let ticker = vbox(0);

        body.append(&room_box);
        body.append(&hero_box);
        body.append(&stale_box);
        body.append(&queue_box);
        body.append(&calm_box);
        body.append(&deck);
        body.append(&ticker);

        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&body)
            .build();
        root.set_vexpand(true);

        let view = Rc::new(NowView {
            root,
            body,
            hero_box,
            stale_box,
            queue_box,
            room_box,
            calm_box,
            deck,
            ticker,
            snap: RefCell::new(Rc::new(Snapshot::default())),
            plan: RefCell::new(NowPlan::default()),
            skip: Cell::new(0),
            next: glib::WeakRef::new(),
            turned: Cell::new(None),
            first_hero_key: RefCell::new(None),
            plays: RefCell::new(Vec::new()),
            hero_plays: RefCell::new(Vec::new()),
            tx,
            clocks: ui::Clocks::default(),
            hero_clocks: ui::Clocks::default(),
        });
        view.apply_scale();
        view
    }

    pub fn update_time(&self, now: i64) {
        self.clocks.update(now);
        self.hero_clocks.update(now);
    }

    pub fn apply_scale(&self) {
        self.body
            .set_size_request(ui::scaled(NOW_WIDTH).min(1320), -1);
    }

    pub fn set(self: &Rc<Self>, s: &Rc<Snapshot>) {
        let p = plan::now(s);
        let new_first = p.hero.first().map(|h| hero_key(s, h));
        if *self.first_hero_key.borrow() != new_first {
            self.skip.set(0);
            *self.first_hero_key.borrow_mut() = new_first;
        }
        *self.snap.borrow_mut() = s.clone();
        *self.plan.borrow_mut() = p.clone();
        self.plays.borrow_mut().clear();
        self.clocks.clear();

        self.render_room(s, &p);
        self.render_hero();
        self.render_queue(&p);
        self.render_calm(s, &p);
        self.render_deck(s, &p);
        self.render_ticker(s, &p);
    }

    pub fn play(&self) {
        for f in self.plays.borrow().iter() {
            f();
        }
        for f in self.hero_plays.borrow().iter() {
            f();
        }
    }

    /// What `Enter`, `a` and `s` would act on now.
    pub fn asks(&self) -> (Option<String>, Vec<String>, Option<String>) {
        let (s, p) = (self.snap.borrow(), self.plan.borrow());
        (
            self.current_hero(&p).map(|h| hero_key(&s, h)),
            p.quick.iter().map(|q| quick_key(&s, q)).collect(),
            p.hands.first().cloned(),
        )
    }

    /// Runs the currently spotlighted Hero move (`Enter`).
    pub fn run_hero(&self) -> bool {
        let p = self.plan.borrow();
        let Some(h) = self.current_hero(&p) else {
            return false;
        };
        let h = h.clone();
        drop(p);
        self.execute_hero(&h);
        true
    }

    /// When the user last turned the Hero to another card.
    pub fn turned(&self) -> Option<Instant> {
        self.turned.get()
    }

    /// Approves every waiting 1-click pick and heads-up (`a`).
    pub fn approve_all(&self) -> bool {
        let p = self.plan.borrow();
        if p.quick.is_empty() {
            return false;
        }
        let items = p.quick.clone();
        drop(p);
        for item in items {
            match item {
                QuickItem::Pick { uuid, option } => {
                    let _ = self.tx.send_blocking(Msg::Do(Action::Rule(uuid, option)));
                }
                QuickItem::HeadsUp { uuid } => {
                    let _ = self.tx.send_blocking(Msg::Do(Action::Keep(uuid)));
                }
            }
        }
        true
    }

    /// Copies the go line for the top idle project (`g`).
    pub fn send_first(&self) -> bool {
        let p = self.plan.borrow();
        let Some(m) = p.send.first() else {
            return false;
        };
        let (project, trusted) = (m.project.clone(), m.trusted);
        drop(p);
        send(&self.root, &self.tx, &project, trusted);
        true
    }

    /// Starts the top unblocked hands task (`s`).
    pub fn start_first_hands(&self) -> bool {
        let p = self.plan.borrow();
        let Some(uuid) = p.hands.first().cloned() else {
            return false;
        };
        drop(p);
        let _ = self.tx.send_blocking(Msg::Do(Action::Start(uuid)));
        true
    }

    fn current_hero<'a>(&self, p: &'a NowPlan) -> Option<&'a Hero> {
        if p.hero.is_empty() {
            return None;
        }
        let idx = self.skip.get() % p.hero.len();
        p.hero.get(idx)
    }

    fn execute_hero(&self, h: &Hero) {
        match h {
            Hero::Alarm { uuid } | Hero::Call { uuid } => open(&self.tx, uuid),
            Hero::Queue { id } => {
                if let Some(action) = self
                    .plan
                    .borrow()
                    .queue
                    .iter()
                    .find(|q| q.id == *id)
                    .and_then(|q| q.action.clone())
                {
                    let _ = self.tx.send_blocking(Msg::RunFeed(action));
                }
            }
            Hero::Stale { uuid } => {
                let _ = self.tx.send_blocking(Msg::Do(Action::Stop(uuid.clone())));
            }
            Hero::Resume { uuid } => open(&self.tx, uuid),
            Hero::Pick { uuid, option } => {
                let _ = self
                    .tx
                    .send_blocking(Msg::Do(Action::Rule(uuid.clone(), option.clone())));
            }
            Hero::HeadsUp { uuid } => {
                let _ = self.tx.send_blocking(Msg::Do(Action::Keep(uuid.clone())));
            }
            Hero::Send {
                project, trusted, ..
            } => {
                send(&self.root, &self.tx, project, *trusted);
            }
            Hero::Hands { uuid } => {
                let _ = self.tx.send_blocking(Msg::Do(Action::Start(uuid.clone())));
            }
        }
    }

    fn render_room(&self, s: &Snapshot, p: &NowPlan) {
        ui::clear(&self.room_box);
        let strip = hbox(14);
        strip.add_css_class("room-strip");
        let pips = hbox(14);
        pips.set_valign(gtk::Align::Center);

        let group = |shape: &str, color: &str, count: usize, word: &str, cap: usize| {
            let g = hbox(6);
            g.set_valign(gtk::Align::Center);
            let dots = hbox(3);
            dots.set_valign(gtk::Align::Center);
            let shown = count.min(cap).max(usize::from(count > 0));
            for _ in 0..shown {
                dots.append(&pip(shape, color));
            }
            if count == 0 {
                dots.append(&label("·", &["dim"]));
            }
            g.append(&dots);
            g.append(&label(&count.to_string(), &["num", "bright", color]));
            g.append(&label(word, &["small", "dim"]));
            g
        };

        if p.room.alarms > 0 {
            pips.append(&group("dot", "stop", p.room.alarms, "alarm", 4));
        }
        if p.room.external > 0 {
            let color = if p.queue.iter().any(|q| q.urgent) {
                "stop"
            } else {
                "accent"
            };
            pips.append(&group("dia", color, p.room.external, "external", 4));
        }
        if p.room.stale > 0 {
            pips.append(&group("x", "burn", p.room.stale, "stale", 4));
        }
        pips.append(&group("dot", "go", p.room.running, "running", 5));
        pips.append(&group("dot", "accent", p.room.idle, "idle", 5));
        pips.append(&group("dia", "violet", p.room.clicks, "clicks", 5));
        pips.append(&group(
            "sq",
            "caution",
            p.room.bottlenecks,
            "bottlenecks",
            5,
        ));
        strip.append(&pips);
        strip.append(&ui::spring());

        let pal = theme::current();
        let l = s.pulse.lanes;
        let decisions = s.pulse.decisions_open as f64;
        let hands = (l.yours as f64 - decisions).max(0.0);
        let parts: Vec<(f64, Rgba)> = vec![
            (l.doing as f64, pal.ok),
            (l.ready as f64, pal.accent),
            (decisions, pal.violet),
            (hands, pal.warn),
            (l.held as f64, pal.fg.with_alpha(0.32)),
            (l.parked as f64, pal.dim.with_alpha(0.30)),
        ];
        let meter = Canvas::new(
            ui::scaled(148.0),
            ui::scaled(8.0),
            parts,
            |f, data: &Vec<(f64, Rgba)>| charts::split(f, data),
        );
        meter.area.set_valign(gtk::Align::Center);
        meter.area.set_tooltip_text(Some(
            "Open work mix: doing, ready, decisions, hands, held, parked",
        ));
        let mc = meter.clone();
        self.plays.borrow_mut().push(Box::new(move || mc.play()));
        strip.append(&meter.area);

        self.room_box.append(&strip);
    }

    fn render_hero(self: &Rc<Self>) {
        ui::clear(&self.hero_box);
        ui::clear(&self.stale_box);
        self.hero_plays.borrow_mut().clear();
        self.hero_clocks.clear();

        let s = self.snap.borrow().clone();
        let p = self.plan.borrow().clone();
        let Some(hero) = self.current_hero(&p).cloned() else {
            self.hero_box.set_visible(false);
            self.stale_box.set_visible(false);
            return;
        };
        self.hero_box.set_visible(true);

        let (tone, kicker, title, meta_card, meta_text, btn_class, btn_label, open_uuid) =
            match &hero {
                Hero::Alarm { uuid } => {
                    let c = s.card(uuid);
                    let title = c
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "Open alarm".into());
                    let age = c
                        .map(|c| format!("opened {} · red lamp active", ui::ago(s.now - c.entry)))
                        .unwrap_or_default();
                    (
                        "stop",
                        "● ALARM · FIX FIRST",
                        title,
                        c,
                        age,
                        "stop",
                        "Open card",
                        Some(uuid.clone()),
                    )
                }
                Hero::Queue { id } => {
                    let item = p.queue.iter().find(|q| q.id == *id);
                    let (tone, kicker, title, meta_text, btn_cls, btn_lbl) = match item {
                        Some(q) => {
                            let is_broker = q.source == waybill_core::feeds::FeedKind::Broker;
                            let tone = if q.urgent { "stop" } else { "accent" };
                            let kicker = if is_broker {
                                "◈ SIGNAL BOX · TOUCH NEEDED".to_string()
                            } else {
                                format!("◈ 10-MIN QUEUE · ~{}m · {}", q.est_mins, q.source_label)
                            };
                            let mut parts = Vec::new();
                            if !q.detail.is_empty() {
                                parts.push(q.detail.clone());
                            }
                            if q.unblocks > 0 {
                                parts.push(format!("unblocks {}", q.unblocks));
                            }
                            parts.push(format!("~{}m", q.est_mins));
                            let btn_lbl = if q.action_label.is_empty() {
                                "Open"
                            } else {
                                q.action_label.as_str()
                            };
                            (
                                tone,
                                kicker,
                                q.title.clone(),
                                parts.join(" · "),
                                if q.urgent { "stop" } else { "choice" },
                                btn_lbl.to_string(),
                            )
                        }
                        None => (
                            "accent",
                            "◈ 10-MIN QUEUE".to_string(),
                            "External item".to_string(),
                            String::new(),
                            "choice",
                            "Open".to_string(),
                        ),
                    };
                    let box_row = hbox(16);
                    box_row.add_css_class("hero");
                    box_row.add_css_class(tone);
                    let left = vbox(5);
                    left.set_hexpand(true);
                    left.append(&label(&kicker, &["hero-kicker", tone]));
                    left.append(&ui::wrapped(&title, &["hero-title"], 2));
                    let meta = hbox(8);
                    if let Some(q) = item {
                        meta.append(&chip(&q.source_label, tone));
                        meta.append(&chip(&format!("~{}m", q.est_mins), "dim"));
                        if let Some(dl) = q.deadline {
                            let dl_lbl = label(
                                &format!("expires {}", clock::span((dl - s.now).max(0))),
                                &["num", "small", tone],
                            );
                            self.hero_clocks.watch(&dl_lbl, move |now| {
                                if dl > now {
                                    format!("expires {}", clock::span(dl - now))
                                } else {
                                    "expired".into()
                                }
                            });
                            meta.append(&dl_lbl);
                        }
                    }
                    if !meta_text.is_empty() {
                        let mt = label(&meta_text, &["dim", "small"]);
                        mt.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        mt.set_tooltip_text(Some(&meta_text));
                        meta.append(&mt);
                    }
                    left.append(&meta);
                    let actions = hbox(8);
                    actions.set_valign(gtk::Align::Center);
                    let primary = gtk::Button::builder()
                        .child(&keyed_small(&btn_lbl, "↵"))
                        .build();
                    primary.add_css_class("act");
                    primary.add_css_class(btn_cls);
                    let weak = Rc::downgrade(self);
                    let h_clone = hero.clone();
                    primary.connect_clicked(move |_| {
                        if let Some(v) = weak.upgrade() {
                            v.execute_hero(&h_clone);
                        }
                    });
                    actions.append(&primary);
                    if p.hero.len() > 1 {
                        let next = gtk::Button::with_label("Next →");
                        next.add_css_class("ghost");
                        let weak = Rc::downgrade(self);
                        let len = p.hero.len();
                        next.connect_clicked(move |_| {
                            if let Some(v) = weak.upgrade() {
                                v.skip.set((v.skip.get() + 1) % len);
                                v.turned.set(Some(Instant::now()));
                                v.render_hero();
                            }
                        });
                        self.next.set(Some(&next));
                        actions.append(&next);
                    }
                    box_row.append(&left);
                    box_row.append(&actions);
                    self.hero_box.append(&box_row);
                    self.stale_box.set_visible(false);
                    return;
                }
                Hero::Stale { uuid } => {
                    let c = s.card(uuid);
                    let title = c
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "Abandoned session".into());
                    let who = c
                        .and_then(|c| c.hold.as_ref())
                        .map(|h| h.who.as_str())
                        .filter(|w| !w.is_empty())
                        .unwrap_or("dead session");
                    (
                        "burn",
                        "✕ STALE SESSION · STOP OR RESUME",
                        title,
                        c,
                        format!("left by {who}"),
                        "burn",
                        "Stop task",
                        Some(uuid.clone()),
                    )
                }
                Hero::Resume { uuid } => {
                    let c = s.card(uuid);
                    let title = c
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "Started by you".into());
                    let age = c
                        .map(|c| format!("started {} ago", ui::age(&s, c)))
                        .unwrap_or_default();
                    (
                        "go",
                        "▶ RESUME YOUR START",
                        title,
                        c,
                        age,
                        "go",
                        "Open card",
                        Some(uuid.clone()),
                    )
                }
                Hero::Pick { uuid, option } => {
                    let c = s.card(uuid);
                    let title = c
                        .map(|c| format!("{} → {option}", c.title))
                        .unwrap_or_else(|| option.clone());
                    let why = c
                        .and_then(|c| c.why.as_deref())
                        .map(|w| format!("Why: {w}"))
                        .unwrap_or_else(|| "Agent marked a recommended pick".into());
                    (
                        "violet",
                        "◆ DO THIS NEXT · 5-SECOND PICK",
                        title,
                        c,
                        why,
                        "pick",
                        "Take pick",
                        Some(uuid.clone()),
                    )
                }
                Hero::HeadsUp { uuid } => {
                    let c = s.card(uuid);
                    let title = c
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "Heads-up to check".into());
                    let desc = c
                        .and_then(|c| c.heads_ups.first())
                        .map(|h| format!("went ahead with {}", h.pick))
                        .unwrap_or_else(|| "Agent went ahead on a fork".into());
                    (
                        "violet",
                        "◆ DO THIS NEXT · QUICK CHECK",
                        title,
                        c,
                        desc,
                        "pick",
                        "Keep picks",
                        Some(uuid.clone()),
                    )
                }
                Hero::Send {
                    project,
                    lead,
                    ready,
                    frees,
                    ..
                } => {
                    let c = lead.as_deref().and_then(|u| s.card(u));
                    let title = format!(
                        "Send an agent to {project} ({ready} ready task{})",
                        if *ready == 1 { "" } else { "s" }
                    );
                    let mut desc = c
                        .map(|c| format!("Lead: {}", c.title))
                        .unwrap_or_else(|| "Idle project with ready work".into());
                    if *frees > 0 {
                        desc.push_str(&format!(" · frees {frees}"));
                    }
                    (
                        "go",
                        "▶ DO THIS NEXT · SEND AN AGENT",
                        title,
                        c,
                        desc,
                        "go",
                        "Copy go line",
                        lead.clone(),
                    )
                }
                Hero::Hands { uuid } => {
                    let c = s.card(uuid);
                    let title = match c {
                        Some(c) if !c.frees.is_empty() => format!(
                            "{} (unlocks {} task{})",
                            c.title,
                            c.frees.len(),
                            if c.frees.len() == 1 { "" } else { "s" }
                        ),
                        Some(c) => c.title.clone(),
                        None => "Your hands task".into(),
                    };
                    let mut parts = Vec::new();
                    if let Some(c) = c {
                        if let Some(ch) = c.checks {
                            parts.push(format!("{}/{} note checks done", ch.done, ch.total));
                        }
                        parts.push(format!("open {}", ui::age(&s, c)));
                    }
                    let kicker = if c.is_some_and(|c| !c.frees.is_empty()) {
                        "■ DO THIS NEXT · HIGHEST LEVERAGE"
                    } else {
                        "■ DO THIS NEXT · YOUR HANDS"
                    };
                    (
                        "caution",
                        kicker,
                        title,
                        c,
                        parts.join(" · "),
                        "caution",
                        "Start task",
                        Some(uuid.clone()),
                    )
                }
                Hero::Call { uuid } => {
                    let c = s.card(uuid);
                    let title = c
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "Open decision".into());
                    let why = c
                        .and_then(|c| c.why.as_deref())
                        .map(|w| format!("Open: {w}"))
                        .unwrap_or_else(|| "Needs your judgment".into());
                    (
                        "violet",
                        "◆ DO THIS NEXT · YOUR CALL",
                        title,
                        c,
                        why,
                        "choice",
                        "Open card",
                        Some(uuid.clone()),
                    )
                }
            };

        let box_row = hbox(16);
        box_row.add_css_class("hero");
        box_row.add_css_class(tone);

        let left = vbox(5);
        left.set_hexpand(true);
        let k_lbl = label(kicker, &["hero-kicker", tone]);
        left.append(&k_lbl);
        left.append(&ui::wrapped(&title, &["hero-title"], 2));

        let meta = hbox(8);
        if let Some(c) = meta_card {
            meta.append(&ui::project(&c.project));
            if let Some(pri) = ui::priority(c.priority) {
                meta.append(&pri);
            }
            if !c.frees.is_empty() && matches!(hero, Hero::Hands { .. }) {
                meta.append(&chip(&format!("frees {}", c.frees.len()), "caution"));
            }
        }
        let ruled = p.room.picks_taken + p.room.picks_passed;
        if matches!(hero, Hero::Pick { .. }) && ruled > 0 {
            let pct = (p.room.picks_taken as f64 / ruled as f64 * 100.0).round() as u32;
            meta.append(&chip(&format!("agent pick · {pct}% match"), "violet"));
        }
        if matches!(hero, Hero::Send { .. }) {
            meta.append(&chip("idle project", "go"));
        }
        if !meta_text.is_empty() {
            let mt = label(&meta_text, &["dim", "small"]);
            mt.set_ellipsize(gtk::pango::EllipsizeMode::End);
            mt.set_tooltip_text(Some(&meta_text));
            if let Some(c) = meta_card {
                match &hero {
                    Hero::Alarm { .. } => {
                        let entry = c.entry;
                        self.hero_clocks.watch(&mt, move |now| {
                            format!("opened {} · red lamp active", ui::ago(now - entry))
                        });
                    }
                    Hero::Resume { .. } => {
                        let since = c.started.unwrap_or(c.entry);
                        self.hero_clocks.watch(&mt, move |now| {
                            format!("started {} ago", clock::span(now - since))
                        });
                    }
                    Hero::Hands { .. } => {
                        let since = c.started.unwrap_or(c.entry);
                        let checks = c.checks;
                        self.hero_clocks.watch(&mt, move |now| {
                            let mut parts = Vec::new();
                            if let Some(ch) = checks {
                                parts.push(format!("{}/{} note checks done", ch.done, ch.total));
                            }
                            parts.push(format!("open {}", clock::span(now - since)));
                            parts.join(" · ")
                        });
                    }
                    _ => {}
                }
            }
            meta.append(&mt);
        }
        left.append(&meta);

        if let Some(uuid) = open_uuid {
            let click = gtk::GestureClick::new();
            let tx = self.tx.clone();
            click.connect_released(move |_, _, _, _| open(&tx, &uuid));
            left.add_controller(click);
        }

        let actions = hbox(8);
        actions.set_valign(gtk::Align::Center);
        let primary = gtk::Button::builder()
            .child(&keyed_small(btn_label, "↵"))
            .build();
        primary.add_css_class("act");
        primary.add_css_class(btn_class);
        ui::does(&primary, &format!("hero:{}", hero_key(&s, &hero)));
        let weak = Rc::downgrade(self);
        let h_clone = hero.clone();
        primary.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.execute_hero(&h_clone);
            }
        });
        actions.append(&primary);

        if matches!(hero, Hero::Alarm { .. })
            && let Some(first_send) = p.send.first()
        {
            let sa = gtk::Button::builder()
                .child(&keyed_small("Send agent", "g"))
                .build();
            sa.add_css_class("act");
            sa.add_css_class("go");
            ui::does(&sa, &format!("send:{}", first_send.project));
            let (tx, root, proj, trusted) = (
                self.tx.clone(),
                self.root.clone(),
                first_send.project.clone(),
                first_send.trusted,
            );
            sa.connect_clicked(move |_| send(&root, &tx, &proj, trusted));
            actions.append(&sa);
        }

        if p.hero.len() > 1 {
            let next = gtk::Button::with_label("Next →");
            next.add_css_class("ghost");
            ui::does(&next, &format!("next:{}", hero_key(&s, &hero)));
            let weak = Rc::downgrade(self);
            let len = p.hero.len();
            next.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    let on = v.next.upgrade().is_some_and(|b| b.is_focus());
                    v.skip.set((v.skip.get() + 1) % len);
                    v.turned.set(Some(Instant::now()));
                    v.render_hero();
                    // The keyboard stays on it, for the one after.
                    if let Some(next) = v.next.upgrade().filter(|_| on) {
                        ui::focus_in_place(&next);
                    }
                }
            });
            self.next.set(Some(&next));
            actions.append(&next);
        }

        box_row.append(&left);
        box_row.append(&actions);
        self.hero_box.append(&box_row);

        // When an Alarm takes the Hero slot, keep crashed sessions visible right under it.
        if matches!(hero, Hero::Alarm { .. }) && !p.stale.is_empty() {
            self.stale_box.set_visible(true);
            let stale_id = &p.stale[0];
            if let Some(c) = s.card(stale_id) {
                let bar = hbox(12);
                bar.add_css_class("stale-bar");
                let info = vbox(2);
                info.set_hexpand(true);
                info.append(&label(
                    &format!("✕ Crashed session · {}", c.project),
                    &["burn", "bold-text"],
                ));
                let who = c
                    .hold
                    .as_ref()
                    .map(|h| h.who.as_str())
                    .filter(|w| !w.is_empty())
                    .unwrap_or("dead session");
                info.append(&label(&format!("{} ({who})", c.title), &["dim", "small"]));
                let click = gtk::GestureClick::new();
                let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
                click.connect_released(move |_, _, _, _| open(&tx, &uuid));
                info.add_controller(click);
                bar.append(&info);

                let stop_btn = gtk::Button::with_label("Stop");
                stop_btn.add_css_class("act");
                stop_btn.add_css_class("burn");
                ui::does(&stop_btn, &format!("stop:{}", c.uuid));
                let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
                stop_btn.connect_clicked(move |_| {
                    let _ = tx.send_blocking(Msg::Do(Action::Stop(uuid.clone())));
                });
                bar.append(&stop_btn);
                self.stale_box.append(&bar);
            }
        } else {
            self.stale_box.set_visible(false);
        }
    }

    fn render_queue(&self, p: &NowPlan) {
        ui::clear(&self.queue_box);
        if p.queue.is_empty() {
            self.queue_box.set_visible(false);
            return;
        }
        self.queue_box.set_visible(true);
        let any_urgent = p.queue.iter().any(|q| q.urgent);
        let card = vbox(8);
        card.add_css_class("now-card");
        card.add_css_class(if any_urgent { "stop" } else { "accent" });

        let head = hbox(8);
        head.append(&label(
            "◈ 10-MINUTE QUEUE · EXTERNAL FEEDS",
            &["now-kicker", if any_urgent { "stop" } else { "accent" }],
        ));
        head.append(&ui::spring());
        head.append(&label("read-only · not in Taskwarrior", &["dim", "small"]));
        head.append(&chip(
            &format!("{} waiting", p.queue.len()),
            if any_urgent { "stop" } else { "accent" },
        ));
        card.append(&head);

        let well = vbox(6);
        well.add_css_class("now-well");
        for item in p.queue.iter().take(6) {
            let row = hbox(10);
            row.add_css_class("queue-row");
            let badge_tone = if item.urgent {
                "stop"
            } else if item.source == waybill_core::feeds::FeedKind::Github {
                "caution"
            } else {
                "accent"
            };
            row.append(&chip(&item.source_label, badge_tone));

            let mid = vbox(1);
            mid.set_hexpand(true);
            let title = label(&item.title, &["bright", "small", "bold-text"]);
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            title.set_xalign(0.0);
            mid.append(&title);
            if !item.detail.is_empty() {
                let det = label(&item.detail, &["dim", "small"]);
                det.set_ellipsize(gtk::pango::EllipsizeMode::End);
                det.set_xalign(0.0);
                det.set_tooltip_text(Some(&item.detail));
                mid.append(&det);
            }
            row.append(&mid);

            row.append(&label(
                &format!("unblocks {} · ~{}m", item.unblocks, item.est_mins),
                &["dim", "small", "num"],
            ));
            if let Some(action) = item.action.clone() {
                let lbl = if item.action_label.is_empty() {
                    "Open"
                } else {
                    item.action_label.as_str()
                };
                let btn = gtk::Button::with_label(lbl);
                btn.add_css_class("act");
                btn.add_css_class(if item.urgent { "stop" } else { "choice" });
                btn.add_css_class("slim-btn");
                btn.set_focus_on_click(false);
                let tx = self.tx.clone();
                btn.connect_clicked(move |_| {
                    let _ = tx.send_blocking(Msg::RunFeed(action.clone()));
                });
                row.append(&btn);
            }
            well.append(&row);
        }
        if p.queue.len() > 6 {
            well.append(&label(
                &format!("+{} more in `waybill queue`", p.queue.len() - 6),
                &["dim", "small"],
            ));
        }
        card.append(&well);
        self.queue_box.append(&card);
    }

    fn render_calm(&self, s: &Snapshot, p: &NowPlan) {
        ui::clear(&self.calm_box);
        if !p.hero.is_empty() {
            self.calm_box.set_visible(false);
            return;
        }
        self.calm_box.set_visible(true);

        let box_row = hbox(16);
        box_row.add_css_class("calm-box");
        let badge = label("✓", &["calm-badge"]);
        badge.set_valign(gtk::Align::Center);
        badge.set_xalign(0.5);
        box_row.append(&badge);

        let text = vbox(3);
        text.set_hexpand(true);
        text.append(&label("All clear. Agents have it.", &["headline"]));
        text.append(&label(
            "Nothing waits on your hands, and no project is sitting idle.",
            &["dim"],
        ));
        box_row.append(&text);
        self.calm_box.append(&box_row);

        let pal = theme::current();
        for run in &p.running {
            let Some(c) = s.card(&run.uuid) else { continue };
            let r = hbox(12);
            r.add_css_class("run-row");
            r.append(&label("●", &["lamp", "go"]));
            let proj = ui::project(&c.project);
            proj.set_width_chars(16);
            proj.set_max_width_chars(16);
            r.append(&proj);
            let title = label(&c.title, &["bright"]);
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            title.set_hexpand(true);
            r.append(&title);
            let since = c.started.unwrap_or(c.entry);
            let age_lbl = label(&ui::age(s, c), &["num", "go", "small"]);
            self.clocks
                .watch(&age_lbl, move |now| clock::span(now - since));
            r.append(&age_lbl);
            let btn = ui::row_button(&r, &["row", "slim"]);
            ui::does(&btn, &format!("open:{}", c.uuid));
            let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
            btn.connect_clicked(move |_| open(&tx, &uuid));
            self.calm_box.append(&btn);
        }

        let foot = hbox(12);
        foot.add_css_class("room-strip");
        let l = s.pulse.lanes;
        foot.append(&label(
            &format!(
                "{} finished today · {} this week",
                l.done, s.pulse.done_week
            ),
            &["dim", "small", "num"],
        ));
        foot.append(&ui::spring());
        let n = s.pulse.days.len();
        let vals: Vec<f32> = s
            .pulse
            .days
            .iter()
            .skip(n.saturating_sub(14))
            .map(|d| d.done as f32)
            .collect();
        let spark = Canvas::new(
            ui::scaled(130.0),
            ui::scaled(22.0),
            (vals, pal.ok),
            |f, d: &(Vec<f32>, Rgba)| charts::spark(f, &d.0, d.1),
        );
        let sc = spark.clone();
        self.plays.borrow_mut().push(Box::new(move || sc.play()));
        foot.append(&spark.area);
        self.calm_box.append(&foot);
    }

    fn render_deck(&self, s: &Snapshot, p: &NowPlan) {
        ui::clear(&self.deck);
        if p.hero.is_empty() {
            self.deck.set_visible(false);
            return;
        }
        self.deck.set_visible(true);
        let dimmed = !p.alarms.is_empty();
        if dimmed {
            self.deck.add_css_class("dimmed");
        } else {
            self.deck.remove_css_class("dimmed");
        }
        self.deck.append(&self.card_quick(s, p));
        self.deck.append(&self.card_send(s, p));
        self.deck.append(&self.card_hands(s, p));
    }

    fn card_quick(&self, s: &Snapshot, p: &NowPlan) -> gtk::Box {
        let card = vbox(10);
        card.add_css_class("now-card");
        card.add_css_class("violet");

        let head = hbox(8);
        head.append(&label("◆ QUICK CLICKS", &["now-kicker", "violet"]));
        head.append(&ui::spring());
        head.append(&label(
            if p.quick.is_empty() {
                if p.open_calls.is_empty() {
                    "clear"
                } else {
                    "~1 min"
                }
            } else {
                "~10 sec"
            },
            &["dim", "small"],
        ));
        card.append(&head);

        let well = vbox(8);
        well.add_css_class("now-well");
        well.set_vexpand(true);

        let top = hbox(10);
        let gauge = Canvas::new(
            ui::scaled(48.0),
            ui::scaled(48.0),
            (p.room.picks_taken, p.room.picks_passed),
            charts::pick_gauge,
        );
        let gc = gauge.clone();
        self.plays.borrow_mut().push(Box::new(move || gc.play()));
        top.append(&gauge.area);

        let summary = vbox(2);
        summary.set_valign(gtk::Align::Center);
        let ruled = p.room.picks_taken + p.room.picks_passed;
        let head_line = match p.quick.len() {
            0 if !p.open_calls.is_empty() => format!(
                "{} open judgment call{}",
                p.open_calls.len(),
                if p.open_calls.len() == 1 { "" } else { "s" }
            ),
            0 => "No quick clicks waiting".into(),
            1 => "1 agent pick ready".into(),
            n => format!("{n} agent picks ready"),
        };
        summary.append(&label(&head_line, &["bright", "bold-text"]));
        let sub_line = if ruled > 0 {
            format!("{} of {ruled} rulings matched", p.room.picks_taken)
        } else {
            "No pick history yet".into()
        };
        summary.append(&label(&sub_line, &["dim", "small", "num"]));
        top.append(&summary);
        well.append(&top);

        if !p.quick.is_empty() {
            let list = vbox(5);
            for item in p.quick.iter().take(3) {
                match item {
                    QuickItem::Pick { uuid, option } => {
                        let inner = hbox(8);
                        let t = label(&format!("✓ {option}"), &["bright", "small"]);
                        t.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        t.set_hexpand(true);
                        inner.append(&t);
                        inner.append(&label("pick", &["violet", "small"]));
                        let b = ui::row_button(&inner, &["act", "choice", "slim-btn"]);
                        let tip = s
                            .card(uuid)
                            .map(|c| format!("{}: {option}", c.title))
                            .unwrap_or_else(|| option.clone());
                        b.set_tooltip_text(Some(&tip));
                        ui::does(&b, &quick_key(s, item));
                        let (tx, uuid, option) = (self.tx.clone(), uuid.clone(), option.clone());
                        b.connect_clicked(move |_| {
                            let _ = tx
                                .send_blocking(Msg::Do(Action::Rule(uuid.clone(), option.clone())));
                        });
                        list.append(&b);
                    }
                    QuickItem::HeadsUp { uuid } => {
                        let text = s
                            .card(uuid)
                            .and_then(|c| c.heads_ups.first().map(|h| h.pick.clone()))
                            .or_else(|| s.card(uuid).map(|c| c.title.clone()))
                            .unwrap_or_else(|| "Heads-up".into());
                        let inner = hbox(8);
                        let t = label(&format!("✓ {text}"), &["bright", "small"]);
                        t.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        t.set_hexpand(true);
                        inner.append(&t);
                        inner.append(&label("fyi", &["dim", "small"]));
                        let b = ui::row_button(&inner, &["act", "choice", "slim-btn"]);
                        let tip = s
                            .card(uuid)
                            .map(|c| format!("Keep heads-up on: {}", c.title))
                            .unwrap_or_default();
                        b.set_tooltip_text(Some(&tip));
                        ui::does(&b, &quick_key(s, item));
                        let (tx, uuid) = (self.tx.clone(), uuid.clone());
                        b.connect_clicked(move |_| {
                            let _ = tx.send_blocking(Msg::Do(Action::Keep(uuid.clone())));
                        });
                        list.append(&b);
                    }
                }
            }
            well.append(&list);
        } else if let Some(call_id) = p.open_calls.first()
            && let Some(c) = s.card(call_id)
        {
            let opts = &c.options;
            well.append(&ui::wrapped(&c.title, &["small", "bright"], 2));
            for opt in opts.iter().take(2) {
                let b = gtk::Button::with_label(opt);
                b.add_css_class("act");
                b.add_css_class("choice");
                b.add_css_class("slim-btn");
                ui::does(&b, &format!("rule:{}:{opt}:{}", c.uuid, ui::asked(c)));
                if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    l.set_xalign(0.0);
                }
                let (tx, uuid, choice) = (self.tx.clone(), c.uuid.clone(), opt.clone());
                b.connect_clicked(move |_| {
                    let _ = tx.send_blocking(Msg::Do(Action::Rule(uuid.clone(), choice.clone())));
                });
                well.append(&b);
            }
        } else {
            well.append(&label("Nothing waiting for a ruling.", &["dim", "small"]));
        }
        card.append(&well);

        let foot = hbox(8);
        if p.room.open_calls > 0 {
            let txt = format!(
                "+{} open call{}",
                p.room.open_calls,
                if p.room.open_calls == 1 { "" } else { "s" }
            );
            let link = gtk::Button::with_label(&txt);
            link.add_css_class("ghost");
            link.add_css_class("link-btn");
            if let Some(call_id) = p.open_calls.first().cloned() {
                let tx = self.tx.clone();
                ui::does(&link, &format!("open:{call_id}"));
                link.connect_clicked(move |_| open(&tx, &call_id));
            }
            foot.append(&link);
        } else {
            foot.append(&label("all calls clear", &["dim", "small"]));
        }
        foot.append(&ui::spring());

        if !p.quick.is_empty() {
            let btn = gtk::Button::builder()
                .child(&keyed_small("Approve all", "a"))
                .build();
            btn.add_css_class("act");
            btn.add_css_class("pick");
            let items = p.quick.clone();
            let all: Vec<String> = items.iter().map(|q| quick_key(s, q)).collect();
            ui::does(&btn, &format!("approve:{}", all.join("\n")));
            let tx = self.tx.clone();
            btn.connect_clicked(move |_| {
                for item in &items {
                    match item {
                        QuickItem::Pick { uuid, option } => {
                            let _ = tx
                                .send_blocking(Msg::Do(Action::Rule(uuid.clone(), option.clone())));
                        }
                        QuickItem::HeadsUp { uuid } => {
                            let _ = tx.send_blocking(Msg::Do(Action::Keep(uuid.clone())));
                        }
                    }
                }
            });
            foot.append(&btn);
        }
        card.append(&foot);
        card
    }

    fn card_send(&self, s: &Snapshot, p: &NowPlan) -> gtk::Box {
        let card = vbox(10);
        card.add_css_class("now-card");
        card.add_css_class("go");

        let head = hbox(8);
        head.append(&label("▶ SEND AN AGENT", &["now-kicker", "go"]));
        head.append(&ui::spring());
        head.append(&label(
            if p.send.is_empty() { "busy" } else { "1 click" },
            &["dim", "small"],
        ));
        card.append(&head);

        let Some(top) = p.send.first() else {
            let well = vbox(6);
            well.add_css_class("now-well");
            well.set_vexpand(true);
            well.append(&label(
                "Every ready project is covered.",
                &["bright", "bold-text"],
            ));
            well.append(&label(
                "No idle project has ready work waiting for a session.",
                &["dim", "small"],
            ));
            card.append(&well);
            return card;
        };

        let title_box = vbox(2);
        title_box.append(&ui::project(&top.project));
        title_box
            .first_child()
            .into_iter()
            .for_each(|w| w.add_css_class("now-title"));
        let lead_title = top
            .lead
            .as_deref()
            .and_then(|u| s.card(u))
            .map(|c| c.title.as_str())
            .unwrap_or("Ready queue");
        let lt = label(lead_title, &["dim", "small"]);
        lt.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title_box.append(&lt);
        if let Some(uuid) = top.lead.clone() {
            let click = gtk::GestureClick::new();
            let tx = self.tx.clone();
            click.connect_released(move |_, _, _, _| open(&tx, &uuid));
            title_box.add_controller(click);
        }
        card.append(&title_box);

        let well = vbox(8);
        well.add_css_class("now-well");
        well.set_vexpand(true);
        let cars: Vec<(char, bool)> = top
            .cars
            .iter()
            .take(3)
            .map(|c| (c.priority, c.bug))
            .collect();
        let overflow = top.ready.saturating_sub(cars.len());
        let train = Canvas::new(
            0,
            ui::scaled(42.0),
            FreightCars {
                cars,
                overflow,
                yours: top.yours,
                held: top.held,
            },
            charts::freight_cars,
        );
        let tc = train.clone();
        self.plays.borrow_mut().push(Box::new(move || tc.play()));
        well.append(&train.area);

        if p.send.len() > 1 {
            let wrap_box = gtk::FlowBox::new();
            wrap_box.set_selection_mode(gtk::SelectionMode::None);
            wrap_box.set_max_children_per_line(3);
            wrap_box.set_row_spacing(4);
            wrap_box.set_column_spacing(4);
            wrap_box.set_hexpand(true);
            for m in p.send.iter().skip(1).take(3) {
                let inner = hbox(5);
                let dot_color = theme::current().project(&m.project).hex();
                inner.append(&ui::markup(
                    &format!(
                        "<span foreground=\"{dot_color}\">●</span> {} · {}",
                        ui::esc(&m.project),
                        m.ready
                    ),
                    &["small"],
                ));
                let pill = ui::row_button(&inner, &["row", "mini-pill"]);
                pill.set_tooltip_text(Some(&format!("Copy go line for {}", m.project)));
                ui::does(&pill, &format!("send:{}", m.project));
                let (root, tx, proj, trusted) = (
                    self.root.clone(),
                    self.tx.clone(),
                    m.project.clone(),
                    m.trusted,
                );
                pill.connect_clicked(move |_| send(&root, &tx, &proj, trusted));
                put(&wrap_box, &pill);
            }
            let row = vbox(4);
            row.append(&label("Also idle:", &["dim", "small"]));
            row.append(&wrap_box);
            well.append(&row);
        }
        card.append(&well);

        let foot = hbox(8);
        foot.append(&chip(&format!("{} ready", top.ready), "go"));
        foot.append(&ui::spring());
        let btn = gtk::Button::builder()
            .child(&keyed_small("Send", "g"))
            .build();
        btn.add_css_class("act");
        btn.add_css_class("go");
        ui::does(&btn, &format!("send:{}", top.project));
        let (root, tx, proj, trusted) = (
            self.root.clone(),
            self.tx.clone(),
            top.project.clone(),
            top.trusted,
        );
        btn.connect_clicked(move |_| send(&root, &tx, &proj, trusted));
        foot.append(&btn);
        card.append(&foot);
        card
    }

    fn card_hands(&self, s: &Snapshot, p: &NowPlan) -> gtk::Box {
        let card = vbox(10);
        card.add_css_class("now-card");
        card.add_css_class("caution");

        let top_card: Option<&Card> = p.hands.first().and_then(|u| s.card(u));
        let head = hbox(8);
        head.append(&label("■ YOUR HANDS", &["now-kicker", "caution"]));
        head.append(&ui::spring());
        let badge = match top_card {
            Some(c) if !c.frees.is_empty() => format!("frees {}", c.frees.len()),
            Some(_) => "unblocked".into(),
            None => "clear".into(),
        };
        head.append(&label(&badge, &["dim", "small"]));
        card.append(&head);

        let Some(c) = top_card else {
            let well = vbox(6);
            well.add_css_class("now-well");
            well.set_vexpand(true);
            well.append(&label(
                "No unblocked hands tasks.",
                &["bright", "bold-text"],
            ));
            well.append(&label(
                "Anything left on your desk is blocked on other work.",
                &["dim", "small"],
            ));
            card.append(&well);
            return card;
        };

        let title_box = vbox(3);
        title_box.append(&ui::wrapped(&c.title, &["now-title"], 2));
        let meta = hbox(6);
        meta.append(&ui::project(&c.project));
        if let Some(pri) = ui::priority(c.priority) {
            meta.append(&pri);
        }
        let since = c.started.unwrap_or(c.entry);
        let age_lbl = label(&format!("open {}", ui::age(s, c)), &["dim", "small"]);
        self.clocks.watch(&age_lbl, move |now| {
            format!("open {}", clock::span(now - since))
        });
        meta.append(&age_lbl);
        title_box.append(&meta);
        let click = gtk::GestureClick::new();
        let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
        click.connect_released(move |_, _, _, _| open(&tx, &uuid));
        title_box.add_controller(click);
        card.append(&title_box);

        let well = vbox(7);
        well.add_css_class("now-well");
        well.set_vexpand(true);
        if !c.frees.is_empty() {
            let names: Vec<String> = c
                .frees
                .iter()
                .filter_map(|u| s.card(u))
                .map(|f| f.title.clone())
                .collect();
            let shown: Vec<String> = names.iter().take(3).cloned().collect();
            let more = names.len().saturating_sub(3);
            let rail = Canvas::new(
                0,
                ui::scaled(62.0),
                MiniRail {
                    targets: shown,
                    more,
                },
                charts::mini_rail,
            );
            let rc = rail.clone();
            self.plays.borrow_mut().push(Box::new(move || rc.play()));
            well.append(&rail.area);
        } else {
            well.append(&label(
                "Standalone task, ready when you are.",
                &["dim", "small"],
            ));
        }
        if let Some(ch) = c.checks {
            let row = hbox(8);
            let segs = hbox(3);
            segs.set_hexpand(true);
            segs.set_valign(gtk::Align::Center);
            let total = ch.total.min(10);
            let done = ((ch.done as f64 / ch.total.max(1) as f64) * total as f64).round() as u16;
            for i in 0..total {
                let seg = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                seg.add_css_class("chk-seg");
                if i < done {
                    seg.add_css_class("on");
                }
                seg.set_hexpand(true);
                segs.append(&seg);
            }
            row.append(&segs);
            row.append(&label(
                &format!("{}/{} checks", ch.done, ch.total),
                &["dim", "small", "num"],
            ));
            well.append(&row);
        }
        card.append(&well);

        let foot = hbox(8);
        foot.append(&label("unblocked", &["dim", "small"]));
        foot.append(&ui::spring());
        let btn = gtk::Button::builder()
            .child(&keyed_small("Start", "s"))
            .build();
        btn.add_css_class("act");
        btn.add_css_class("caution");
        ui::does(&btn, &format!("start:{}", c.uuid));
        let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
        btn.connect_clicked(move |_| {
            let _ = tx.send_blocking(Msg::Do(Action::Start(uuid.clone())));
        });
        foot.append(&btn);
        card.append(&foot);
        card
    }

    fn render_ticker(&self, s: &Snapshot, p: &NowPlan) {
        ui::clear(&self.ticker);
        if p.hero.is_empty() || p.running.is_empty() {
            self.ticker.set_visible(false);
            return;
        }
        self.ticker.set_visible(true);

        let strip = hbox(10);
        strip.add_css_class("ticker");
        strip.append(&label("RUNNING", &["section-inline", "dim"]));

        let flow = gtk::FlowBox::new();
        flow.set_selection_mode(gtk::SelectionMode::None);
        flow.set_max_children_per_line(8);
        flow.set_row_spacing(4);
        flow.set_column_spacing(6);
        flow.set_hexpand(true);

        for run in &p.running {
            let Some(c) = s.card(&run.uuid) else { continue };
            let inner = hbox(6);
            let cls = if run.stale && !run.person {
                "burn"
            } else {
                "go"
            };
            inner.append(&label(
                if run.stale && !run.person {
                    "✕"
                } else {
                    "●"
                },
                &["lamp", cls],
            ));
            inner.append(&label(&c.project, &["bright", "small"]));
            let since = c.started.unwrap_or(c.entry);
            let age_lbl = label(&ui::age(s, c), &["num", "small", cls]);
            self.clocks
                .watch(&age_lbl, move |now| clock::span(now - since));
            inner.append(&age_lbl);
            let b = ui::row_button(&inner, &["row", "tick-pill"]);
            ui::does(&b, &format!("open:{}", c.uuid));
            if run.stale && !run.person {
                b.add_css_class("stale");
            }
            b.set_tooltip_text(Some(&c.title));
            let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
            b.connect_clicked(move |_| open(&tx, &uuid));
            put(&flow, &b);
        }
        strip.append(&flow);
        strip.append(&label("click any to open", &["dim", "small"]));
        self.ticker.append(&strip);
    }
}
