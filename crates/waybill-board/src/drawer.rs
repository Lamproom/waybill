//! The Desk drawer: a small layer-shell panel that opens from the bar icon.
//! What waits on the user, what it frees, and decisions answered in one
//! click, without going to the board.

use crate::shell::{CHANGED, Msg, PICK_REST, World};
use crate::theme;
use crate::ui::{self, chip, hbox, label, vbox};
use crate::views::Tx;
use bar_anchor::Anchor;
use bar_anchor::drawer::{self as shelf, Close, Opening, ToggleAction};
use bar_anchor::keys::{self, Nav, NavKeys};
use bar_anchor::widgets::{Footer, Header, Spark, Status, Tone};
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use waybill_core::clock;
use waybill_core::model::{Card, Snapshot};
use waybill_core::plan;
use waybill_core::say::{self, Action};

const WIDTH: f64 = 460.0;
/// How many days the sparkline shows.
const SPARK_DAYS: usize = 14;
/// How often the list is read again while the drawer is open.
const REREAD: Duration = Duration::from_secs(60);

pub struct Drawer {
    /// The layer surface, its placing, its motion and the click outside.
    shelf: Rc<shelf::Drawer>,
    #[cfg(test)]
    panel: gtk::Box,
    header: Header,
    headline: gtk::Label,
    scroll: gtk::ScrolledWindow,
    list: gtk::Box,
    /// The cards showing, top to bottom, for the keys.
    rows: RefCell<Vec<Row>>,
    spark: Spark,
    today: gtk::Label,
    footer: Footer,
    snap: RefCell<Rc<Snapshot>>,
    world: Rc<World>,
    tx: Tx,
    wake: mpsc::Sender<()>,
    dirty: Arc<AtomicBool>,
}

/// A card in the drawer: its row, and the options its digit keys settle on.
struct Row {
    uuid: String,
    button: gtk::Button,
    options: Vec<String>,
    /// What they answer.
    asked: String,
    /// When either last changed under the user.
    turned: Option<Instant>,
}

/// How many of a decision's options the drawer offers.
const OPTIONS: usize = 3;

/// Opens the board on a card, as its own window.
fn open_board(uuid: Option<&str>) {
    let board = std::env::current_exe().unwrap_or_else(|_| "waybill-board".into());
    let mut c = std::process::Command::new(board);
    if let Some(u) = uuid {
        c.args(["--card", u]);
    }
    // Waited for, or each click would leave a zombie behind.
    if let Ok(mut child) = c.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

impl Drawer {
    pub fn new(
        app: &gtk::Application,
        tx: Tx,
        world: World,
        wake: mpsc::Sender<()>,
        dirty: Arc<AtomicBool>,
        alone: bool,
    ) -> Rc<Drawer> {
        let panel = vbox(10);
        panel.add_css_class("panel");
        // The lamp, the name over the roster's tally, and the way to the
        // board.
        let header = Header::new("WAYBILL");
        let open_btn = hbox(6);
        open_btn.append(&label("Open board", &[]));
        open_btn.append(&label("b", &["key"]));
        let board = gtk::Button::builder().child(&open_btn).build();
        board.add_css_class("act");
        board.set_valign(gtk::Align::Center);
        header.root.append(&board);
        panel.append(&header.root);

        let headline = ui::wrapped("", &["headline"], 3);
        panel.append(&headline);
        let list = vbox(6);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(ui::scaled(520.0))
            .child(&list)
            .build();
        panel.append(&scroll);

        let tile = hbox(12);
        tile.add_css_class("tile");
        tile.add_css_class("drawer-spark");
        // Finished per day, two weeks.
        let spark = Spark::new(ui::scaled(32.0));
        spark.set_status(Status::Go);
        spark.set_slots(SPARK_DAYS);
        let area = spark.widget();
        area.set_hexpand(false);
        area.set_content_width(ui::scaled(150.0));
        area.set_valign(gtk::Align::Center);
        let today = ui::wrapped("", &["small"], 2);
        tile.append(area);
        tile.append(&today);
        panel.append(&tile);
        let footer = Footer::new();
        panel.append(footer.widget());

        // A screenshot is a plain window the panel is centered in, as tall
        // as the window lets it be, and leaves the other apps' drawers alone.
        let options = shelf::Options {
            layer: !alone && shelf::layer_shell_available(),
            plain_size: (WIDTH as i32 + 120, 900),
            join_drawers: !alone,
            width: WIDTH,
            max_height: if alone { 1.0 } else { 0.8 },
            ..shelf::Options::new("waybill", "Waybill")
        };
        let shelf = shelf::Drawer::new(app, &panel, options);
        let d = Rc::new(Drawer {
            shelf,
            #[cfg(test)]
            panel,
            header,
            headline,
            scroll,
            list,
            rows: RefCell::default(),
            spark,
            today,
            footer,
            snap: RefCell::new(Rc::new(Snapshot::default())),
            world: Rc::new(world),
            tx,
            wake,
            dirty,
        });
        let w = Rc::downgrade(&d);
        d.shelf.on_close(move |why| {
            if std::env::var_os("WAYBILL_TRACE").is_some() {
                eprintln!("waybill-board: drawer closes ({why:?})");
            }
            // What the last action said belongs to that opening.
            if let Some(d) = w.upgrade() {
                d.footer.end_toast();
            }
        });
        // While it is open, the list is read again each minute so "held
        // 12 min" keeps counting; closed, only a change to it is read.
        let wake = d.wake.clone();
        d.shelf.every(REREAD, move || {
            let _ = wake.send(());
        });
        let w = Rc::downgrade(&d);
        board.connect_clicked(move |_| {
            open_board(None);
            if let Some(d) = w.upgrade() {
                d.shelf.close(Close::Asked);
            }
        });
        // The shared keys: Esc closes; `b` opens the full board. The arrows
        // (or j and k) walk the cards, Enter opens the one they are on, and
        // a digit settles it.
        let w = Rc::downgrade(&d);
        keys::attach(d.shelf.window(), move |press| {
            let Some(d) = w.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if press.nav(NavKeys::default()) == Some(Nav::Close) {
                d.shelf.close(Close::Escape);
                return glib::Propagation::Stop;
            }
            if ui::press_button(d.shelf.window(), press.key, press.fresh) {
                return glib::Propagation::Stop;
            }
            use gtk::gdk::Key;
            let step = match press.key {
                Key::Down | Key::KP_Down | Key::j => Some(1),
                Key::Up | Key::KP_Up | Key::k => Some(-1),
                _ => None,
            };
            if let Some(step) = step {
                d.step(step);
                return glib::Propagation::Stop;
            }
            let ch = press.key.to_unicode().filter(|_| press.fresh);
            if ch == Some('b') {
                open_board(None);
                d.shelf.close(Close::Asked);
                return glib::Propagation::Stop;
            }
            if let Some(n) = ch.and_then(|c| c.to_digit(10))
                && d.settle(n as usize)
            {
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        d
    }

    pub fn set_desk(&self, desk: Option<Arc<waybill_core::agent::Desk>>) {
        self.world.desk.replace(desk);
    }

    /// The row the keyboard is on.
    fn on_row(&self) -> Option<usize> {
        self.rows.borrow().iter().position(|r| r.button.has_focus())
    }

    /// Moves the keyboard to the next row, or the one before.
    fn step(&self, by: isize) {
        let rows = self.rows.borrow();
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let to = match self.on_row() {
            Some(i) => i.saturating_add_signed(by).min(last),
            None if by > 0 => 0,
            None => last,
        };
        rows[to].button.grab_focus();
        // GTK draws the focus ring only once a key has moved it.
        self.window().set_focus_visible(true);
    }

    /// Settles the decision the keyboard is on with its option `n`, counted
    /// from 1. Never one it is not on: a stray digit writes nothing.
    fn settle(&self, n: usize) -> bool {
        let Some(at) = self.on_row() else {
            return false;
        };
        let rows = self.rows.borrow();
        let Some(choice) = n.checked_sub(1).and_then(|i| rows[at].options.get(i)) else {
            return false;
        };
        if rows[at].turned.is_some_and(|t| t.elapsed() < PICK_REST) {
            self.footer.toast(CHANGED, Tone::Info, Tone::Info.lasts());
            return true;
        }
        let rule = Action::Rule(rows[at].uuid.clone(), choice.clone());
        let _ = self.tx.send_blocking(Msg::Do(rule));
        true
    }

    pub fn window(&self) -> &gtk::ApplicationWindow {
        self.shelf.window()
    }

    pub fn open_flag(&self) -> Arc<AtomicBool> {
        self.shelf.open_flag()
    }

    pub fn enable_idle_exit(
        &self,
        app: &gtk::Application,
        default_timeout: Duration,
        can_exit: impl Fn() -> bool + 'static,
    ) {
        self.shelf.enable_idle_exit(app, default_timeout, can_exit);
    }

    pub fn handle(self: &Rc<Self>, msg: Msg) {
        match msg {
            Msg::Snapshot(s) => {
                let s = Snapshot::after(&self.snap.borrow(), *s);
                *self.snap.borrow_mut() = Rc::new(s);
                if self.shelf.is_open() {
                    self.render();
                }
            }
            Msg::Toggle(anchor) => {
                if std::env::var_os("WAYBILL_TRACE").is_some() {
                    eprintln!(
                        "waybill-board: toggle, {} an anchor, drawer was {}",
                        if anchor.is_some() { "with" } else { "without" },
                        if self.shelf.is_open() {
                            "open"
                        } else {
                            "closed"
                        }
                    );
                }
                match self.shelf.toggle(true) {
                    ToggleAction::Hide => {
                        self.shelf.close(Close::Asked);
                    }
                    ToggleAction::Open | ToggleAction::Switch => self.show(anchor),
                    ToggleAction::Ignore => {}
                }
            }
            Msg::Show(anchor) => {
                if !self.shelf.is_open() {
                    self.show(anchor);
                }
            }
            Msg::Open(uuid) => {
                open_board(Some(&uuid));
                self.shelf.close(Close::Asked);
            }
            Msg::Do(action) | Msg::Submit(action, _) => self.act(action),
            Msg::RunFeed(action) => {
                if self.world.demo {
                    self.footer.toast(
                        "Demo mode: external action skipped.",
                        Tone::Info,
                        Tone::Info.lasts(),
                    );
                } else {
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        let res =
                            waybill_core::feeds::run_action(&action).map_err(|e| format!("{e:#}"));
                        let _ = tx.send_blocking(Msg::Did(res, None));
                    });
                    self.shelf.close(Close::Asked);
                }
            }
            Msg::Did(result, _) => {
                match result {
                    Ok(said) => self.footer.toast(&said, Tone::Info, Tone::Info.lasts()),
                    Err(e) => self.footer.toast(&e, Tone::Error, Tone::Error.lasts()),
                }
                let _ = self.wake.send(());
            }
            Msg::Restyle => {
                crate::app::restyle();
                self.scroll.set_max_content_height(ui::scaled(520.0));
                self.spark.widget().set_content_width(ui::scaled(150.0));
                self.spark.widget().set_content_height(ui::scaled(32.0));
                self.render();
            }
            Msg::Close => {
                self.shelf.close(Close::Asked);
            }
            Msg::OtherDrawerOpened => {
                self.shelf.close(Close::OtherDrawer);
            }
            Msg::Reopen
            | Msg::Refresh
            | Msg::Place(..)
            | Msg::New(_)
            | Msg::Present(_)
            | Msg::Said(_) => {}
        }
    }

    fn act(&self, action: Action) {
        let Some(desk) = self.world.desk() else {
            let why = "This list is read-only here; nothing was written.";
            self.footer.toast(why, Tone::Error, Tone::Error.lasts());
            return;
        };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = say::perform(&desk, action, clock::now()).map_err(|e| format!("{e:#}"));
            let _ = tx.send_blocking(Msg::Did(result, None));
        });
    }

    fn render(&self) {
        let s = self.snap.borrow().clone();
        if s.now == 0 {
            // Nothing has been read yet: an empty list would look calm.
            self.header.set_tone(Status::Idle, "");
            self.header.set_sub("");
            self.headline.set_label("Reading the list…");
            self.today.set_label("");
            self.footer.set_hints(&[("Esc", "close")]);
            return;
        }
        let pal = theme::current();
        let p = &s.pulse;
        let lamp = waybill_core::lamp::lamp(&s);
        self.header.set_tone(ui::lamp_status(lamp.state), "");
        // What the roster would say: where an agent can go, and what waits.
        let roster = plan::roster(&s);
        self.header.set_sub(&roster.tally());
        self.header
            .sub
            .set_tooltip_text(waybill_core::lamp::send_line_from(&roster).as_deref());
        let head = plan::headline(&s);
        let mut text = match &s.error {
            Some(e) => ui::esc(&format!("The task list could not be read: {e}")),
            None => ui::esc(&head.count),
        };
        if let Some(broke) = &head.broke {
            text = format!(
                "<span foreground=\"{}\" weight=\"bold\">{}</span> {text}",
                pal.bad.hex(),
                ui::esc(broke)
            );
        }
        if let Some(holding) = &head.holding {
            text.push_str(&format!(
                " <span foreground=\"{}\">{}</span>",
                pal.warn.hex(),
                ui::esc(holding)
            ));
        }
        self.headline.set_markup(&text);

        // Read again under the keyboard, it stays on the row or the option it
        // was on. When that one is gone the keyboard is on nothing: on the
        // next row, the digit meant for this one would settle that.
        let place = ui::Place::of(&self.scroll, None);
        let before = self.rows.take();
        ui::clear(&self.list);
        let drawer = plan::drawer(&s);
        // Alarms first: something broke, and it is not on the user's lane.
        for c in &drawer.alarms {
            self.list.append(&self.row(&s, c, &before));
        }
        // Ephemeral external blockers (Signal Box touch prompts, GitHub inbox, custom feeds).
        for q in s.queue.iter().take(2) {
            let line = hbox(8);
            let tone = if q.urgent { "stop" } else { "accent" };
            line.append(&chip(&q.source_label, tone));
            let title = label(&q.title, &["row-title"]);
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            title.set_hexpand(true);
            line.append(&title);
            line.append(&label(
                &format!("~{}m", q.est_mins),
                &["dim", "small", "num"],
            ));
            let b = ui::row_button(&line, &["row"]);
            if let Some(action) = q.action.clone() {
                let tx = self.tx.clone();
                b.set_tooltip_text(Some(&q.action_label));
                b.connect_clicked(move |_| {
                    let _ = tx.send_blocking(Msg::RunFeed(action.clone()));
                });
            }
            self.list.append(&b);
        }
        // Then decisions: they are the ones a click here can settle.
        for c in &drawer.decisions {
            self.list.append(&self.row(&s, c, &before));
            let options = &c.options;
            let why = match c.why.as_deref() {
                Some(w) if c.pick.is_some() => Some(format!("Why the pick: {w}")),
                Some(o) if c.left_open => Some(format!("Left to you: {o}")),
                _ => None,
            };
            if let Some(w) = why {
                self.list
                    .append(&ui::wrapped(&w, &["small", "why", "drawer-why"], 2));
            }
            if !options.is_empty() {
                let shown: Vec<&String> = options.iter().take(OPTIONS).collect();
                let fits_row = shown.len() <= 2 && shown.iter().all(|o| o.chars().count() <= 22);
                let strip = if fits_row { hbox(6) } else { vbox(5) };
                strip.add_css_class("options");
                for option in shown {
                    let b = gtk::Button::with_label(option);
                    b.add_css_class("act");
                    b.add_css_class(if c.pick.as_ref() == Some(option) {
                        "pick"
                    } else {
                        "choice"
                    });
                    if !fits_row {
                        b.set_halign(gtk::Align::Fill);
                    }
                    if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        if fits_row {
                            l.set_max_width_chars(24);
                        } else {
                            l.set_xalign(0.0);
                            l.set_max_width_chars(46);
                        }
                    }
                    b.set_tooltip_text(Some(option));
                    let what = format!("{}:{option}:{}", c.uuid, ui::asked(c));
                    ui::named(&b, "option", &what);
                    let (tx, uuid, choice) = (self.tx.clone(), c.uuid.clone(), option.clone());
                    b.connect_clicked(move |_| {
                        let _ =
                            tx.send_blocking(Msg::Do(Action::Rule(uuid.clone(), choice.clone())));
                    });
                    strip.append(&b);
                }
                self.list.append(&strip);
            }
        }
        for c in &drawer.rest {
            self.list.append(&self.row(&s, c, &before));
        }
        if drawer.more > 0 {
            self.list.append(&label(
                &format!("and {} more on the board", drawer.more),
                &["dim", "small"],
            ));
        }

        let rows = self.rows.borrow();
        let mut hints = vec![("Esc", "close")];
        if rows.iter().any(|r| !r.options.is_empty()) {
            hints.insert(0, ("1-3", "settle"));
        }
        if !rows.is_empty() {
            hints.splice(0..0, [("\u{2191}\u{2193}", "pick"), ("Enter", "open")]);
        }
        self.footer.set_hints(&hints);
        place.restore();

        let n = p.days.len();
        let done: Vec<f64> = p
            .days
            .iter()
            .skip(n.saturating_sub(SPARK_DAYS))
            .map(|d| d.done as f64)
            .collect();
        self.spark.set(&done, None);
        let dropped = match p.dropped_week.total() {
            0 => String::new(),
            n => format!(" {n} dropped."),
        };
        self.today.set_label(&format!(
            "{} finished today, {} this week.{dropped} {} added.",
            p.lanes.done, p.done_week, p.added_week
        ));
    }

    fn row(&self, s: &Snapshot, c: &Card, before: &[Row]) -> gtk::Button {
        let line = hbox(10);
        let badge = vbox(0);
        badge.add_css_class("d-mark");
        badge.set_valign(gtk::Align::Center);
        let sz = ui::scaled(32.0);
        badge.set_size_request(sz, sz);
        let mark = if c.alarm {
            label("●", &["stop"])
        } else if !c.frees.is_empty() {
            label(&c.frees.len().to_string(), &["big", "num", "caution"])
        } else if c.decision {
            label("◆", &["violet"])
        } else {
            label("■", &["caution", "small"])
        };
        mark.set_vexpand(true);
        mark.set_valign(gtk::Align::Center);
        mark.set_xalign(0.5);
        badge.append(&mark);
        line.append(&badge);
        let mid = vbox(2);
        mid.set_hexpand(true);
        let title = label(&c.title, &["row-title"]);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        mid.append(&title);
        let meta = hbox(6);
        meta.append(&ui::project(&c.project));
        if let Some(p) = ui::priority(c.priority) {
            meta.append(&p);
        }
        if c.decision {
            meta.append(&chip("decision", "violet"));
        }
        mid.append(&meta);
        if !c.frees.is_empty() {
            let names: Vec<&str> = c
                .frees
                .iter()
                .filter_map(|u| s.card(u))
                .map(|f| f.title.as_str())
                .collect();
            if !names.is_empty() {
                let then = label(&format!("then: {}", names.join(" · ")), &["dim", "small"]);
                then.set_ellipsize(gtk::pango::EllipsizeMode::End);
                mid.append(&then);
            }
        }
        line.append(&mid);
        let b = ui::row_button(&line, &["row"]);
        b.set_tooltip_text(Some("Open it on the board"));
        ui::named(&b, "row", &c.uuid);
        let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
        b.connect_clicked(move |_| {
            let _ = tx.send_blocking(Msg::Open(uuid.clone()));
        });
        let options: Vec<String> = match c.decision {
            true => c.options.iter().take(OPTIONS).cloned().collect(),
            false => vec![],
        };
        let asked = ui::asked(c);
        let turned = match before.iter().find(|r| r.uuid == c.uuid) {
            Some(r) if r.options != options || r.asked != asked => Some(Instant::now()),
            Some(r) => r.turned,
            None => None,
        };
        self.rows.borrow_mut().push(Row {
            uuid: c.uuid.clone(),
            button: b.clone(),
            options,
            asked,
            turned,
        });
        b
    }

    fn show(self: &Rc<Self>, anchor: Option<Anchor>) {
        let opening = self.shelf.open(anchor, |_| self.render());
        if opening == Opening::Fresh {
            let was_dirty = self.dirty.swap(false, Ordering::AcqRel);
            let snap = self.snap.borrow();
            let now = clock::now();
            // Before the first reading arrives, it is already on its way.
            let needs_read = was_dirty
                || snap.now != 0 && (snap.error.is_some() || snap.outdated(now))
                || (snap.now != 0
                    && self.world.live
                    && waybill_core::claim::any_changed(
                        &snap,
                        &waybill_core::claim::list(),
                        waybill_core::claim::boot_time(),
                        now,
                    ));
            if needs_read {
                let _ = self.wake.send(());
            }
        }
    }

    /// Gives the mouse binds back and quits: every way out goes here.
    pub fn quit(&self, app: &gtk::Application) {
        self.shelf.quit(app);
    }

    /// Draws the panel into a PNG, then quits.
    pub fn shoot(self: &Rc<Self>, out: String, app: gtk::Application) {
        self.show(None);
        self.shelf
            .shoot(PathBuf::from(out), Duration::from_millis(1300), app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stylesheet_has_no_hex_colors() {
        assert_eq!(
            bar_anchor::kit::has_hex_color(include_str!("style.css")),
            None,
            "style.css must use only @ba_* tokens"
        );
    }

    #[test]
    #[ignore = "requires an isolated display (xvfb-run / broadway)"]
    fn drawer_audit_fits_width_and_font_floor() {
        if gtk::init().is_err() {
            return;
        }
        let app = gtk::Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        let _ = app.register(None::<&gtk::gio::Cancellable>);
        let ctx = glib::MainContext::default();
        let pump = |ms: u64| {
            let done = Rc::new(std::cell::Cell::new(false));
            let d = done.clone();
            glib::timeout_add_local_once(Duration::from_millis(ms), move || d.set(true));
            while !done.get() {
                ctx.iteration(true);
            }
        };
        let Some(display) = gtk::gdk::Display::default() else {
            return;
        };
        for (scale_name, scale, is_large) in [
            ("default", bar_anchor::config::Scale::Default, false),
            ("large", bar_anchor::config::Scale::Large, true),
        ] {
            let bcfg = bar_anchor::config::Config {
                scale,
                ..bar_anchor::config::Config::default()
            };
            let prov = gtk::CssProvider::new();
            if is_large {
                prov.load_from_string(&bar_anchor::look::base_css_for(&bcfg));
                gtk::style_context_add_provider_for_display(
                    &display,
                    &prov,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 5,
                );
            }
            let (tx, _rx) = async_channel::unbounded();
            let (wake, _wake_rx) = mpsc::channel();
            let d = Drawer::new(
                &app,
                tx,
                World {
                    live: false,
                    demo: true,
                    desk: RefCell::new(None),
                },
                wake,
                Arc::new(AtomicBool::new(false)),
                true,
            );
            crate::app::install_look(d.shelf.window());
            if is_large {
                d.shelf.window().add_css_class("scale-large");
            }
            d.shelf.window().present();
            pump(40);
            let cap = bcfg.effective_width(WIDTH).round() as i32;
            let floor = bar_anchor::kit::DEFAULT_FONT_FLOOR_PX * scale.factor();
            bar_anchor::kit::assert_width_fit(&d.panel, cap, scale_name);
            bar_anchor::kit::assert_font_floor(&d.panel, floor, scale_name);
            d.shelf.window().destroy();
            if is_large {
                gtk::style_context_remove_provider_for_display(&display, &prov);
            }
        }
    }
}
