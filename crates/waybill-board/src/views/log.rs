//! Log: every visit, ruling, finished and dropped task across all projects,
//! newest first, under a week of activity by the hour. A row of filters
//! reads one kind at a time.

use super::{Tx, open};
use crate::charts::{self, Canvas, Ribbon};
use crate::ui::{self, chip, hbox, label, vbox};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use waybill_core::clock::{self, DAY, HOUR};
use waybill_core::model::{Event, Kind, Outcome, Snapshot};

/// Which rows the list shows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Filter {
    All,
    Visits,
    Ended(Outcome),
}

impl Filter {
    fn keeps(self, e: &Event) -> bool {
        match self {
            Filter::All => true,
            Filter::Visits => matches!(e.kind, Kind::Visit | Kind::Ruling),
            Filter::Ended(o) => e.outcome == Some(o),
        }
    }
}

/// The list and what it needs to draw itself again when a filter changes.
struct Rows {
    list: gtk::Box,
    filters: gtk::Box,
    tx: Tx,
    filter: Cell<Filter>,
    snap: RefCell<Option<Rc<Snapshot>>>,
}

/// More rows than this and the list stops; the ribbon still counts them all.
const ROWS: usize = 220;

pub struct LogView {
    pub root: gtk::Box,
    summary: gtk::Label,
    ribbon: Canvas<Ribbon>,
    rows: Rc<Rows>,
}

impl LogView {
    pub fn new(tx: Tx) -> LogView {
        let root = vbox(12);
        root.add_css_class("log");
        let tile = vbox(6);
        tile.add_css_class("tile");
        let head = hbox(8);
        head.append(&label("The last seven days, by the hour", &["tile-title"]));
        head.append(&ui::spring());
        let summary = label("", &["dim"]);
        head.append(&summary);
        tile.append(&head);
        let ribbon = Canvas::new(
            0,
            ui::scaled(96.0),
            Ribbon {
                visits: vec![],
                done: vec![],
                days: vec![],
            },
            charts::ribbon,
        );
        tile.append(&ribbon.area);
        let list = vbox(2);
        let filters = hbox(6);
        filters.add_css_class("filters");
        root.append(&tile);
        root.append(&filters);
        root.append(&ui::scrolled(&list));
        let view = LogView {
            root,
            summary,
            ribbon,
            rows: Rc::new(Rows {
                list,
                filters,
                tx,
                filter: Cell::new(Filter::All),
                snap: RefCell::new(None),
            }),
        };
        view.apply_scale();
        view
    }

    pub fn apply_scale(&self) {
        self.ribbon.area.set_content_height(ui::scaled(96.0));
    }

    pub fn set(&self, s: &Rc<Snapshot>) {
        // Hours are counted on the local clock so the day marks fall on
        // local midnights.
        let local = |ts: i64| ts + s.offset;
        let this_hour = local(s.now).div_euclid(HOUR);
        let hours = 7 * 24;
        let mut visits = vec![0u32; hours];
        let mut done = vec![0u32; hours];
        for e in &s.log {
            let back = this_hour - local(e.at).div_euclid(HOUR);
            if (0..hours as i64).contains(&back) {
                let i = hours - 1 - back as usize;
                match e.kind {
                    Kind::Visit | Kind::Ruling => visits[i] += 1,
                    Kind::Done => done[i] += 1,
                    Kind::Dropped | Kind::Added => {}
                }
            }
        }
        let first_hour = this_hour - hours as i64 + 1;
        let days = (0..hours)
            .filter(|i| (first_hour + *i as i64).rem_euclid(24) == 0)
            .map(|i| (i, clock::day_label((first_hour + i as i64).div_euclid(24))))
            .collect();
        let dropped = s.pulse.dropped_week.total();
        let mut summary = format!(
            "{} visits · {} finished",
            s.pulse.visits_week, s.pulse.done_week
        );
        if dropped > 0 {
            summary.push_str(&format!(" · {dropped} dropped"));
        }
        summary.push_str(&format!(" · {} added", s.pulse.added_week));
        self.summary.set_label(&summary);
        self.ribbon.set(Ribbon { visits, done, days });
        *self.rows.snap.borrow_mut() = Some(s.clone());
        draw(&self.rows);
    }

    pub fn play(&self) {
        self.ribbon.play();
    }
}

/// The filter row, then the list under it.
fn draw(rows: &Rc<Rows>) {
    let snap = rows.snap.borrow();
    let Some(s) = snap.as_ref() else { return };
    let events: Vec<&Event> = s.log.iter().filter(|e| e.kind != Kind::Added).collect();

    ui::clear(&rows.filters);
    let count = |f: Filter| events.iter().filter(|e| f.keeps(e)).count();
    let mut choices = vec![(Filter::All, format!("all {}", events.len()), "plain")];
    for o in Outcome::ALL {
        let n = count(Filter::Ended(o));
        if n > 0 || matches!(o, Outcome::Done) {
            choices.push((
                Filter::Ended(o),
                format!("{} {} {n}", o.glyph(), o.name().to_lowercase()),
                o.id(),
            ));
        }
    }
    choices.push((
        Filter::Visits,
        format!("visits {}", count(Filter::Visits)),
        "plain",
    ));
    let current = rows.filter.get();
    for (f, text, class) in choices {
        let b = gtk::Button::with_label(&text);
        b.add_css_class("filter");
        b.add_css_class(class);
        if f == current {
            b.add_css_class("active");
        }
        ui::does(&b, &format!("filter:{f:?}"));
        let weak = Rc::downgrade(rows);
        b.connect_clicked(move |_| {
            if let Some(r) = weak.upgrade() {
                r.filter
                    .set(if r.filter.get() == f { Filter::All } else { f });
                // The rows go too, and one of them may have the keyboard.
                let place = r.filters.parent().map(|v| ui::Place::of(&v, None));
                draw(&r);
                if let Some(place) = place {
                    place.restore();
                }
            }
        });
        rows.filters.append(&b);
    }

    ui::clear(&rows.list);
    let local = |ts: i64| ts + s.offset;
    let today = local(s.now).div_euclid(DAY);
    let mut shown_day = None;
    let kept = count(current);
    let shown: Vec<&&Event> = events
        .iter()
        .filter(|e| current.keeps(e))
        .take(ROWS)
        .collect();
    if shown.is_empty() {
        rows.list.append(&ui::wrapped(
            if current == Filter::All {
                "Nothing has been visited this week."
            } else {
                "Nothing like that this week."
            },
            &["empty"],
            2,
        ));
    }
    for e in shown {
        let day = local(e.at).div_euclid(DAY);
        if shown_day != Some(day) {
            shown_day = Some(day);
            let name = match today - day {
                0 => "Today".to_string(),
                1 => "Yesterday".to_string(),
                _ => format!(
                    "{} {}",
                    clock::WEEKDAYS[clock::weekday(day)],
                    clock::day_label(day)
                ),
            };
            rows.list.append(&label(&name, &["section", "day-head"]));
        }
        rows.list.append(&row(s, e, &rows.tx));
    }
    if kept > ROWS {
        rows.list.append(&label(
            &format!("The newest {ROWS} of {kept} are listed"),
            &["dim", "small"],
        ));
    }
}

fn row(s: &Snapshot, e: &Event, tx: &Tx) -> gtk::Button {
    let line = hbox(12);
    let time = label(&ui::hm(s, e.at), &["num", "dim", "time"]);
    time.set_valign(gtk::Align::Start);
    line.append(&time);
    // A plain visit needs no mark; a close and a ruling stand out.
    let (glyph, class) = match (e.kind, e.outcome) {
        (Kind::Done, _) => ("✓", "go"),
        (Kind::Dropped, Some(o)) => (o.glyph(), o.id()),
        (Kind::Ruling, _) => ("◆", "violet"),
        _ => ("", "dim"),
    };
    let lamp = label(glyph, &["mark", class]);
    lamp.set_xalign(0.5);
    lamp.set_valign(gtk::Align::Start);
    line.append(&lamp);

    let body = vbox(3);
    body.set_hexpand(true);
    let head = hbox(8);
    head.append(&ui::project(&e.project));
    let title = match (e.kind, e.outcome) {
        (Kind::Dropped, Some(o)) => {
            let t = ui::struck(&e.title, o, &["row-title", "struck"], 1);
            t.set_hexpand(true);
            t
        }
        _ => label(&e.title, &["row-title"]),
    };
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_hexpand(true);
    head.append(&title);
    if e.kind == Kind::Done {
        head.append(&chip("finished", "go"));
    } else if let (Kind::Dropped, Some(o)) = (e.kind, e.outcome) {
        head.append(&ui::outcome(o));
    } else if e.kind == Kind::Ruling {
        head.append(&chip("ruling", "violet"));
    }
    for sha in e.shas.iter().take(3) {
        head.append(&chip(sha, "sha"));
    }
    body.append(&head);
    if !e.text.is_empty() {
        let text = match e.outcome {
            Some(Outcome::Duplicate) => format!("Covered by {}", e.text),
            _ => e.text.clone(),
        };
        body.append(&ui::wrapped(&text, &["said"], 3));
    }
    line.append(&body);

    let b = ui::row_button(&line, &["row", "log-row"]);
    ui::named(&b, &format!("log{}", e.at), &e.uuid);
    let (tx, uuid) = (tx.clone(), e.uuid.clone());
    b.connect_clicked(move |_| open(&tx, &uuid));
    b
}
