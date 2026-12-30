//! Small widget helpers shared by every view.

use crate::theme;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use waybill_core::clock;
use waybill_core::model::{Card, Snapshot};

pub fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

pub use bar_anchor::widgets::{clear, label};

pub fn markup(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label("", classes);
    l.set_markup(text);
    l
}

/// Scales a base pixel length by the active bar-anchor scale factor.
pub fn scaled(px: f64) -> i32 {
    (px * theme::scale()).round() as i32
}

/// Marks every named row/card widget under `root` whose uuid suffix matches
/// `uuid` with the `selected` CSS class, clearing it from all others.
pub fn mark_selected(root: &impl IsA<gtk::Widget>, uuid: Option<&str>) {
    let want = uuid.filter(|u| !u.is_empty());
    each(root.as_ref(), &mut |w| {
        let name = w.widget_name();
        if let Some((_, id)) = name.as_str().split_once(':') {
            if want == Some(id) {
                w.add_css_class("selected");
            } else {
                w.remove_css_class("selected");
            }
        }
    });
}

/// A label that wraps to at most `lines` lines, then ends in an ellipsis,
/// and takes the width there is.
pub fn wrapped(text: &str, classes: &[&str], lines: i32) -> gtk::Label {
    let l = bar_anchor::widgets::wrapped(text, classes, Some(lines));
    l.set_hexpand(true);
    l
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

/// The lamp's state as the shared status a lamp shows.
pub fn lamp_status(state: waybill_core::lamp::State) -> bar_anchor::widgets::Status {
    use bar_anchor::widgets::Status;
    use waybill_core::lamp::State;
    match state {
        State::Calm => Status::Idle,
        State::NeedsYou => Status::Caution,
        State::Alarm | State::Error => Status::Stop,
    }
}

/// Pushes everything after it to the far end of a box.
pub fn spring() -> gtk::Box {
    let s = hbox(0);
    s.set_hexpand(true);
    s
}

pub fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let s = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(child)
        .build();
    s.set_vexpand(true);
    s
}

/// The same, scrolling sideways too, for a page wider than a half-tiled
/// window.
pub fn scrolled_wide(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let s = scrolled(child);
    s.set_hscrollbar_policy(gtk::PolicyType::Automatic);
    s
}

/// A project name behind a dot of its color.
pub fn project(name: &str) -> gtk::Label {
    let shown = if name.is_empty() { "no project" } else { name };
    let color = theme::current().project(name).hex();
    let l = markup(
        &format!("<span foreground=\"{color}\">●</span> {}", esc(shown)),
        &["project"],
    );
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l
}

pub fn chip(text: &str, class: &str) -> gtk::Label {
    let l = label(text, &["chip", class]);
    l.set_valign(gtk::Align::Center);
    l
}

/// How a closed card ended, as a chip with its mark: "⊘ won't do".
pub fn outcome(o: waybill_core::model::Outcome) -> gtk::Label {
    let l = chip(
        &format!("{} {}", o.glyph(), o.name().to_lowercase()),
        o.id(),
    );
    l.add_css_class("outcome");
    l
}

/// A dropped card's title: struck through in its reason's color.
pub fn struck(
    title: &str,
    o: waybill_core::model::Outcome,
    classes: &[&str],
    lines: i32,
) -> gtk::Label {
    let l = wrapped("", classes, lines);
    l.set_markup(&format!(
        "<span strikethrough=\"true\" strikethrough_color=\"{}\">{}</span>",
        theme::current().outcome(o).hex(),
        esc(title)
    ));
    l
}

/// The priority letter as a small badge; nothing for a task without one.
pub fn priority(p: char) -> Option<gtk::Label> {
    let class = match p {
        'H' => "pri-h",
        'M' => "pri-m",
        'L' => "pri-l",
        _ => return None,
    };
    Some(chip(&p.to_string(), class))
}

pub fn tag_class(tag: &str) -> &'static str {
    match tag {
        "bug" => "stop",
        "research" => "accent",
        "verify" => "caution",
        _ => "plain",
    }
}

/// A clock time in the snapshot's zone.
pub fn hm(s: &Snapshot, ts: i64) -> String {
    clock::hm(ts + s.offset)
}

/// "today 09:22", "yesterday 17:05" or "Nov 12".
pub fn when(s: &Snapshot, ts: i64) -> String {
    let day = |t: i64| (t + s.offset).div_euclid(clock::DAY);
    match day(s.now) - day(ts) {
        0 => hm(s, ts),
        1 => format!("yesterday {}", hm(s, ts)),
        _ => clock::day_label(day(ts)),
    }
}

/// How long a card has been open, or how long it has been held.
pub fn age(s: &Snapshot, c: &Card) -> String {
    clock::span(s.now - c.started.unwrap_or(c.entry))
}

/// "just now", "7 min ago", "3 d ago".
pub fn ago(seconds: i64) -> String {
    match clock::span(seconds).as_str() {
        "now" => "just now".to_string(),
        span => format!("{span} ago"),
    }
}

/// How often something that pulses is drawn, in milliseconds.
const BEAT: u64 = 120;
/// How often a window nobody can see is asked whether it is seen again.
const UNSEEN: u64 = 2_000;

/// Calls `step` about eight times a second while `widget` is on screen. A
/// timer, because a tick callback runs the frame clock at the display's
/// full rate however rarely it draws. Every widget's timer fires at the
/// same moments, so many of them still cost one frame.
pub fn pulse<W: IsA<gtk::Widget>>(widget: &W, step: impl Fn(&W) + 'static) {
    fn arm<W: IsA<gtk::Widget>>(
        w: glib::WeakRef<W>,
        shown: Rc<Cell<u64>>,
        born: u64,
        step: Rc<dyn Fn(&W)>,
        every: u64,
    ) {
        let now = (glib::monotonic_time() / 1000) as u64;
        let wait = Duration::from_millis(every - now % every);
        glib::timeout_add_local_once(wait, move || {
            let Some(widget) = w.upgrade().filter(|_| shown.get() == born) else {
                return;
            };
            let unseen = widget
                .root()
                .and_downcast::<gtk::Window>()
                .is_some_and(|w| w.is_suspended());
            if !unseen {
                step(&widget);
            }
            arm(w, shown, born, step, if unseen { UNSEEN } else { BEAT });
        });
    }
    // Which showing a timer belongs to: hidden, or shown again, it stops.
    let shown = Rc::new(Cell::new(0u64));
    let step: Rc<dyn Fn(&W)> = Rc::new(step);
    let start = {
        let shown = shown.clone();
        move |w: &W| {
            shown.set(shown.get() + 1);
            arm(
                w.downgrade(),
                shown.clone(),
                shown.get(),
                step.clone(),
                BEAT,
            );
        }
    };
    if widget.is_mapped() {
        start(widget);
    }
    widget.connect_map(start);
    widget.connect_unmap(move |_| shown.set(shown.get() + 1));
}

/// Makes a lamp beat while it is on screen.
pub fn beat(lamp: &gtk::Label) {
    if !crate::charts::animated() {
        return;
    }
    let born = std::time::Instant::now();
    pulse(lamp, move |l| {
        let phase = born.elapsed().as_secs_f64() * std::f64::consts::PI / 1.1;
        l.set_opacity(0.675 + 0.325 * phase.cos());
    });
}

/// Weak references to relative-time labels updated in-place on a 60s timer
/// without rebuilding widgets. A label that is gone leaves by itself.
type ClockEntry = (glib::WeakRef<gtk::Label>, Box<dyn Fn(i64) -> String>);

#[derive(Default)]
pub struct Clocks(RefCell<Vec<ClockEntry>>);

impl Clocks {
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    pub fn watch(&self, label: &gtk::Label, format: impl Fn(i64) -> String + 'static) {
        self.0
            .borrow_mut()
            .push((label.downgrade(), Box::new(format)));
    }

    pub fn update(&self, now: i64) {
        self.0.borrow_mut().retain(|(w, f)| {
            let Some(l) = w.upgrade() else {
                return false;
            };
            let next = f(now);
            if l.text().as_str() != next {
                l.set_label(&next);
            }
            true
        });
    }
}

fn each(w: &gtk::Widget, f: &mut impl FnMut(&gtk::Widget)) {
    f(w);
    let mut child = w.first_child();
    while let Some(c) = child {
        each(&c, f);
        child = c.next_sibling();
    }
}

fn scrollers(root: &gtk::Widget) -> Vec<gtk::ScrolledWindow> {
    let mut out = Vec::new();
    each(root, &mut |w| {
        if let Some(s) = w.downcast_ref::<gtk::ScrolledWindow>() {
            out.push(s.clone());
        }
    });
    out
}

/// Where the user was in a view about to be rebuilt: how far each list is
/// scrolled, and the row or button the keyboard was on.
pub struct Place {
    root: gtk::Widget,
    /// What holds the keyboard until the new widgets do; `None` leaves it
    /// on nothing.
    rest: Option<gtk::Widget>,
    scrolled: Vec<f64>,
    focused: Option<String>,
}

/// A view that was rebuilt and has not been drawn since.
struct Waiting {
    root: glib::WeakRef<gtk::Widget>,
    place: Option<Place>,
    frames: u32,
}

thread_local! {
    /// One entry for each view with a restore on its way, however often it
    /// is rebuilt before its next frame.
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
}

fn waiting<T>(root: &gtk::Widget, f: impl FnOnce(&mut Waiting) -> T) -> Option<T> {
    WAITING.with(|all| {
        let mut all = all.borrow_mut();
        all.retain(|w| w.root.upgrade().is_some());
        all.iter_mut()
            .find(|w| w.root.upgrade().as_ref() == Some(root))
            .map(f)
    })
}

/// The widget in the window that `w` is in with the keyboard on it.
pub fn focus_of(w: &impl IsA<gtk::Widget>) -> Option<gtk::Widget> {
    w.as_ref()
        .root()
        .and_then(|r| gtk::prelude::RootExt::focus(&r))
}

/// Takes the keyboard off whatever has it in the window `w` is in, so that
/// no key reaches anything until something is chosen again.
pub fn unfocus(w: &impl IsA<gtk::Widget>) {
    if let Some(window) = w.as_ref().root().and_downcast::<gtk::Window>() {
        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
    }
}

impl Place {
    /// Remembers it, and moves the keyboard to `rest` so that losing the
    /// focused row does not scroll the list to another one, or hand its
    /// keys to one.
    pub fn of(root: &impl IsA<gtk::Widget>, rest: Option<&gtk::Widget>) -> Place {
        let root: gtk::Widget = root.clone().upcast();
        // Rebuilt again before it was drawn: the user is where they were
        // before the first time.
        let before = waiting(&root, |w| w.place.take()).flatten();
        let on = focus_of(&root);
        let at_rest = on.is_none() || on.as_ref() == rest;
        let focus = on.filter(|f| f.is_ancestor(&root));
        if focus.is_some() {
            match rest {
                Some(r) => {
                    r.grab_focus();
                }
                None => unfocus(&root),
            }
        }
        let focused = focus.map(|f| f.widget_name().to_string());
        match before {
            Some(before) => Place {
                focused: focused.or(before.focused.filter(|_| at_rest)),
                ..before
            },
            None => Place {
                scrolled: scrollers(&root)
                    .iter()
                    .map(|s| s.vadjustment().value())
                    .collect(),
                root,
                rest: rest.cloned(),
                focused,
            },
        }
    }

    /// Goes back to it once the new widgets have their sizes.
    pub fn restore(self) {
        let root = self.root.clone();
        let mut place = Some(self);
        waiting(&root, |w| {
            w.frames = 0;
            w.place = place.take();
        });
        if place.is_none() {
            return;
        }
        WAITING.with(|all| {
            all.borrow_mut().push(Waiting {
                root: root.downgrade(),
                place,
                frames: 0,
            });
        });
        root.add_tick_callback(|root, _| {
            let ready = waiting(root, |w| {
                w.frames += 1;
                w.frames >= 2
            });
            if ready == Some(false) {
                return glib::ControlFlow::Continue;
            }
            let place = waiting(root, |w| w.place.take()).flatten();
            WAITING.with(|all| {
                all.borrow_mut()
                    .retain(|w| w.root.upgrade().as_ref() != Some(root));
            });
            if let Some(place) = place {
                place.go();
            }
            glib::ControlFlow::Break
        });
    }

    fn go(self) {
        // Not when the user has put the keyboard somewhere else meanwhile.
        let on = focus_of(&self.root);
        let at_rest = on.is_none() || on == self.rest;
        if let Some(name) = self
            .focused
            .as_deref()
            .filter(|n| at_rest && n.contains(':'))
        {
            let mut found = None;
            each(&self.root, &mut |w| {
                if found.is_none() && w.widget_name() == name {
                    found = Some(w.clone());
                }
            });
            if let Some(w) = found {
                w.grab_focus();
            }
        }
        let now = scrollers(&self.root);
        if now.len() == self.scrolled.len() {
            for (s, at) in now.iter().zip(&self.scrolled) {
                s.vadjustment().set_value(*at);
            }
        }
    }
}

/// The name a card's row goes by, so the keyboard finds it again after the
/// list is rebuilt.
pub fn named(w: &impl IsA<gtk::Widget>, what: &str, uuid: &str) {
    w.as_ref().set_widget_name(&format!("{what}:{uuid}"));
}

/// Whether two readings would draw the same, but for the time and for
/// urgency, which grows by itself and is only drawn as an order.
pub fn same_list(a: &Snapshot, b: &Snapshot) -> bool {
    a.same_content(b) && a.same_order(b)
}

/// A flat, full-width button around `child`.
pub fn row_button(child: &impl IsA<gtk::Widget>, classes: &[&str]) -> gtk::Button {
    let b = gtk::Button::builder().child(child).build();
    b.set_has_frame(false);
    for c in classes {
        b.add_css_class(c);
    }
    b
}

/// Breaks `text` into at most `lines` lines of `width` characters, ending
/// the last one with an ellipsis when it does not fit.
pub fn wrap(text: &str, width: usize, lines: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    for word in text.split_whitespace() {
        let full = out.len() >= lines;
        let cur = out.last_mut().expect("never empty");
        let need = cur.chars().count() + usize::from(!cur.is_empty()) + word.chars().count();
        if need <= width || cur.is_empty() {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        } else if full {
            cur.push('…');
            return fit(out, width);
        } else {
            out.push(word.to_string());
        }
    }
    fit(out, width)
}

fn fit(mut lines: Vec<String>, width: usize) -> Vec<String> {
    for l in &mut lines {
        if l.chars().count() > width {
            *l = l.chars().take(width.saturating_sub(1)).collect::<String>() + "…";
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Snapshot {
        waybill_core::demo::snapshot(1_795_014_905, clock::Zone::Fixed(0))
    }

    #[test]
    fn a_failed_read_keeps_what_was_drawn() {
        let good = demo();
        let failed = || Snapshot::failed(1, clock::Zone::Fixed(0), "no task".into());
        let shown = Snapshot::after(&good, failed());
        assert_eq!(shown.cards, good.cards);
        assert_eq!(shown.error.as_deref(), Some("no task"));
        assert!(Snapshot::after(&shown, good.clone()).error.is_none());
        assert!(
            Snapshot::after(&Snapshot::default(), failed())
                .error
                .is_some()
        );
    }

    #[test]
    fn only_a_change_is_a_change() {
        let a = demo();
        let mut b = a.clone();
        b.now += 30;
        b.cards.iter_mut().for_each(|c| c.urgency += 0.001);
        assert!(same_list(&a, &b));
        b.cards[0].title.push('!');
        assert!(!same_list(&a, &b));
    }

    #[test]
    fn wraps_station_names() {
        assert_eq!(
            wrap("Net autoload, ENet, handshake", 16, 2),
            ["Net autoload,", "ENet, handshake"]
        );
        assert_eq!(
            wrap("Loopback playtest at 0 and 150 ms", 12, 2),
            ["Loopback", "playtest at…"]
        );
        assert_eq!(wrap("Supercalifragilistic", 8, 2), ["Superca…"]);
        assert_eq!(wrap("", 8, 2), [""]);
    }
}
