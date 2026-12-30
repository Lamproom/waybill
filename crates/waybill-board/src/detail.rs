//! The card pane: one task in full, and everything you can do to it. Its
//! note laid out beside its visits, what it waits on and what it frees, and
//! a row of buttons that each print their key.

use crate::shell::{CHANGED, Msg, PICK_REST, World};
use crate::ui::{self, chip, esc, hbox, label, vbox};
use crate::views::Tx;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;
use waybill_core::act::NewTask;
use waybill_core::claim::HoldState;
use waybill_core::clock;
use waybill_core::model::{Card, Lane, Snapshot, is_ruling};
use waybill_core::note::{self, Block};
use waybill_core::say::{self, Action, Offer};

type Run = Rc<dyn Fn()>;

pub struct Detail {
    pub root: gtk::Box,
    scroll: gtk::ScrolledWindow,
    body: gtk::Box,
    tx: Tx,
    world: Rc<World>,
    /// The keys that work on the card being shown.
    keys: RefCell<Vec<(char, Run)>>,
    /// The card drawn last, and what each key that acts at once does to it.
    does: RefCell<(String, Vec<(char, String)>)>,
    /// When the card last changed under the user, and the keys that do
    /// something else since.
    turned: RefCell<Option<(Instant, Vec<char>)>>,
    /// What the user is typing in, so a refresh of the list does not
    /// rebuild it under their hands. One of each kind at most.
    forms: RefCell<Vec<Form>>,
    /// Numbers the forms, so an answer reaches the one that asked.
    numbered: Cell<u64>,
    /// What was typed and is not saved yet, the last touched at the end. The
    /// pane is rebuilt around it and shows other cards meanwhile.
    drafts: RefCell<Vec<Draft>>,
    /// The new-task form as the user left it.
    begun: RefCell<Option<Begun>>,
    /// Those another one was begun over: on their way, sent back, or half
    /// written. Without one to go on with, `n` brings the last back.
    aside: RefCell<Vec<Begun>>,
    /// Drop's reasons are open, and their keys mean something else.
    choosing: Cell<bool>,
    /// What the card asked when it was drawn, the groups of offers that
    /// would answer something else by now, and when one was last refused.
    asked: RefCell<String>,
    stale: Cell<&'static [&'static str]>,
    refused: Cell<Option<Instant>>,
    /// What the pane was drawn from; `None` when it has to be drawn again.
    shown: RefCell<Option<Shown>>,
    /// The new-task form's title.
    title: glib::WeakRef<gtk::Entry>,
    clocks: ui::Clocks,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A line under the buttons.
    Line,
    Note,
    NewTask,
}

/// Something being typed in the pane: a prompt, the note or a new task.
struct Form {
    kind: Kind,
    id: u64,
    /// Where it is typed.
    field: glib::WeakRef<gtk::Widget>,
    /// Runs once what was sent came back: gone through, or not and the
    /// words are still there to send again.
    answered: Rc<dyn Fn(bool)>,
}

/// The row and the key of a button that asks for a line. Its label can
/// change with the card.
type Asker = (&'static str, Option<char>);

/// A line or a note as the user left it.
#[derive(Clone)]
struct Draft {
    /// The form it is typed in, also once that is made again.
    id: u64,
    card: String,
    /// The button that asked for the line; `None` for the note.
    line: Option<Asker>,
    text: String,
    /// What the note said when they began, so that saving can tell whether
    /// it changed meanwhile.
    base: String,
    cursor: i32,
    /// What was sent and has not been answered yet.
    sent: Option<String>,
}

/// The new-task form as the user left it.
struct Begun {
    id: u64,
    now: Fields,
    /// What was sent and has not been answered yet.
    sent: Option<Fields>,
}

impl Begun {
    /// All of it is on its way: nothing here is still being written.
    fn gone(&self) -> bool {
        self.sent.as_ref() == Some(&self.now)
    }

    /// It came back. Returns whether that was the end of it: written on
    /// since, it is the next one.
    fn over(&mut self, went: bool) -> bool {
        let sent = self.sent.take();
        went && sent.as_ref() == Some(&self.now)
    }

    fn blank(&self) -> bool {
        self.now.title.trim().is_empty() && self.now.note.trim().is_empty()
    }
}

#[derive(Clone, PartialEq)]
struct Fields {
    title: String,
    project: String,
    priority: char,
    mine: bool,
    note: String,
}

/// Everything the pane shows of a card, to tell whether it has to be drawn
/// again.
#[derive(PartialEq)]
struct Shown {
    card: Card,
    /// The cards it names: uuid, title and whether each is the user's.
    others: Vec<(String, String, bool)>,
    note: Option<String>,
    day: i64,
    offset: i64,
    you: String,
}

/// Whether the offer answers what the card asks.
fn rules(offer: &Offer) -> bool {
    matches!(offer.group, "decide" | "headsup")
}

impl Shown {
    fn of(s: &Snapshot, c: &Card, note: Option<String>) -> Shown {
        let mut card = c.clone();
        // It grows by itself, and the pane does not show it.
        card.urgency = 0.0;
        Shown {
            others: c
                .frees
                .iter()
                .chain(&c.waits_on)
                .chain(&c.dup_of)
                .filter_map(|u| s.card(u))
                .map(|o| (o.uuid.clone(), o.title.clone(), o.yours))
                .collect(),
            card,
            note,
            day: (s.now + s.offset).div_euclid(clock::DAY),
            offset: s.offset,
            you: s.you.clone(),
        }
    }
}

impl Detail {
    pub fn new(tx: Tx, world: Rc<World>) -> Rc<Detail> {
        let root = vbox(0);
        root.add_css_class("detail");
        root.set_focusable(true);
        let body = vbox(14);
        let scroll = ui::scrolled(&body);
        root.append(&scroll);
        let d = Rc::new(Detail {
            root,
            scroll,
            body,
            tx,
            world,
            keys: RefCell::new(vec![]),
            does: RefCell::default(),
            turned: RefCell::default(),
            forms: RefCell::new(vec![]),
            numbered: Cell::new(0),
            drafts: RefCell::default(),
            begun: RefCell::default(),
            aside: RefCell::default(),
            choosing: Cell::new(false),
            asked: RefCell::default(),
            stale: Cell::new(&[]),
            refused: Cell::new(None),
            shown: RefCell::new(None),
            title: glib::WeakRef::new(),
            clocks: ui::Clocks::default(),
        });
        d.apply_scale();
        d
    }

    pub fn update_time(&self, now: i64) {
        self.clocks.update(now);
    }

    pub fn apply_scale(&self) {
        self.root
            .set_size_request(ui::scaled(480.0).clamp(480, 620), -1);
        // The colors and the font may have changed with it.
        self.shown.take();
    }

    pub fn busy(&self) -> bool {
        !self.forms.borrow().is_empty() || self.choosing.get()
    }

    /// Whether the pane already shows this card as it stands now.
    pub fn current(&self, s: &Snapshot, c: &Card) -> bool {
        let shown = self.shown.borrow();
        shown.as_ref().is_some_and(|old| old.card.uuid == c.uuid)
            && *shown == Some(Shown::of(s, c, self.world.note(c)))
    }

    /// The pane holds still while its card moves on: notes what it asks the
    /// user by now. A question that was settled meanwhile is not another one:
    /// what is typed for it stays, and sending it says why it cannot go.
    pub fn behind(&self, now: Option<&Card>) {
        let asks = now.filter(|c| c.ended.is_none() && ui::asked(c) != *self.asked.borrow());
        self.stale.set(match asks {
            Some(c) if c.decision && !c.heads_ups.is_empty() => &["decide", "headsup"],
            Some(c) if c.decision => &["decide"],
            Some(c) if !c.heads_ups.is_empty() => &["headsup"],
            _ => &[],
        });
    }

    /// Whether the offer would answer a question the pane does not show. It
    /// then says so and shows the new one, with what was being typed. A
    /// second press right after it is the same press.
    fn overtaken(&self, offer: &Offer) -> bool {
        if !rules(offer) {
            return false;
        }
        let stale = self.stale.get().contains(&offer.group);
        if stale {
            self.refused.set(Some(Instant::now()));
            self.send(Msg::Reopen);
        }
        let held = self
            .refused
            .get()
            .is_some_and(|at| at.elapsed() < PICK_REST);
        if held {
            self.send(Msg::Said(CHANGED.into()));
        }
        held
    }

    /// Puts away whatever was being typed or chosen. What was typed is kept
    /// for when its card is shown again.
    pub fn leave(&self) {
        self.forms.borrow_mut().clear();
        self.choosing.set(false);
    }

    /// All that is in the new-task form is on its way.
    pub fn new_is_sent(&self) -> bool {
        self.begun.borrow().as_ref().is_some_and(Begun::gone)
    }

    /// The new-task form was closed: what was in it goes, unless it was sent
    /// and could still come back.
    pub fn drop_new(&self) {
        if let Some(mut begun) = self.begun.take()
            && let Some(sent) = &begun.sent
        {
            begun.now = sent.clone();
            self.aside.borrow_mut().push(begun);
        }
    }

    /// Keeps a draft as it is now.
    fn keep(&self, draft: Draft) {
        let mut all = self.drafts.borrow_mut();
        all.retain(|d| d.id != draft.id);
        all.push(draft);
    }

    fn forget(&self, id: u64) {
        self.drafts.borrow_mut().retain(|d| d.id != id);
    }

    fn draft(&self, id: u64) -> Option<Draft> {
        self.drafts.borrow().iter().find(|d| d.id == id).cloned()
    }

    /// The last draft that `is` it, one still to be sent before one on its
    /// way.
    fn left(&self, is: impl Fn(&Draft) -> bool) -> Option<Draft> {
        let all = self.drafts.borrow();
        let last = |sent: bool| {
            let mut found = all.iter().rev();
            found.find(|d| d.sent.is_some() == sent && is(d)).cloned()
        };
        last(false).or_else(|| last(true))
    }

    fn end(&self, id: u64) {
        self.forms.borrow_mut().retain(|f| f.id != id);
    }

    fn number(&self) -> u64 {
        self.numbered.set(self.numbered.get() + 1);
        self.numbered.get()
    }

    /// Opens form `id`: from here a refresh leaves the pane alone until it
    /// is answered or left.
    fn begin(
        &self,
        kind: Kind,
        id: u64,
        field: &impl IsA<gtk::Widget>,
        answered: impl Fn(bool) + 'static,
    ) {
        let mut forms = self.forms.borrow_mut();
        forms.retain(|f| f.kind != kind);
        forms.push(Form {
            kind,
            id,
            field: field.as_ref().downgrade(),
            answered: Rc::new(answered),
        });
    }

    /// What form `id` sent came back. It may have been left since, or made
    /// again. Returns whether that was all there was in the new-task form
    /// that is open, which can go.
    pub fn answered(&self, id: u64, went: bool) -> bool {
        if let Some(mut draft) = self.draft(id) {
            match draft.sent.take() {
                Some(sent) if went && sent == draft.text => self.forget(id),
                // Written on since: from what is saved by now.
                Some(sent) if went => {
                    draft.base = sent;
                    self.keep(draft);
                }
                _ if draft.text.is_empty() => self.forget(id),
                _ => self.keep(draft),
            }
        }
        let mut done = false;
        self.begun.borrow_mut().take_if(|b| {
            done = b.id == id && b.over(went);
            done
        });
        let mut aside = self.aside.borrow_mut();
        aside.retain_mut(|b| b.id != id || !b.over(went));
        drop(aside);
        let run = self
            .forms
            .borrow()
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.answered.clone());
        let open = run.is_some();
        if let Some(run) = run {
            run(went);
        }
        done && open
    }

    /// Draws the card again, now or as soon as nothing is being typed on it.
    fn redraw(&self) {
        self.shown.take();
        self.send(Msg::Refresh);
    }

    /// Puts the keyboard on `w`, unless the user has put it somewhere
    /// meanwhile.
    fn focus(&self, w: &impl IsA<gtk::Widget>) {
        if ui::focus_of(&self.root).is_none_or(|f| f == self.root) {
            w.as_ref().grab_focus();
        }
    }

    /// Puts the keyboard back in what is being typed on the card. Returns
    /// whether anything is.
    pub fn go_on(&self) -> bool {
        let last = self.forms.borrow().last().map(|f| f.field.clone());
        let Some(field) = last else { return false };
        let on = match field.upgrade().map(|w| w.downcast::<gtk::Entry>()) {
            Some(Ok(e)) => e.grab_focus_without_selecting(),
            Some(Err(w)) => w.grab_focus(),
            None => false,
        };
        // A line on its way takes no keys.
        if !on {
            self.root.grab_focus();
        }
        true
    }

    /// Puts the keyboard back in the new-task form's title.
    pub fn focus_title(&self) {
        if let Some(e) = self.title.upgrade() {
            e.grab_focus_without_selecting();
        }
    }

    /// Back to the card's title.
    pub fn to_top(&self) {
        self.scroll.vadjustment().set_value(0.0);
    }

    /// Runs the action bound to `key`, if the card has one. Not when the card
    /// changed a moment ago and the key did something else until then.
    pub fn key(&self, key: char) -> bool {
        let turned = self
            .turned
            .borrow()
            .as_ref()
            .is_some_and(|(at, keys)| at.elapsed() < PICK_REST && keys.contains(&key));
        if turned {
            self.send(Msg::Said(CHANGED.into()));
            return true;
        }
        let run = self
            .keys
            .borrow()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, r)| r.clone());
        match run {
            Some(run) => {
                run();
                true
            }
            None => false,
        }
    }

    fn send(&self, msg: Msg) {
        let _ = self.tx.send_blocking(msg);
    }

    /// A button that prints its key, and the key itself.
    fn button(&self, text: &str, key: Option<char>, class: &str, run: Run) -> gtk::Button {
        let inner = hbox(7);
        inner.append(&label(text, &[]));
        if let Some(k) = key {
            let shown = if k == say::PICK_KEY {
                "⏎".to_string()
            } else {
                k.to_string()
            };
            inner.append(&label(&shown, &["key"]));
            self.keys.borrow_mut().push((k, run.clone()));
        }
        let b = gtk::Button::builder().child(&inner).build();
        b.add_css_class("act");
        if !class.is_empty() {
            b.add_css_class(class);
        }
        b.connect_clicked(move |_| run());
        b
    }

    /// A button for one of the card's offers. One that asks for a line
    /// opens a prompt in `slot` first.
    fn offer(self: &Rc<Self>, offer: &Offer, card: &Card, slot: &gtk::Box) -> gtk::Button {
        let uuid = card.uuid.as_str();
        let does = if rules(offer) {
            format!("{}:{}", offer.words, ui::asked(card))
        } else {
            offer.words.clone()
        };
        if let (None, Some(key)) = (&offer.ask, offer.key) {
            self.does.borrow_mut().1.push((key, does.clone()));
        }
        let run: Run = match &offer.ask {
            None => match offer.action(uuid, "") {
                Some(action) => {
                    let (me, o, run) = (Rc::downgrade(self), offer.clone(), self.doing(action));
                    Rc::new(move || {
                        if me.upgrade().is_some_and(|d| !d.overtaken(&o)) {
                            run();
                        }
                    })
                }
                None => Rc::new(|| {}),
            },
            Some(_) => {
                let (me, sl, o, u) = (
                    Rc::downgrade(self),
                    slot.downgrade(),
                    offer.clone(),
                    uuid.to_string(),
                );
                Rc::new(move || {
                    if let (Some(d), Some(sl)) = (me.upgrade(), sl.upgrade()) {
                        // One on its way is done with: this is the next.
                        let left = d
                            .left(|d| d.card == u && d.line == Some((o.group, o.key)))
                            .filter(|d| d.sent.is_none());
                        d.prompt(&sl, &u, &o, left, true);
                    }
                })
            }
        };
        let b = self.button(&offer.label, offer.key, offer.style, run);
        ui::does(&b, &format!("{uuid}:{does}"));
        b
    }

    /// Copies the card's short uuid, the name the command line and the
    /// agents use, so the user can say which task they mean.
    fn copy_button(self: &Rc<Self>, id: &str) -> gtk::Button {
        let (me, id) = (Rc::downgrade(self), id.to_string());
        let run: Run = Rc::new(move || {
            if let Some(d) = me.upgrade() {
                d.root.clipboard().set_text(&id);
                d.send(Msg::Said(format!("Copied {id}")));
            }
        });
        let b = self.button("Copy", Some('y'), "", run);
        ui::does(&b, "copy");
        b.add_css_class("small");
        b.set_valign(gtk::Align::Center);
        b
    }

    /// A button that opens a row of choices, like Drop's reasons. The
    /// choices' keys work only while the row is open, and win over the
    /// card's own keys then (`w` is "won't do" there, not Park).
    fn chooser(
        self: &Rc<Self>,
        offer: &Offer,
        card: &Card,
        slot: &gtk::Box,
        row: &gtk::Box,
    ) -> gtk::Button {
        let before = self.keys.borrow().len();
        for choice in &offer.choices {
            row.append(&self.offer(choice, card, slot));
        }
        let bound: Vec<(char, Run)> = self.keys.borrow_mut().drain(before..).collect();
        // Weak: the button owns the closure that looks it up here.
        let shown: Rc<RefCell<glib::WeakRef<gtk::Button>>> = Rc::default();
        let (me, r, sh) = (Rc::downgrade(self), row.downgrade(), shown.clone());
        let run: Run = Rc::new(move || {
            let (Some(d), Some(r)) = (me.upgrade(), r.upgrade()) else {
                return;
            };
            let open = !r.is_visible();
            r.set_visible(open);
            d.choosing.set(open);
            // The list may have changed while they were open.
            if !open && !d.busy() {
                d.send(Msg::Refresh);
            }
            if let Some(b) = sh.borrow().upgrade() {
                if open {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            let mut keys = d.keys.borrow_mut();
            keys.retain(|(k, run)| !bound.iter().any(|(bk, br)| bk == k && Rc::ptr_eq(br, run)));
            if open {
                for (k, run) in bound.iter().rev() {
                    keys.insert(0, (*k, run.clone()));
                }
            }
        });
        let b = self.button(&offer.label, offer.key, offer.style, run);
        ui::does(&b, &format!("{}:{}", card.uuid, offer.words));
        *shown.borrow_mut() = b.downgrade();
        b
    }

    fn doing(self: &Rc<Self>, action: Action) -> Run {
        let me = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(d) = me.upgrade() {
                d.send(Msg::Do(action.clone()));
            }
        })
    }

    fn top(&self, left: &[gtk::Label]) {
        let top = hbox(6);
        for l in left {
            top.append(l);
        }
        top.append(&ui::spring());
        let close = gtk::Button::builder().child(&{
            let inner = hbox(7);
            inner.append(&label("Close", &[]));
            inner.append(&label("Esc", &["key"]));
            inner
        });
        let close = close.build();
        close.add_css_class("act");
        ui::does(&close, "close");
        let tx = self.tx.clone();
        close.connect_clicked(move |_| {
            let _ = tx.send_blocking(Msg::Close);
        });
        top.append(&close);
        self.body.append(&top);
    }

    /// A line to type into, shown under the buttons, with what was `left` in
    /// it. Enter submits, Esc puts it away.
    fn prompt(
        self: &Rc<Self>,
        slot: &gtk::Box,
        uuid: &str,
        offer: &Offer,
        left: Option<Draft>,
        take_keyboard: bool,
    ) {
        ui::clear(slot);
        let entry = gtk::Entry::new();
        ui::named(&entry, "line", uuid);
        entry.set_placeholder_text(offer.ask.as_deref());
        entry.set_hexpand(true);
        entry.add_css_class("prompt");
        let line = hbox(8);
        line.append(&entry);
        line.append(&label("Enter", &["key"]));
        slot.append(&line);
        let id = left.as_ref().map_or_else(|| self.number(), |d| d.id);
        if let Some(d) = &left {
            entry.set_text(&d.text);
            entry.set_position(d.cursor);
            // Kept from being sent twice until it is answered.
            entry.set_sensitive(d.sent.is_none());
        }
        // Opened by one of Drop's reasons, which are done with once it goes.
        let chosen = self.choosing.get();
        let (me, sl, e) = (Rc::downgrade(self), slot.downgrade(), entry.downgrade());
        self.begin(Kind::Line, id, &entry, move |went| {
            let Some(d) = me.upgrade() else { return };
            if went {
                d.end(id);
                if chosen {
                    d.choosing.set(false);
                }
                if let Some(s) = sl.upgrade() {
                    ui::clear(&s);
                }
                d.redraw();
            } else if let Some(e) = e.upgrade() {
                e.set_sensitive(true);
                d.focus(&e);
                e.set_position(-1);
            }
        });
        let draft = {
            let (card, line) = (uuid.to_string(), (offer.group, offer.key));
            move |e: &gtk::Entry, sent: bool| {
                let text = e.text().to_string();
                Draft {
                    id,
                    card: card.clone(),
                    line: Some(line),
                    base: String::new(),
                    cursor: e.position(),
                    sent: sent.then(|| text.clone()),
                    text,
                }
            }
        };
        let keep = {
            let (me, now) = (Rc::downgrade(self), draft.clone());
            move |e: &gtk::Entry| {
                let Some(d) = me.upgrade() else { return };
                if e.text().is_empty() {
                    d.forget(id);
                } else if e.is_sensitive() {
                    d.keep(now(e, false));
                }
            }
        };
        entry.connect_changed(keep.clone());
        entry.connect_cursor_position_notify(keep);
        let (me, o, u) = (Rc::downgrade(self), offer.clone(), uuid.to_string());
        entry.connect_activate(move |e| {
            let Some(d) = me.upgrade() else { return };
            if let Some(action) = o.action(&u, &e.text()) {
                if d.overtaken(&o) {
                    return;
                }
                d.keep(draft(e, true));
                d.root.grab_focus();
                e.set_sensitive(false);
                d.send(Msg::Submit(action, id));
            } else {
                d.send(Msg::Said("That needs a little more to go on.".into()));
            }
        });
        let (me, sl) = (Rc::downgrade(self), slot.downgrade());
        on_escape(&entry, move || {
            let Some(d) = me.upgrade() else { return };
            d.forget(id);
            d.end(id);
            d.choosing.set(false);
            d.root.grab_focus();
            if let Some(s) = sl.upgrade() {
                ui::clear(&s);
            }
            d.send(Msg::Reopen);
        });
        if take_keyboard {
            entry.grab_focus_without_selecting();
        }
    }

    pub fn show(self: &Rc<Self>, s: &Snapshot, c: &Card) {
        ui::clear(&self.body);
        self.clocks.clear();
        self.keys.borrow_mut().clear();
        self.leave();
        self.asked.replace(ui::asked(c));
        self.stale.set(&[]);
        let before = self.does.replace((c.uuid.clone(), vec![]));
        if before.0 != c.uuid {
            self.refused.set(None);
        }
        let note_text = self.world.note(c);
        *self.shown.borrow_mut() = Some(Shown::of(s, c, note_text.clone()));

        let mut chips = vec![ui::project(&c.project)];
        chips.extend(ui::priority(c.priority));
        if c.decision {
            chips.push(chip("decision", "violet"));
        }
        chips.extend(c.tags.iter().map(|t| chip(t, ui::tag_class(t))));
        self.top(&chips);

        let gone = c.outcome.filter(|o| o.dropped());
        let title = match gone {
            Some(o) => ui::struck(&c.title, o, &["detail-title", "struck"], 6),
            None => ui::wrapped(&c.title, &["detail-title"], 6),
        };
        title.set_selectable(true);
        self.body.append(&title);

        // How a drop ended, in its own words, and the card it gave way to.
        if let Some(o) = gone {
            let stamp = vbox(6);
            stamp.add_css_class("stamp");
            stamp.add_css_class(o.id());
            let head = hbox(8);
            head.append(&ui::outcome(o));
            if let Some(end) = c.ended {
                head.append(&label(&ui::when(s, end), &["num", "dim", "small"]));
            }
            stamp.append(&head);
            if let Some(why) = c.visits.last() {
                let w = ui::wrapped(&why.text, &["why"], 6);
                w.set_selectable(true);
                stamp.append(&w);
            }
            if let Some(other) = c.dup_of.as_deref() {
                let line = hbox(6);
                line.append(&label("Covered by", &["dim", "small"]));
                match s.card(other) {
                    Some(d) => {
                        let (tx, u) = (self.tx.clone(), d.uuid.clone());
                        let b = gtk::Button::with_label(&d.title);
                        ui::does(&b, &format!("open:{}", d.uuid));
                        b.add_css_class("act");
                        b.add_css_class("duplicate");
                        b.connect_clicked(move |_| {
                            let _ = tx.send_blocking(Msg::Open(u.clone()));
                        });
                        line.append(&b);
                    }
                    None => line.append(&label(other.get(..8).unwrap_or(other), &["num", "mono"])),
                }
                stamp.append(&line);
            }
            self.body.append(&stamp);
        }

        let open = c.ended.is_none();
        let uuid = c.uuid.clone();
        let slot = vbox(0);
        let reasons = hbox(6);
        reasons.set_visible(false);
        {
            let choices = if c.decision && open {
                note_text.as_deref().map(note::choices).unwrap_or_default()
            } else {
                note::Choices::default()
            };
            let options = choices.options.clone();
            let mut row: Option<(&str, gtk::Box)> = None;
            for offer in say::offers(c, &options) {
                let b = if offer.choices.is_empty() {
                    self.offer(&offer, c, &slot)
                } else {
                    self.chooser(&offer, c, &slot, &reasons)
                };
                if offer.on {
                    b.add_css_class("active");
                }
                let decide = matches!(offer.group, "decide" | "headsup");
                if decide {
                    b.set_halign(gtk::Align::Start);
                }
                match &row {
                    Some((group, r)) if *group == offer.group => r.append(&b),
                    _ => {
                        if decide {
                            let callout = vbox(6);
                            callout.add_css_class("callout");
                            if offer.group == "headsup" {
                                callout.append(&label("Went ahead", &["section", "violet"]));
                                for h in &c.heads_ups {
                                    let why = h
                                        .why
                                        .as_deref()
                                        .map(|w| format!(" Why: {w}"))
                                        .unwrap_or_default();
                                    callout.append(&ui::wrapped(
                                        &format!("{}: went with {}.{why}", h.question, h.pick),
                                        &["small", "why"],
                                        4,
                                    ));
                                }
                            } else {
                                callout.append(&label("Decide", &["section", "violet"]));
                                // Why the asking agent picked what it did, or
                                // why it left the choice open.
                                let why = match (&choices.why, &choices.open) {
                                    (Some(w), _) if c.pick.is_some() => {
                                        Some(format!("Why the pick: {w}"))
                                    }
                                    (_, Some(o)) => Some(format!("Left to you: {o}")),
                                    _ => None,
                                };
                                if let Some(w) = why {
                                    callout.append(&ui::wrapped(&w, &["small", "why"], 4));
                                }
                            }
                            let r = vbox(5);
                            r.append(&b);
                            callout.append(&r);
                            self.body.append(&callout);
                            row = Some((offer.group, r));
                        } else {
                            let r = hbox(6);
                            r.append(&b);
                            self.body.append(&r);
                            row = Some((offer.group, r));
                        }
                    }
                }
            }
            self.body.append(&reasons);
            self.body.append(&slot);
            // A line left here is still being written, or on its way.
            if let Some(left) = self.left(|d| d.card == uuid && d.line.is_some()) {
                let offers = say::offers(c, &options);
                let asked = offers
                    .iter()
                    .flat_map(|o| std::iter::once(o).chain(&o.choices))
                    .find(|o| o.ask.is_some() && Some((o.group, o.key)) == left.line);
                if let Some(o) = asked {
                    self.prompt(&slot, &uuid, o, Some(left), false);
                }
            }
        }

        if before.0 == c.uuid {
            let does = &self.does.borrow().1;
            let other = does.iter().filter(|d| !before.1.contains(d));
            let mut keys: Vec<char> = other.map(|(k, _)| *k).collect();
            if !keys.is_empty() {
                let last = self.turned.take();
                let last = last.filter(|(at, _)| at.elapsed() < PICK_REST);
                keys.extend(last.into_iter().flat_map(|(_, keys)| keys));
                self.turned.replace(Some((Instant::now(), keys)));
            }
        } else {
            self.turned.take();
        }

        let dropped_as = gone.map(|o| format!("dropped: {}", o.name().to_lowercase()));
        let (state, class) = match c.lane {
            Lane::Done | Lane::Past if dropped_as.is_some() => (
                dropped_as.as_deref().unwrap_or(""),
                gone.map(|o| o.id()).unwrap_or("plain"),
            ),
            Lane::Ready => ("ready for an agent", "accent"),
            Lane::Doing => ("started", "go"),
            Lane::Yours if c.blocked => ("yours, once the line reaches it", "caution"),
            Lane::Yours => ("needs you", "caution"),
            Lane::Held => ("held by another task", "plain"),
            Lane::Parked => ("parked until later", "plain"),
            Lane::Done | Lane::Past => ("finished", "go"),
        };
        let facts = gtk::Grid::new();
        facts.set_column_spacing(14);
        facts.set_row_spacing(5);
        facts.add_css_class("facts");
        let mut at = 0;
        let mut fact = |key: &str, value: gtk::Widget| {
            facts.attach(&label(key, &["dim"]), 0, at, 1, 1);
            facts.attach(&value, 1, at, 1, 1);
            at += 1;
        };
        let state_line = hbox(6);
        state_line.append(&label("●", &["lamp", class]));
        state_line.append(&label(state, &[]));
        fact("state", state_line.upcast());
        if let Some(start) = c.started.filter(|_| c.ended.is_none()) {
            let when_text = ui::when(s, start);
            let started_lbl = label(
                &format!("{} (at {when_text})", ui::ago(s.now - start)),
                &["num"],
            );
            self.clocks.watch(&started_lbl, move |now| {
                format!("{} (at {when_text})", ui::ago(now - start))
            });
            fact("started", started_lbl.upcast());
        }
        if let Some(hold) = c.hold.as_ref().filter(|_| c.ended.is_none()) {
            let (text, class) = match hold.state {
                HoldState::Held => (hold.who.clone(), "go"),
                HoldState::Unclaimed => (
                    "nobody on record: started without a claim".to_string(),
                    "dim",
                ),
                HoldState::Stale if hold.who.is_empty() => (
                    "nobody: it was started before the last boot".to_string(),
                    "stop",
                ),
                HoldState::Stale => (format!("nobody: {} is gone", hold.who), "stop"),
            };
            fact("held by", ui::wrapped(&text, &[class], 2).upcast());
        }
        if let Some(end) = c.ended {
            fact(
                if gone.is_some() { "closed" } else { "finished" },
                label(&ui::when(s, end), &["num"]).upcast(),
            );
        }
        let added_at = c.entry;
        let added_lbl = label(&ui::ago(s.now - added_at), &["num"]);
        self.clocks
            .watch(&added_lbl, move |now| ui::ago(now - added_at));
        fact("added", added_lbl.upcast());
        let short = label(c.short(), &["num", "mono"]);
        short.set_selectable(true);
        short.set_tooltip_text(Some(&c.uuid));
        let id_line = hbox(8);
        id_line.append(&short);
        id_line.append(&self.copy_button(c.short()));
        fact("uuid", id_line.upcast());
        if let Some(r) = &c.reference {
            fact("marker", chip(r, "sha").upcast());
        }
        let facts_card = vbox(0);
        facts_card.add_css_class("facts-card");
        facts_card.append(&facts);
        self.body.append(&facts_card);

        self.related(s, "Frees when it closes", &c.frees);
        self.related(s, "Waits on", &c.waits_on);

        let head = hbox(8);
        head.append(&label("Note", &["section"]));
        head.append(&ui::spring());
        let note_box = vbox(0);
        if open {
            let (me, nb, card) = (Rc::downgrade(self), note_box.downgrade(), c.clone());
            let edit = self.button(
                if note_text.is_some() {
                    "Edit"
                } else {
                    "Write one"
                },
                Some('e'),
                "",
                Rc::new(move || {
                    if let (Some(d), Some(nb)) = (me.upgrade(), nb.upgrade()) {
                        d.edit_note(&nb, &card, true);
                    }
                }),
            );
            ui::does(&edit, &format!("{uuid}:edit"));
            head.append(&edit);
        }
        self.body.append(&head);
        put_note(&note_box, note_text.as_deref());
        self.body.append(&note_box);
        // A draft left here is still being written.
        if open && self.left(|d| d.card == uuid && d.line.is_none()).is_some() {
            self.edit_note(&note_box, c, false);
        }

        self.body.append(&label(
            &match c.visits.len() {
                0 => "Visits".to_string(),
                n => format!("Visits ({n})"),
            },
            &["section"],
        ));
        if c.visits.is_empty() {
            self.body.append(&ui::wrapped(
                "Nobody has logged a visit yet.",
                &["empty"],
                2,
            ));
        }
        let rail = vbox(0);
        rail.add_css_class("visits");
        for v in c.visits.iter().rev() {
            let item = vbox(3);
            item.add_css_class("visit");
            let head = hbox(8);
            let ruling = is_ruling(&v.text, &s.you);
            head.append(&label(
                if ruling { "◆" } else { "●" },
                &["lamp", if ruling { "violet" } else { "accent" }],
            ));
            head.append(&label(&ui::when(s, v.at), &["num", "dim", "small"]));
            for sha in &v.shas {
                head.append(&chip(sha, "sha"));
            }
            item.append(&head);
            let text = ui::wrapped(&v.text, &["said"], 12);
            text.set_selectable(true);
            item.append(&text);
            rail.append(&item);
        }
        self.body.append(&rail);
    }

    /// Swaps the note for an editor holding it, or the draft the user left.
    fn edit_note(self: &Rc<Self>, slot: &gtk::Box, card: &Card, take_keyboard: bool) {
        ui::clear(slot);
        let left = self.left(|d| d.card == card.uuid && d.line.is_none());
        // Read now: the one the pane was drawn from may be older.
        let note = self.world.note(card);
        let draft = left.clone().unwrap_or_else(|| Draft {
            id: self.number(),
            card: card.uuid.clone(),
            line: None,
            text: note
                .clone()
                .unwrap_or_else(|| format!("# {}\n\n", card.title)),
            base: note.unwrap_or_default(),
            cursor: 0,
            sent: None,
        });
        let id = draft.id;
        let view = gtk::TextView::new();
        ui::named(&view, "note", &card.uuid);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_monospace(true);
        view.add_css_class("editor");
        let buffer = view.buffer();
        buffer.set_text(&draft.text);
        if left.is_some() {
            buffer.place_cursor(&buffer.iter_at_offset(draft.cursor));
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(260)
            .child(&view)
            .build();
        ui::named(&scroll, "editor", &card.uuid);
        slot.append(&scroll);
        // Back at the note as it was there is nothing to keep.
        let start = Rc::new(RefCell::new((left.is_none(), draft.clone())));
        let keep = {
            let (me, start) = (Rc::downgrade(self), start.clone());
            move |b: &gtk::TextBuffer| {
                let Some(d) = me.upgrade() else { return };
                let text = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
                let (same, first) = &*start.borrow();
                let last = d.draft(id).unwrap_or_else(|| first.clone());
                if *same && last.sent.is_none() && first.text == text {
                    d.forget(id);
                    return;
                }
                d.keep(Draft {
                    text,
                    cursor: b.cursor_position(),
                    ..last
                });
            }
        };
        buffer.connect_changed(keep.clone());
        buffer.connect_cursor_position_notify(keep);
        let row = hbox(6);
        row.set_margin_top(8);
        let save = gtk::Button::with_label("Save");
        save.add_css_class("act");
        save.add_css_class("go");
        save.set_sensitive(draft.sent.is_none());
        let (me, sl, sv, vw, from) = (
            Rc::downgrade(self),
            slot.downgrade(),
            save.downgrade(),
            view.downgrade(),
            start.clone(),
        );
        self.begin(Kind::Note, id, &view, move |went| {
            let (Some(d), Some(slot), Some(save), Some(view)) =
                (me.upgrade(), sl.upgrade(), sv.upgrade(), vw.upgrade())
            else {
                return;
            };
            let written = d.draft(id);
            if !went {
                save.set_sensitive(true);
                d.focus(&view);
                return;
            }
            let b = view.buffer();
            let saved = match &written {
                Some(draft) => draft.base.clone(),
                None => b.text(&b.start_iter(), &b.end_iter(), false).to_string(),
            };
            // Written on since, or about to be: the editor stays, and goes
            // on from what is saved by now.
            if written.is_some() || view.is_focus() {
                save.set_sensitive(true);
                let mut from = from.borrow_mut();
                from.0 = true;
                from.1.text.clone_from(&saved);
                from.1.base = saved;
                return;
            }
            d.end(id);
            // Not from Save or Cancel on to whatever is next to them.
            if ui::focus_of(&slot).is_some_and(|f| f.is_ancestor(&slot)) {
                d.root.grab_focus();
            }
            put_note(&slot, Some(saved.as_str()).filter(|t| !t.trim().is_empty()));
            d.redraw();
        });
        let (me, vw) = (Rc::downgrade(self), view.downgrade());
        save.connect_clicked(move |save| {
            let (Some(d), Some(v)) = (me.upgrade(), vw.upgrade()) else {
                return;
            };
            let b = v.buffer();
            let text = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
            let last = d.draft(id).unwrap_or_else(|| start.borrow().1.clone());
            let (uuid, base) = (last.card.clone(), last.base.clone());
            d.keep(Draft {
                text: text.clone(),
                cursor: b.cursor_position(),
                sent: Some(text.clone()),
                ..last
            });
            d.root.grab_focus();
            save.set_sensitive(false);
            d.send(Msg::Submit(Action::SaveNote { uuid, text, base }, id));
        });
        let me = Rc::downgrade(self);
        let cancel = gtk::Button::with_label("Cancel");
        cancel.add_css_class("act");
        cancel.connect_clicked(move |_| {
            if let Some(d) = me.upgrade() {
                d.forget(id);
                d.end(id);
                d.root.grab_focus();
                d.send(Msg::Reopen);
            }
        });
        row.append(&save);
        row.append(&cancel);
        slot.append(&row);
        // Esc leaves the editor the way Cancel does, without saving.
        let c = cancel.clone();
        on_escape(&view, move || c.emit_clicked());
        if take_keyboard {
            view.grab_focus();
        }
    }

    /// The pane as a form for a new task.
    pub fn show_new(self: &Rc<Self>, s: &Snapshot, title: &str, limit: usize) {
        ui::clear(&self.body);
        self.clocks.clear();
        self.keys.borrow_mut().clear();
        self.does.take();
        self.leave();
        self.shown.take();
        self.top(&[label("New task", &["section"])]);
        // The one left half written, unless this is another. One on its way
        // is no longer it: its answer would close the form over the next.
        let mut left = self.begun.take();
        let over = left.take_if(|b| b.gone() || !title.is_empty());
        self.aside
            .borrow_mut()
            .extend(over.filter(|b| b.sent.is_some() || !b.blank()));
        if left.is_none() && title.is_empty() {
            let mut aside = self.aside.borrow_mut();
            let last = aside.iter().rposition(|b| !b.gone());
            left = last.map(|at| aside.remove(at));
        }
        let id = left.as_ref().map_or_else(|| self.number(), |b| b.id);
        let project = s.pulse.projects.first().map(|p| p.name.clone());
        let begun = left.unwrap_or_else(|| Begun {
            id,
            now: Fields {
                title: title.to_string(),
                project: project.unwrap_or_default(),
                priority: 'M',
                mine: false,
                note: String::new(),
            },
            sent: None,
        });
        let first = begun.now.clone();
        let waits = begun.sent.is_some();
        *self.begun.borrow_mut() = Some(begun);

        let entry = gtk::Entry::new();
        entry.set_text(&first.title);
        entry.set_placeholder_text(Some("Imperative and short: Wire the victory screen"));
        entry.add_css_class("prompt");
        let count = label("", &["dim", "small", "num"]);
        let update = {
            let count = count.clone();
            move |entry: &gtk::Entry| {
                let n = entry.text().chars().count();
                count.set_label(&format!("{n} of {limit} characters"));
                if n > limit {
                    count.add_css_class("stop");
                } else {
                    count.remove_css_class("stop");
                }
            }
        };
        update(&entry);
        entry.connect_changed(update);
        self.title.set(Some(&entry));
        self.body.append(&label("Title", &["dim"]));
        self.body.append(&entry);
        self.body.append(&count);

        let mut names: Vec<String> = s.pulse.projects.iter().map(|p| p.name.clone()).collect();
        names.sort();
        let project = gtk::Entry::new();
        project.add_css_class("prompt");
        project.set_placeholder_text(Some("project"));
        project.set_text(&first.project);
        let hint = ui::wrapped(&names.join("  "), &["dim", "small"], 3);
        self.body.append(&label("Project", &["dim"]));
        self.body.append(&project);
        self.body.append(&hint);

        let row = hbox(6);
        let priority = Rc::new(Cell::new(first.priority));
        let buttons: Vec<gtk::ToggleButton> = ['H', 'M', 'L']
            .iter()
            .map(|p| {
                let b = gtk::ToggleButton::with_label(&p.to_string());
                b.add_css_class("act");
                b.set_active(*p == first.priority);
                row.append(&b);
                b
            })
            .collect();
        for (i, b) in buttons.iter().enumerate() {
            if i > 0 {
                b.set_group(Some(&buttons[0]));
            }
            let (priority, p) = (priority.clone(), ['H', 'M', 'L'][i]);
            b.connect_toggled(move |b| {
                if b.is_active() {
                    priority.set(p);
                }
            });
        }
        let mine = gtk::CheckButton::with_label("It needs my hands");
        mine.set_margin_start(10);
        mine.set_active(first.mine);
        row.append(&mine);
        self.body.append(&label("Priority", &["dim"]));
        self.body.append(&row);

        let note = gtk::TextView::new();
        note.set_wrap_mode(gtk::WrapMode::WordChar);
        note.set_monospace(true);
        note.add_css_class("editor");
        note.buffer().set_text(&first.note);
        // Esc in any field closes the form, the way it closes a card.
        for w in [
            entry.upcast_ref::<gtk::Widget>(),
            project.upcast_ref(),
            note.upcast_ref(),
        ] {
            let me = Rc::downgrade(self);
            on_escape(w, move || {
                if let Some(d) = me.upgrade() {
                    d.send(Msg::Close);
                }
            });
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(170)
            .child(&note)
            .build();
        self.body.append(&label("Note (optional)", &["dim"]));
        self.body.append(&scroll);

        let add = gtk::Button::with_label("Add the task");
        add.add_css_class("act");
        add.add_css_class("go");
        add.set_halign(gtk::Align::Start);
        add.set_sensitive(!waits);
        // Kept as it is, for when another card is opened over the form.
        let keep: Rc<dyn Fn()> = {
            let (me, entry, project, mine, note, priority) = (
                Rc::downgrade(self),
                entry.downgrade(),
                project.downgrade(),
                mine.downgrade(),
                note.downgrade(),
                priority.clone(),
            );
            Rc::new(move || {
                let (Some(d), Some(entry), Some(project), Some(mine), Some(note)) = (
                    me.upgrade(),
                    entry.upgrade(),
                    project.upgrade(),
                    mine.upgrade(),
                    note.upgrade(),
                ) else {
                    return;
                };
                let b = note.buffer();
                let now = Fields {
                    title: entry.text().to_string(),
                    project: project.text().to_string(),
                    priority: priority.get(),
                    mine: mine.is_active(),
                    note: b.text(&b.start_iter(), &b.end_iter(), false).to_string(),
                };
                let mut begun = d.begun.borrow_mut();
                let sent = begun.take().filter(|b| b.id == id).and_then(|b| b.sent);
                *begun = Some(Begun { id, now, sent });
            })
        };
        for w in [&entry, &project] {
            let keep = keep.clone();
            w.connect_changed(move |_| keep());
        }
        for b in &buttons {
            let keep = keep.clone();
            b.connect_toggled(move |_| keep());
        }
        let k = keep.clone();
        mine.connect_toggled(move |_| k());
        note.buffer().connect_changed(move |_| keep());
        let button = add.downgrade();
        self.begin(Kind::NewTask, id, &entry, move |_| {
            // Written on since, the form stays open for the next one.
            if let Some(b) = button.upgrade() {
                b.set_sensitive(true);
            }
        });
        // Weak: the title's own handler holds this.
        let submit: Rc<dyn Fn()> = {
            let (me, entry, project, mine, note, button) = (
                Rc::downgrade(self),
                entry.downgrade(),
                project.downgrade(),
                mine.downgrade(),
                note.downgrade(),
                add.downgrade(),
            );
            Rc::new(move || {
                let (Some(d), Some(entry), Some(project), Some(mine), Some(note), Some(button)) = (
                    me.upgrade(),
                    entry.upgrade(),
                    project.upgrade(),
                    mine.upgrade(),
                    note.upgrade(),
                    button.upgrade(),
                ) else {
                    return;
                };
                if entry.text().trim().is_empty() {
                    return;
                }
                if !button.is_sensitive() {
                    d.send(Msg::Said("The last one is still being added.".into()));
                    return;
                }
                button.set_sensitive(false);
                if let Some(b) = d.begun.borrow_mut().as_mut() {
                    b.sent = Some(b.now.clone());
                }
                let b = note.buffer();
                d.send(Msg::Submit(
                    Action::Add {
                        new: NewTask {
                            title: entry.text().to_string(),
                            project: Some(project.text().trim().to_string())
                                .filter(|p| !p.is_empty()),
                            priority: Some(priority.get()),
                            ..Default::default()
                        },
                        note: b.text(&b.start_iter(), &b.end_iter(), false).to_string(),
                        mine: mine.is_active(),
                    },
                    id,
                ));
            })
        };
        let run = submit.clone();
        add.connect_clicked(move |_| run());
        entry.connect_activate(move |_| submit());
        self.body.append(&add);
        // At the end of what is there already, not over it.
        entry.grab_focus_without_selecting();
        entry.set_position(-1);
    }

    fn related(&self, s: &Snapshot, title: &str, uuids: &[String]) {
        let cards: Vec<&Card> = uuids.iter().filter_map(|u| s.card(u)).collect();
        if cards.is_empty() {
            return;
        }
        self.body.append(&label(title, &["section"]));
        let list = vbox(2);
        for c in cards {
            let line = hbox(8);
            let lamp = if c.yours {
                ("■", "caution")
            } else {
                ("●", "accent")
            };
            line.append(&label(lamp.0, &["lamp", lamp.1]));
            let t = label(&c.title, &[]);
            t.set_ellipsize(gtk::pango::EllipsizeMode::End);
            t.set_hexpand(true);
            line.append(&t);
            line.append(&label("→", &["dim"]));
            let b = ui::row_button(&line, &["row", "slim"]);
            ui::does(&b, &format!("open:{}", c.uuid));
            let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
            b.connect_clicked(move |_| {
                let _ = tx.send_blocking(Msg::Open(uuid.clone()));
            });
            list.append(&b);
        }
        self.body.append(&list);
    }
}

/// Inline `code` and **bold** as Pango markup.
fn inline(text: &str) -> String {
    note::spans(text)
        .iter()
        .map(|s| {
            let t = esc(&s.text);
            match (s.code, s.bold) {
                (true, _) => format!("<span background=\"#00000048\">{t}</span>"),
                (false, true) => format!("<b>{t}</b>"),
                _ => t,
            }
        })
        .collect()
}

/// Fills `slot` with a card's note.
fn put_note(slot: &gtk::Box, text: Option<&str>) {
    ui::clear(slot);
    match text {
        Some(text) => slot.append(&render_note(text)),
        None => slot.append(&ui::wrapped(
            "No note. The card title carries everything.",
            &["empty"],
            2,
        )),
    }
}

fn render_note(text: &str) -> gtk::Box {
    let out = vbox(7);
    out.add_css_class("note");
    let mut blocks = note::parse(text).into_iter().peekable();
    // The first heading repeats the card title.
    if matches!(blocks.peek(), Some(Block::Heading(1, _))) {
        blocks.next();
    }
    for block in blocks {
        match block {
            Block::Heading(_, t) => out.append(&ui::wrapped(&t, &["note-head"], 3)),
            Block::Para(t) => {
                let l = ui::wrapped("", &["note-text"], 40);
                l.set_markup(&inline(&t));
                l.set_selectable(true);
                out.append(&l);
            }
            Block::Bullet { depth, check, text } => {
                let line = hbox(8);
                line.set_margin_start(depth as i32 * 16);
                let (glyph, class) = match check {
                    Some(true) => ("☑", "go"),
                    Some(false) => ("☐", "dim"),
                    None => ("•", "dim"),
                };
                let g = label(glyph, &[class]);
                g.set_valign(gtk::Align::Start);
                line.append(&g);
                let l = ui::wrapped("", &["note-text"], 40);
                l.set_markup(&inline(&text));
                l.set_selectable(true);
                if check == Some(true) {
                    l.add_css_class("dim");
                }
                line.append(&l);
                out.append(&line);
            }
            Block::Code(t) => {
                let l = label(&t, &["code"]);
                l.set_selectable(true);
                l.set_wrap(true);
                l.set_wrap_mode(gtk::pango::WrapMode::Char);
                out.append(&l);
            }
        }
    }
    out
}

/// Runs `f` when Esc is pressed in `w` (a field), and stops the key there.
fn on_escape(w: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            f();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(keys);
}
