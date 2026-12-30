//! The window: a header with the lamp and tabs, the five views, the card
//! pane sliding in from the right, and a footer with what the view is for,
//! what just happened and the `/` line.

use crate::charts;
use crate::detail::Detail;
use crate::ui::{self, hbox, label, vbox};
use crate::views::board::BoardView;
use crate::views::desk::DeskView;
use crate::views::lines::LinesView;
use crate::views::log::LogView;
use crate::views::now::NowView;
use crate::views::pulse::PulseView;
use crate::views::{Tab, Tx};
use bar_anchor::keys::{self, Nav, NavKeys, Press};
use bar_anchor::widgets::{Notice, Spark, Status, Tone, set_status};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use waybill_core::agent::Desk;
use waybill_core::clock;
use waybill_core::model::{Card, Snapshot};
use waybill_core::say::Command;
use waybill_core::say::{self, Action};

pub enum Msg {
    Snapshot(Box<Snapshot>),
    /// Open the card with this uuid.
    Open(String),
    /// Show the open card again, dropping whatever was being typed.
    Reopen,
    /// Draw the open card again if it has changed since.
    Refresh,
    Close,
    /// The config changed: the font may have.
    Restyle,
    Do(Action),
    /// Run an external queue card's direct action (URL, path, or command).
    RunFeed(waybill_core::feeds::FeedAction),
    /// Run an action typed into the pane's form with this number.
    Submit(Action, u64),
    /// What an action came back with, and the form it came from.
    Did(Result<String, String>, Option<u64>),
    /// A line for the footer that changed nothing in the list.
    Said(String),
    /// Open the new-task form with this title.
    New(String),
    /// Another `waybill-board` was started: come forward, on this card.
    Present(Option<String>),
    /// Show or hide the drawer, at this anchor (the drawer only).
    Toggle(Option<bar_anchor::Anchor>),
    /// Open the drawer at this anchor, if it is not open (the drawer only).
    Show(Option<bar_anchor::Anchor>),
    /// Where the live list is: what writes to it, the folders to watch, the
    /// taskrc that names them, and who to tell once they are watched. Handled
    /// before either face sees it.
    Place(
        Option<Arc<Desk>>,
        Vec<std::path::PathBuf>,
        std::path::PathBuf,
        mpsc::Sender<()>,
    ),
    /// Another app's drawer opened: close this one (the drawer only).
    OtherDrawerOpened,
}

/// Where the board's tasks live. `desk` is `None` for the demo list, for a
/// saved snapshot, and while the config will not load: nothing can be
/// written to those.
pub struct World {
    /// The user's own list, which changes under the board.
    pub live: bool,
    pub desk: RefCell<Option<Arc<Desk>>>,
    pub demo: bool,
}

impl World {
    pub fn note(&self, card: &Card) -> Option<String> {
        if self.demo {
            return Some(waybill_core::demo::note(&card.title));
        }
        let desk = self.desk()?;
        waybill_core::act::read_note(desk.notes.as_ref()?, &card.uuid)
    }

    pub fn title_limit(&self) -> usize {
        self.desk().map(|d| d.cfg.lint.title).unwrap_or(50)
    }

    pub fn desk(&self) -> Option<Arc<Desk>> {
        self.desk.borrow().clone()
    }
}

type Run = Rc<dyn Fn()>;

/// How many days the header's sparkline shows.
const SPARK_DAYS: usize = 14;

/// How long what Enter would do has to stand before Enter does it, so that
/// a second press lands on nothing the user has not seen.
pub const PICK_REST: Duration = Duration::from_millis(500);
/// Said when a key would do something else than it did a moment ago.
pub const CHANGED: &str = "That just changed. Press it again if you still mean it.";

pub struct Shell {
    pub window: gtk::ApplicationWindow,
    page: gtk::Box,
    stack: gtk::Stack,
    tabs: Vec<gtk::Button>,
    now: Rc<NowView>,
    board: Rc<BoardView>,
    desk: DeskView,
    lines: LinesView,
    log: LogView,
    pulse: PulseView,
    detail: Rc<Detail>,
    reveal: gtk::Revealer,
    lamp: gtk::Label,
    counts: gtk::Label,
    today: gtk::Label,
    spark: Spark,
    /// Why the list could not be read, across the top.
    banner: gtk::Label,
    question: gtk::Label,
    /// What the last action said, for a few seconds.
    toast: Notice,
    line: gtk::Entry,
    found: gtk::Popover,
    found_list: gtk::Box,
    found_runs: RefCell<Vec<Run>>,
    snap: RefCell<Rc<Snapshot>>,
    tab: Cell<Tab>,
    stale: RefCell<[bool; Tab::ALL.len()]>,
    opened: RefCell<Option<String>>,
    /// When what Enter would do last changed: a card opened or was drawn
    /// again, something was sent or came back, or Now has another move.
    since: Cell<Instant>,
    world: Rc<World>,
    tx: Tx,
    /// Asks the loader to reread the list now.
    wake: mpsc::Sender<()>,
}

fn keyed(text: &str, key: &str) -> gtk::Box {
    let inner = hbox(7);
    inner.append(&label(text, &[]));
    inner.append(&label(key, &["key"]));
    inner
}

impl Shell {
    pub fn new(
        app: &gtk::Application,
        tx: Tx,
        world: World,
        wake: mpsc::Sender<()>,
        size: (i32, i32),
    ) -> Rc<Shell> {
        let world = Rc::new(world);
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Waybill")
            .default_width(size.0)
            .default_height(size.1)
            .build();

        let page = vbox(0);
        page.add_css_class("page");
        // The keyboard rests here when nothing else has it: a box takes no
        // focus unless it is told to.
        page.set_focusable(true);

        // Header: who we are and how things stand, the tabs, today.
        // The two ends share what room the tabs leave, and give it up when
        // the window is narrow.
        let header = hbox(16);
        header.add_css_class("header");
        let brand = hbox(10);
        brand.set_hexpand(true);
        let lamp = label("●", &["lamp", "go"]);
        brand.append(&lamp);
        brand.append(&label("WAYBILL", &["brand"]));
        let counts = label("", &["dim"]);
        counts.set_ellipsize(gtk::pango::EllipsizeMode::End);
        brand.append(&counts);
        header.append(&brand);

        let tab_box = hbox(2);
        tab_box.add_css_class("tabs");
        let mut tabs = Vec::new();
        for (i, tab) in Tab::ALL.into_iter().enumerate() {
            let b = gtk::Button::builder()
                .child(&keyed(tab.name(), &i.to_string()))
                .build();
            b.set_tooltip_text(Some(tab.question()));
            // Clicked, it leaves the keyboard to the page it shows.
            b.set_focus_on_click(false);
            tab_box.append(&b);
            tabs.push(b);
        }
        header.append(&tab_box);

        let right = hbox(10);
        right.set_hexpand(true);
        right.append(&ui::spring());
        // As wide as each other, so the tabs stay in the middle.
        let ends = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        ends.add_widget(&brand);
        ends.add_widget(&right);
        let spark = Spark::new(ui::scaled(24.0));
        spark.set_status(Status::Go);
        spark.set_slots(SPARK_DAYS);
        let area = spark.widget();
        area.set_hexpand(false);
        area.set_content_width(ui::scaled(72.0));
        area.set_valign(gtk::Align::Center);
        area.set_tooltip_text(Some("Finished per day, two weeks"));
        right.append(area);
        let today = label("", &["dim", "num"]);
        today.set_ellipsize(gtk::pango::EllipsizeMode::End);
        today.set_tooltip_text(Some("Finished today"));
        right.append(&today);
        let new = gtk::Button::builder().child(&keyed("New", "n")).build();
        new.add_css_class("act");
        new.set_focus_on_click(false);
        let t = tx.clone();
        new.connect_clicked(move |_| {
            let _ = t.send_blocking(Msg::New(String::new()));
        });
        right.append(&new);
        header.append(&right);
        page.append(&header);

        let banner = ui::wrapped("", &["banner"], 4);
        banner.set_visible(false);
        page.append(&banner);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(160);
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        let now = NowView::new(tx.clone());
        let board = BoardView::new(tx.clone());
        let desk = DeskView::new(tx.clone());
        let lines = LinesView::new(tx.clone());
        let log = LogView::new(tx.clone());
        let pulse = PulseView::new();
        stack.add_named(&now.root, Some(Tab::Now.id()));
        stack.add_named(&board.root, Some(Tab::Board.id()));
        stack.add_named(&desk.root, Some(Tab::Desk.id()));
        stack.add_named(&lines.root, Some(Tab::Lines.id()));
        stack.add_named(&log.root, Some(Tab::Log.id()));
        stack.add_named(&pulse.root, Some(Tab::Pulse.id()));

        // The card pane slides over the right edge of the view, so opening
        // a card never reflows the board under it.
        let detail = Detail::new(tx.clone(), world.clone());
        let reveal = gtk::Revealer::new();
        reveal.set_transition_type(gtk::RevealerTransitionType::SlideLeft);
        // A screenshot is one frame: the pane must already be there.
        reveal.set_transition_duration(if charts::animated() { 220 } else { 0 });
        reveal.set_child(Some(&detail.root));
        reveal.set_halign(gtk::Align::End);
        let middle = gtk::Overlay::new();
        middle.add_css_class("middle");
        middle.set_child(Some(&stack));
        middle.add_overlay(&reveal);
        page.append(&middle);

        let footer = hbox(14);
        footer.add_css_class("footer");
        let question = label("", &["question"]);
        question.set_ellipsize(gtk::pango::EllipsizeMode::End);
        footer.append(&question);
        // The toast hides while it has nothing to say; its room stays.
        let toast = Notice::new();
        let said = toast.widget();
        said.set_wrap(false);
        said.set_ellipsize(gtk::pango::EllipsizeMode::End);
        said.set_hexpand(true);
        said.set_xalign(1.0);
        let room = hbox(0);
        room.set_hexpand(true);
        room.append(said);
        footer.append(&room);
        let line = gtk::Entry::new();
        line.add_css_class("prompt");
        line.set_width_chars(38);
        line.set_placeholder_text(Some("/  find a card, or say what to do"));
        footer.append(&line);
        for (key, what) in [("Tab", "views"), ("Esc", "close")] {
            let hint = hbox(6);
            hint.append(&label(key, &["key"]));
            hint.append(&label(what, &["dim"]));
            footer.append(&hint);
        }
        page.append(&footer);
        window.set_child(Some(&page));

        let found = gtk::Popover::new();
        found.set_parent(&line);
        found.set_autohide(false);
        found.set_has_arrow(false);
        found.set_position(gtk::PositionType::Top);
        found.set_can_focus(false);
        found.add_css_class("found");
        let found_list = vbox(2);
        found.set_child(Some(&found_list));

        let shell = Rc::new(Shell {
            window,
            page,
            stack,
            tabs,
            now,
            board,
            desk,
            lines,
            log,
            pulse,
            detail,
            reveal,
            lamp,
            counts,
            today,
            spark,
            banner,
            question,
            toast,
            line,
            found,
            found_list,
            found_runs: RefCell::new(vec![]),
            snap: RefCell::new(Rc::new(Snapshot::default())),
            tab: Cell::new(Tab::Now),
            stale: RefCell::new([true; Tab::ALL.len()]),
            opened: RefCell::new(None),
            since: Cell::new(Instant::now()),
            world,
            tx,
            wake,
        });

        for (tab, button) in Tab::ALL.into_iter().zip(&shell.tabs) {
            let weak = Rc::downgrade(&shell);
            button.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.set_tab(tab);
                }
            });
        }
        shell.connect_line();
        shell.connect_keys();
        shell.set_tab(Tab::Now);
        shell.page.grab_focus();
        if !crate::charts::STILL.load(std::sync::atomic::Ordering::Relaxed) && shell.world.live {
            let weak = Rc::downgrade(&shell);
            glib::timeout_add_local(Duration::from_secs(60), move || {
                let Some(s) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                s.tick();
                glib::ControlFlow::Continue
            });
        }
        shell
    }

    /// The keyboard is on a box to tick, which Enter ticks.
    fn on_a_check(&self) -> bool {
        ui::focus_of(&self.page).is_some_and(|w| w.is::<gtk::CheckButton>())
    }

    /// Takes the keyboard off whatever had it: to the pane while one is
    /// open, else to the page.
    fn rest(&self) {
        let opened = self.opened.borrow().clone();
        match opened.as_deref() {
            // The new-task form has its own field for the keyboard.
            Some("") => self.detail.focus_title(),
            Some(_) => {
                self.detail.root.grab_focus();
            }
            None => {
                self.page.grab_focus();
            }
        }
    }

    /// Whether what Enter would do is still too new for it.
    fn unsettled(&self) -> bool {
        let turned = self.now.turned().filter(|_| self.tab.get() == Tab::Now);
        self.since
            .get()
            .max(turned.unwrap_or(self.since.get()))
            .elapsed()
            < PICK_REST
    }

    /// The drawers' shared keys (bar-anchor's `keys`): Esc steps back out
    /// of the card pane, then closes the window; Tab, Shift+Tab and 1 to 5
    /// switch views; `/` goes to the line. The letters are the card's and
    /// the view's own, and Enter takes a decision's pick.
    fn connect_keys(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        keys::attach(&self.window, move |press| match weak.upgrade() {
            Some(s) => s.key(press),
            None => glib::Propagation::Proceed,
        });
    }

    fn key(self: &Rc<Self>, press: Press) -> glib::Propagation {
        let stop = glib::Propagation::Stop;
        // Tab 0 (`Now`) keeps keys 1-5 on Board..Pulse so existing muscle
        // memory stays intact without touching bar-anchor.
        if press.fresh
            && !press.in_entry
            && !keys::chord(press.mods)
            && matches!(press.key, gdk::Key::_0 | gdk::Key::KP_0)
        {
            self.set_tab(Tab::Now);
            return stop;
        }
        let nav = press.nav(NavKeys {
            tabs: Tab::ALL.len() - 1,
            filter: true,
            nested: self.opened.borrow().is_some(),
            typing: press.in_entry,
        });
        match nav {
            // A field steps back itself: the line empties, a form's field
            // puts its words away.
            Some(Nav::Back | Nav::Close) if press.in_entry => {
                return glib::Propagation::Proceed;
            }
            Some(Nav::Back) => {
                self.close();
                return stop;
            }
            // The lamp's right-click brings the board back.
            Some(Nav::Close) => {
                self.window.close();
                return stop;
            }
            Some(Nav::Tab(i)) => {
                if let Some(tab) = Tab::ALL.get(i + 1) {
                    self.set_tab(*tab);
                }
                return stop;
            }
            Some(step @ (Nav::NextTab | Nav::PrevTab)) => {
                let by = if step == Nav::NextTab { 1 } else { -1 };
                if let Some(tab) = bar_anchor::widgets::step(&Tab::ALL, Some(self.tab.get()), by) {
                    self.set_tab(tab);
                }
                return stop;
            }
            Some(Nav::Filter) => {
                self.line.grab_focus();
                return stop;
            }
            None => {}
        }
        if press.in_entry {
            return glib::Propagation::Proceed;
        }
        if ui::press_button(&self.page, press.key, press.fresh) {
            return stop;
        }
        let ch = if matches!(press.key, gdk::Key::Return | gdk::Key::KP_Enter) {
            // Enter presses the button the keyboard is on. It rules only
            // from the pane itself, once per press, and not with the same
            // press (or a second one) that opened the card, sent a line or
            // took the pick before this one.
            if !press.fresh || self.on_a_check() || self.unsettled() {
                return glib::Propagation::Proceed;
            }
            // The button it was on went with a redraw: this press was meant
            // for that one.
            if ui::focus_of(&self.page).is_none() {
                self.since.set(Instant::now());
                self.rest();
                return stop;
            }
            Some(say::PICK_KEY)
        } else {
            if !keys::chord(press.mods) && self.arrow_from_rest(press.key) {
                return stop;
            }
            press.key.to_unicode()
        };
        let Some(ch) = ch else {
            return glib::Propagation::Proceed;
        };
        if self.opened.borrow().is_some() && self.detail.key(ch) {
            return stop;
        }
        if ch == 'n' {
            self.new_task("");
            return stop;
        }
        // Tab 0 (`Now`) keys with no card open: Enter runs the Hero, `a`
        // approves quick clicks, `g` sends the top idle project, `s` starts
        // the top unblocked hands task.
        if self.tab.get() == Tab::Now && self.opened.borrow().is_none() {
            match ch {
                say::PICK_KEY if self.now.run_hero() => return stop,
                'a' | 's' if self.unsettled() => return stop,
                'a' if self.now.approve_all() => return stop,
                'g' if self.now.send_first() => return stop,
                's' if self.now.start_first_hands() => return stop,
                _ => {}
            }
        }
        // The Board's keys with no card open: swap the projects and the
        // lanes, and send an agent to the first project.
        if self.tab.get() == Tab::Board && self.opened.borrow().is_none() {
            match ch {
                'p' => {
                    self.board.swap();
                    return stop;
                }
                'g' if self.board.send_first() => return stop,
                _ => {}
            }
        }
        glib::Propagation::Proceed
    }

    /// An arrow while the keyboard is on nothing or on the page itself goes
    /// into the view, where GTK would take it to the tabs. Returns whether
    /// that is done with.
    fn arrow_from_rest(&self, key: gdk::Key) -> bool {
        use gdk::Key;
        if !matches!(
            key,
            Key::Up
                | Key::Down
                | Key::Left
                | Key::Right
                | Key::KP_Up
                | Key::KP_Down
                | Key::KP_Left
                | Key::KP_Right
        ) {
            return false;
        }
        let on = ui::focus_of(&self.page);
        if on.is_none() {
            self.rest();
        }
        let resting = on.is_none_or(|f| f == self.page);
        let moved = resting
            && self.opened.borrow().is_none()
            && self
                .stack
                .visible_child()
                .is_some_and(|view| view.child_focus(gtk::DirectionType::Down));
        if moved {
            // GTK draws the focus ring only once a key it handled moved it.
            gtk::prelude::GtkWindowExt::set_focus_visible(&self.window, true);
        }
        moved
    }

    /// The `/` line: results as you type, Enter takes the first.
    fn connect_line(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.line.connect_changed(move |_| {
            if let Some(s) = weak.upgrade() {
                s.find();
            }
        });
        let weak = Rc::downgrade(self);
        self.line.connect_activate(move |_| {
            let Some(s) = weak.upgrade() else { return };
            let first = s.found_runs.borrow().first().cloned();
            match first {
                Some(run) => run(),
                None if s.typed().is_empty() => s.leave_line(),
                // The words stay, to be put right.
                None => s.say(s.not_understood(), true),
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(s) = weak.upgrade()
            {
                s.leave_line();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.line.add_controller(keys);
    }

    fn leave_line(&self) {
        self.line.set_text("");
        self.found.popdown();
        self.rest();
    }

    /// What is on the line, without the `/` somebody may have typed first.
    fn typed(&self) -> String {
        let text = self.line.text();
        text.trim().trim_start_matches('/').trim().to_string()
    }

    /// Why Enter did nothing with what is on the line.
    fn not_understood(&self) -> &'static str {
        let no_card = self.opened.borrow().as_deref().is_none_or(str::is_empty);
        if no_card && say::parse(&self.typed(), Some("")).is_some() {
            "That is something to do to a card, and none is open."
        } else {
            "No open card matches that, and it is not something to do."
        }
    }

    /// Another card is open, or none: what is on the line means it now.
    fn find_again(self: &Rc<Self>) {
        if !self.typed().is_empty() {
            self.find();
        }
    }

    fn find(self: &Rc<Self>) {
        let text = self.typed();
        let text = text.as_str();
        ui::clear(&self.found_list);
        let mut runs: Vec<Run> = Vec::new();
        let mut add = |shown: gtk::Box, run: Run| {
            let b = ui::row_button(&shown, &["row", "slim"]);
            if runs.is_empty() {
                b.add_css_class("selected");
            }
            b.set_can_focus(false);
            let r = run.clone();
            b.connect_clicked(move |_| r());
            self.found_list.append(&b);
            runs.push(run);
        };
        if !text.is_empty() {
            let snap = self.snap.borrow().clone();
            let opened = self.opened.borrow().clone().filter(|u| !u.is_empty());
            if let Some((command, say)) = say::parse(text, opened.as_deref()) {
                let row = hbox(8);
                row.append(&label("→", &["accent"]));
                row.append(&label(&say, &["bright"]));
                // Which card it would be done to.
                if let (Command::Do(_), Some(c)) =
                    (&command, opened.as_deref().and_then(|u| snap.card(u)))
                {
                    const WIDTH: usize = 40;
                    let t = label(&c.title, &["dim"]);
                    t.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    t.set_width_chars(c.title.chars().count().min(WIDTH) as i32);
                    t.set_max_width_chars(WIDTH as i32);
                    row.append(&t);
                }
                let weak = Rc::downgrade(self);
                add(
                    row,
                    Rc::new(move || {
                        let Some(s) = weak.upgrade() else { return };
                        let command = command.clone();
                        s.leave_line();
                        match command {
                            Command::Do(a) => s.act(a, None),
                            Command::View(t) => s.set_tab(t),
                            Command::New(title) => s.new_task(&title),
                        }
                    }),
                );
            }
            let mut hits: Vec<(usize, &Card)> = snap
                .cards
                .iter()
                .filter(|c| c.ended.is_none())
                .filter_map(|c| {
                    say::score(text, &c.title, &c.project, &c.tags, &c.uuid).map(|s| (s, c))
                })
                .collect();
            hits.sort_by_key(|(s, c)| (*s, c.title.len()));
            for (_, c) in hits.into_iter().take(7) {
                let row = hbox(8);
                row.append(&ui::project(&c.project));
                let t = label(&c.title, &[]);
                t.set_ellipsize(gtk::pango::EllipsizeMode::End);
                t.set_max_width_chars(52);
                row.append(&t);
                let (weak, uuid) = (Rc::downgrade(self), c.uuid.clone());
                add(
                    row,
                    Rc::new(move || {
                        if let Some(s) = weak.upgrade() {
                            let uuid = uuid.clone();
                            s.leave_line();
                            s.go_to(&uuid);
                        }
                    }),
                );
            }
        }
        let any = !runs.is_empty();
        *self.found_runs.borrow_mut() = runs;
        if any {
            self.found.popup();
        } else {
            self.found.popdown();
        }
    }

    pub fn handle(self: &Rc<Self>, msg: Msg) {
        match msg {
            Msg::Snapshot(s) => {
                let old = self.snap.borrow().clone();
                let s = Snapshot::after(&old, *s);
                let unchanged = ui::same_list(&old, &s);
                let now = s.now;
                *self.snap.borrow_mut() = Rc::new(s);
                if !unchanged {
                    self.refresh();
                } else {
                    if self.world.desk().is_some() {
                        self.update_time(now);
                    }
                    // Its note is no part of the list.
                    self.refresh_card();
                }
            }
            Msg::Open(uuid) => self.go_to(&uuid),
            Msg::Refresh => self.refresh_card(),
            Msg::Reopen => {
                let opened = self.opened.borrow().clone();
                if let Some(uuid) = opened.filter(|u| !u.is_empty()) {
                    self.open(&uuid);
                }
            }
            Msg::Close => self.close(),
            Msg::Restyle => {
                crate::app::restyle();
                self.spark.widget().set_content_width(ui::scaled(72.0));
                self.spark.widget().set_content_height(ui::scaled(24.0));
                self.detail.apply_scale();
                self.now.apply_scale();
                self.board.apply_scale();
                self.desk.apply_scale();
                self.lines.apply_scale();
                self.log.apply_scale();
                self.pulse.apply_scale();
                self.refresh();
            }
            Msg::Do(action) => self.act(action, None),
            Msg::RunFeed(action) => self.run_feed(action),
            Msg::Submit(action, form) => self.act(action, Some(form)),
            Msg::Did(result, form) => {
                let went = result.is_ok();
                self.since.set(Instant::now());
                match result {
                    Ok(said) => self.say(&said, false),
                    Err(e) => self.say(&e, true),
                }
                // Only the form that asked is put away, and only once what
                // was typed in it is safe.
                if let Some(form) = form
                    && self.detail.answered(form, went)
                {
                    self.close();
                }
                let _ = self.wake.send(());
            }
            Msg::Said(text) => self.say(&text, false),
            Msg::New(title) => self.new_task(&title),
            Msg::Present(card) => {
                if std::env::var_os("WAYBILL_TRACE").is_some() {
                    eprintln!("waybill-board: asked forward, card {card:?}");
                }
                if let Some(id) = card {
                    self.open_card(&id);
                }
                self.window.present();
                crate::app::raise();
            }
            Msg::Toggle(_) | Msg::Show(_) | Msg::Place(..) | Msg::OtherDrawerOpened => {}
        }
    }

    pub fn set_desk(&self, desk: Option<Arc<Desk>>) {
        self.world.desk.replace(desk);
    }

    /// Runs an action on a worker thread; the answer comes back as `Did`.
    pub fn act(&self, action: Action, form: Option<u64>) {
        self.since.set(Instant::now());
        let Some(desk) = self.world.desk() else {
            let why = "This list is read-only here; nothing was written.";
            let _ = self.tx.send_blocking(Msg::Did(Err(why.into()), form));
            return;
        };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = say::perform(&desk, action, clock::now()).map_err(|e| format!("{e:#}"));
            let _ = tx.send_blocking(Msg::Did(result, form));
        });
    }

    fn run_feed(&self, action: waybill_core::feeds::FeedAction) {
        if self.world.demo {
            self.say("Demo mode: external action skipped.", false);
            return;
        }
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let result = waybill_core::feeds::run_action(&action).map_err(|e| format!("{e:#}"));
            let _ = tx.send_blocking(Msg::Did(result, None));
            std::thread::sleep(Duration::from_millis(1500));
            let _ = wake.send(());
        });
    }

    /// One line in the footer for a few seconds.
    fn say(&self, text: &str, bad: bool) {
        let tone = if bad { Tone::Error } else { Tone::Info };
        self.toast.flash(text, tone, tone.lasts());
    }

    /// Redraws everything that shows the snapshot.
    fn refresh(self: &Rc<Self>) {
        *self.stale.borrow_mut() = [true; Tab::ALL.len()];
        self.render_header();
        let asks = self.now.asks();
        self.render(self.tab.get());
        if self.now.asks() != asks {
            self.since.set(Instant::now());
        }
        self.refresh_card();
    }

    /// Draws the open card again if anything the pane shows has changed.
    /// Left alone, it keeps the text the user has selected in it.
    fn refresh_card(self: &Rc<Self>) {
        let opened = self.opened.borrow().clone();
        let Some(uuid) = opened.filter(|u| !u.is_empty()) else {
            return;
        };
        let s = self.snap.borrow().clone();
        match s.card(&uuid) {
            // Not while the user is typing in the pane.
            c if self.detail.busy() => self.detail.behind(c),
            Some(c) if self.detail.current(&s, c) => self.detail.update_time(s.now),
            _ => self.open(&uuid),
        }
    }

    /// Lightweight 60s check: reloads only on midnight rollover or claim state
    /// change, and otherwise updates time labels in-place.
    fn tick(&self) {
        let now = clock::now();
        let s = self.snap.borrow().clone();
        if s.outdated(now) {
            let _ = self.wake.send(());
            return;
        }
        let claims = waybill_core::claim::list();
        let boot = waybill_core::claim::boot_time();
        if waybill_core::claim::any_changed(&s, &claims, boot, now) {
            let _ = self.wake.send(());
            return;
        }
        self.update_time(now);
    }

    fn update_time(&self, now: i64) {
        let s = self.snap.borrow().clone();
        let lanes = s.pulse.lanes;
        let dropped = match lanes.dropped {
            0 => String::new(),
            n => format!(" · {n} dropped"),
        };
        let next = format!("{} done{dropped} · {}", lanes.done, ui::hm(&s, now));
        if self.today.text().as_str() != next {
            self.today.set_label(&next);
        }
        self.now.update_time(now);
        self.board.update_time(now);
        self.desk.update_time(now);
        self.detail.update_time(now);
    }

    fn render_header(&self) {
        let s = self.snap.borrow().clone();
        let p = &s.pulse;
        let lanes = p.lanes;
        self.counts.set_label(&format!(
            "{} ready · {} doing · {} need you",
            lanes.ready, lanes.doing, lanes.yours
        ));
        let lamp = waybill_core::lamp::lamp(&s);
        set_status(&self.lamp, ui::lamp_status(lamp.state));
        self.lamp.set_tooltip_text(Some(&lamp.why));
        let dropped = match lanes.dropped {
            0 => String::new(),
            n => format!(" · {n} dropped"),
        };
        self.today.set_label(&format!(
            "{} done{dropped} · {}",
            lanes.done,
            ui::hm(&s, s.now)
        ));
        let n = p.days.len();
        let done: Vec<f64> = p
            .days
            .iter()
            .skip(n.saturating_sub(SPARK_DAYS))
            .map(|d| d.done as f64)
            .collect();
        self.spark.set(&done, None);
        match &s.error {
            Some(e) => {
                self.banner
                    .set_label(&format!("Waybill could not read the task list: {e}"));
                self.banner.set_visible(true);
            }
            None => self.banner.set_visible(false),
        }
    }

    fn render(&self, tab: Tab) {
        if !std::mem::replace(&mut self.stale.borrow_mut()[tab.index()], false) {
            return;
        }
        let s = self.snap.borrow().clone();
        let Some(root) = self.stack.child_by_name(tab.id()) else {
            return;
        };
        let place = ui::Place::of(&root, Some(self.page.upcast_ref()));
        match tab {
            Tab::Now => self.now.set(&s),
            Tab::Board => self.board.set(&s),
            Tab::Desk => self.desk.set(&s),
            Tab::Lines => self.lines.set(&s),
            Tab::Log => self.log.set(&s),
            Tab::Pulse => self.pulse.set(&s),
        }
        ui::mark_selected(
            &self.stack,
            self.opened.borrow().as_deref().filter(|u| !u.is_empty()),
        );
        place.restore();
    }

    pub fn set_tab(&self, tab: Tab) {
        let changed = self.tab.replace(tab) != tab;
        for (t, b) in Tab::ALL.into_iter().zip(&self.tabs) {
            if t == tab {
                b.add_css_class("active");
            } else {
                b.remove_css_class("active");
            }
        }
        self.question.set_markup(&format!(
            "<b>{}.</b> {}",
            tab.name(),
            ui::esc(tab.question())
        ));
        // Left in the view that goes, GTK would put the keyboard on
        // something in this one, for Enter to press.
        if changed && ui::has_focus(&self.stack) {
            self.rest();
        }
        self.render(tab);
        self.stack.set_visible_child_name(tab.id());
        if changed {
            self.since.set(Instant::now());
            match tab {
                Tab::Now => self.now.play(),
                Tab::Board => self.board.play(),
                Tab::Desk => self.desk.play(),
                Tab::Lines => self.lines.play(),
                Tab::Log => self.log.play(),
                Tab::Pulse => self.pulse.play(),
            }
        }
    }

    /// Opens a card the user asked for: its keys are the pane's, also when
    /// it was open already. Then what is being typed on it goes on.
    fn go_to(self: &Rc<Self>, uuid: &str) {
        let again = self.opened.borrow().as_deref() == Some(uuid);
        if again && self.detail.go_on() {
            return;
        }
        self.open(uuid);
        let pane = &self.detail.root;
        if self.opened.borrow().is_some()
            && ui::focus_of(pane).is_none_or(|f| f != *pane && !f.is_ancestor(pane))
        {
            pane.grab_focus();
        }
    }

    fn open(self: &Rc<Self>, uuid: &str) {
        let s = self.snap.borrow().clone();
        let Some(card) = s.card(uuid) else {
            // The card left the snapshot: finished long ago, or deleted.
            self.close();
            return;
        };
        let again = self.opened.borrow().as_deref() == Some(uuid);
        self.since.set(Instant::now());
        if again {
            let rest = self.detail.root.upcast_ref();
            let place = ui::Place::of(&self.detail.root, Some(rest));
            self.detail.show(&s, card);
            place.restore();
        } else {
            self.detail.show(&s, card);
            self.detail.to_top();
            *self.opened.borrow_mut() = Some(uuid.to_string());
            // The card's keys, Enter among them, are the pane's: the card
            // that was clicked keeps no hold on the keyboard.
            self.detail.root.grab_focus();
            self.find_again();
        }
        ui::mark_selected(&self.stack, Some(uuid));
        self.reveal.set_reveal_child(true);
    }

    fn new_task(self: &Rc<Self>, title: &str) {
        // Asked for again, the form keeps what is in it.
        let open = self.opened.borrow().as_deref() == Some("");
        if open && title.is_empty() && !self.detail.new_is_sent() {
            self.detail.focus_title();
            return;
        }
        let s = self.snap.borrow().clone();
        self.detail.show_new(&s, title, self.world.title_limit());
        self.detail.to_top();
        // An empty uuid: the pane is open, on no card.
        *self.opened.borrow_mut() = Some(String::new());
        ui::mark_selected(&self.stack, None);
        self.reveal.set_reveal_child(true);
        self.find_again();
    }

    /// Opens the first open card whose title contains `text`, else the
    /// first finished one (for screenshots).
    pub fn open_titled(self: &Rc<Self>, text: &str) {
        let s = self.snap.borrow().clone();
        let hit = |open: bool| {
            s.cards
                .iter()
                .find(|c| c.title.contains(text) && c.ended.is_none() == open)
        };
        if let Some(c) = hit(true).or_else(|| hit(false)) {
            self.open(&c.uuid);
        }
    }

    /// Opens the card with this uuid, or the start of one.
    pub fn open_card(self: &Rc<Self>, id: &str) {
        let s = self.snap.borrow().clone();
        if let Some(c) = s.cards.iter().find(|c| c.uuid.starts_with(id)) {
            self.go_to(&c.uuid);
        }
    }

    /// Shows the Board's lanes instead of its projects.
    pub fn show_lanes(&self) {
        self.board.show_lanes(true);
    }

    /// Presses one of the open card's keys (for checks without a pointer).
    pub fn press(&self, ch: char) {
        if self.opened.borrow().is_some() {
            self.detail.key(ch);
        }
    }

    /// Runs a `/` line as if it had been typed (for checks without a pointer).
    pub fn type_line(self: &Rc<Self>, text: &str) {
        self.line.set_text(text);
        let first = self.found_runs.borrow().first().cloned();
        if let Some(run) = first {
            run();
        }
    }

    fn close(self: &Rc<Self>) {
        if self.opened.borrow_mut().take().as_deref() == Some("") {
            self.detail.drop_new();
        }
        self.detail.leave();
        self.reveal.set_reveal_child(false);
        ui::mark_selected(&self.stack, None);
        // The keyboard stays where the user has put it meanwhile, on the `/`
        // line for one.
        let pane = &self.detail.root;
        if ui::focus_of(pane).is_none_or(|f| f == *pane || f.is_ancestor(pane)) {
            self.page.grab_focus();
        }
        self.find_again();
    }

    /// Draws the window into a PNG at `size`, then quits. The size is forced
    /// on the page because a headless display may be smaller than the window.
    pub fn shoot(self: &Rc<Self>, out: String, size: (i32, i32), app: gtk::Application) {
        self.page.set_size_request(size.0, size.1);
        let shell = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(1400), move || {
            let tries = Rc::new(Cell::new(0));
            glib::timeout_add_local(Duration::from_millis(100), move || {
                let widget: gtk::Widget = shell.page.clone().upcast();
                let (wd, ht) = (widget.width(), widget.height());
                let paintable = gtk::WidgetPaintable::new(Some(&widget));
                let snapshot = gtk::Snapshot::new();
                paintable.snapshot(&snapshot, wd as f64, ht as f64);
                tries.set(tries.get() + 1);
                match (
                    snapshot.to_node(),
                    widget.native().and_then(|n| n.renderer()),
                ) {
                    (Some(node), Some(renderer)) => {
                        let tex = renderer.render_texture(&node, None);
                        match tex.save_to_png(&out) {
                            Ok(()) => println!("{out} {wd}x{ht}"),
                            Err(e) => eprintln!("waybill-board: {e}"),
                        }
                    }
                    _ if tries.get() < 50 => return glib::ControlFlow::Continue,
                    _ => eprintln!("waybill-board: nothing to draw ({wd}x{ht})"),
                }
                app.quit();
                glib::ControlFlow::Break
            });
        });
    }
}
