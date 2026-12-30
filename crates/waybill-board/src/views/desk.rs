//! Desk: the user's own queue, ordered by how much work each task frees.

use super::{Tx, open};
use crate::charts::{self, Canvas, Ring};
use crate::shell::Msg;
use crate::theme::{self, Rgba};
use crate::ui::{self, chip, hbox, label, vbox};
use gtk::prelude::*;
use waybill_core::clock;
use waybill_core::model::{Card, Lane, Snapshot};
use waybill_core::plan;
use waybill_core::say::Action;

pub struct DeskView {
    pub root: gtk::Box,
    side: gtk::Box,
    headline: gtk::Label,
    list: gtk::Box,
    ring: Canvas<Ring>,
    legend: gtk::Box,
    facts: gtk::Box,
    tx: Tx,
    clocks: ui::Clocks,
}

impl DeskView {
    pub fn new(tx: Tx) -> DeskView {
        let root = hbox(16);
        root.add_css_class("desk");

        let main = vbox(14);
        let headline = ui::wrapped("", &["headline"], 3);
        let list = vbox(6);
        main.append(&headline);
        main.append(&ui::scrolled(&list));
        main.set_hexpand(true);

        let side = vbox(12);
        let tile = vbox(10);
        tile.add_css_class("tile");
        tile.append(&label("Who the open work waits on", &["tile-title"]));
        let ring = Canvas::new(
            0,
            ui::scaled(210.0),
            Ring {
                parts: vec![],
                big: String::new(),
                small: String::new(),
            },
            charts::ring,
        );
        tile.append(&ring.area);
        let legend = vbox(4);
        tile.append(&legend);
        let facts = vbox(8);
        side.append(&tile);
        side.append(&facts);

        root.append(&main);
        // It scrolls in a short window, and stays as narrow as it is.
        let side_scroll = ui::scrolled(&side);
        side_scroll.set_hexpand(false);
        root.append(&side_scroll);
        let view = DeskView {
            root,
            side,
            headline,
            list,
            ring,
            legend,
            facts,
            tx,
            clocks: ui::Clocks::default(),
        };
        view.apply_scale();
        view
    }

    pub fn update_time(&self, now: i64) {
        self.clocks.update(now);
    }

    pub fn apply_scale(&self) {
        self.side.set_size_request(ui::scaled(330.0), -1);
        self.ring.area.set_content_height(ui::scaled(210.0));
    }

    pub fn set(&self, s: &Snapshot) {
        let pal = theme::current();
        let p = &s.pulse;
        let warn = pal.warn.hex();
        let head = plan::headline(s);
        let mut text = ui::esc(&head.count);
        if let Some(holding) = &head.holding {
            text.push_str(&format!(
                " <span foreground=\"{warn}\">{}</span>",
                ui::esc(holding)
            ));
        }
        self.headline.set_markup(&text);

        ui::clear(&self.list);
        self.clocks.clear();
        let desk = plan::desk(s);
        let most = desk.most;
        let freeing = &desk.frees;
        if !freeing.is_empty() {
            self.list.append(&label("Frees the most", &["section"]));
            for c in freeing {
                self.list.append(&row(s, c, most, &self.tx, &self.clocks));
            }
        }
        let decisions = &desk.decisions;
        if !decisions.is_empty() {
            self.list.append(&label("Decisions", &["section"]));
            for c in decisions {
                self.list.append(&row(s, c, most, &self.tx, &self.clocks));
                // The options, one click each, parsed during load.
                let options = &c.options;
                if !options.is_empty() {
                    let shown: Vec<&String> = options.iter().take(4).collect();
                    let stack_opts = shown.len() > 2
                        || shown.iter().map(|o| o.chars().count()).sum::<usize>() > 64;
                    let strip = if stack_opts { vbox(5) } else { ui::hbox(6) };
                    strip.add_css_class("options");
                    for option in shown {
                        let b = gtk::Button::with_label(option);
                        b.add_css_class("act");
                        b.add_css_class(if c.pick.as_ref() == Some(option) {
                            "pick"
                        } else {
                            "choice"
                        });
                        if stack_opts {
                            b.set_halign(gtk::Align::Start);
                        }
                        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                            l.set_max_width_chars(44);
                        }
                        b.set_tooltip_text(Some(option));
                        ui::named(&b, "press", &format!("rule:{}:{option}", c.uuid));
                        let (tx, uuid, choice) = (self.tx.clone(), c.uuid.clone(), option.clone());
                        b.connect_clicked(move |_| {
                            let _ = tx
                                .send_blocking(Msg::Do(Action::Rule(uuid.clone(), choice.clone())));
                        });
                        strip.append(&b);
                    }
                    self.list.append(&strip);
                }
            }
        }
        // Forks its agents settled themselves: keep the pick, or use
        // another option and file the rework.
        if !desk.heads_ups.is_empty() {
            self.list.append(&label("Picks to look over", &["section"]));
            for c in &desk.heads_ups {
                self.list.append(&row(s, c, most, &self.tx, &self.clocks));
                let block = vbox(6);
                block.add_css_class("options");
                for h in &c.heads_ups {
                    let why = h
                        .why
                        .as_deref()
                        .map(|w| format!(" Why: {w}"))
                        .unwrap_or_default();
                    let line = ui::wrapped(
                        &format!("{}: went with {}.{why}", h.question, h.pick),
                        &["small", "why", "heads-up"],
                        3,
                    );
                    block.append(&line);
                }
                let mut overturns: Vec<(String, String, String)> = Vec::new();
                for h in &c.heads_ups {
                    for option in h.options.iter().filter(|o| **o != h.pick) {
                        overturns.push((
                            format!("Overturn: {option}"),
                            format!(
                                "Overturn {}: file a task to redo it with {option}",
                                h.question
                            ),
                            h.overturn_with(option),
                        ));
                    }
                }
                let total_chars: usize = "Keep the picks".len()
                    + overturns
                        .iter()
                        .map(|(l, _, _)| l.chars().count())
                        .sum::<usize>();
                let stack_opts = 1 + overturns.len() > 2 || total_chars > 64;
                let strip = if stack_opts { vbox(5) } else { ui::hbox(6) };
                let keep = gtk::Button::with_label("Keep the picks");
                keep.add_css_class("act");
                keep.add_css_class("pick");
                if stack_opts {
                    keep.set_halign(gtk::Align::Start);
                }
                let picks: Vec<&str> = c.heads_ups.iter().map(|h| h.pick.as_str()).collect();
                ui::named(
                    &keep,
                    "press",
                    &format!("keep:{}:{}", c.uuid, picks.join("/")),
                );
                let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
                keep.connect_clicked(move |_| {
                    let _ = tx.send_blocking(Msg::Do(Action::Keep(uuid.clone())));
                });
                strip.append(&keep);
                for (text, tip, o) in overturns {
                    let b = gtk::Button::with_label(&text);
                    b.add_css_class("act");
                    b.add_css_class("choice");
                    if stack_opts {
                        b.set_halign(gtk::Align::Start);
                    }
                    if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        l.set_max_width_chars(44);
                    }
                    b.set_tooltip_text(Some(&tip));
                    ui::named(&b, "press", &format!("overturn:{}:{tip}", c.uuid));
                    let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
                    b.connect_clicked(move |_| {
                        let _ =
                            tx.send_blocking(Msg::Do(Action::Overturn(uuid.clone(), o.clone())));
                    });
                    strip.append(&b);
                }
                block.append(&strip);
                self.list.append(&block);
            }
        }
        if !desk.hands.is_empty() {
            self.list
                .append(&label("Your hands, by project", &["section"]));
        }
        for c in &desk.hands {
            self.list.append(&row(s, c, most, &self.tx, &self.clocks));
        }
        if s.lane(Lane::Yours).is_empty() {
            self.list.append(&ui::wrapped(
                "Tasks tagged for your hands, and decisions, show up here.",
                &["empty"],
                3,
            ));
        }

        let lanes = p.lanes;
        let parts: [(&str, u32, Rgba); 5] = [
            ("you", lanes.yours, pal.warn),
            ("agents, ready now", lanes.ready, pal.accent),
            ("agents, started", lanes.doing, pal.ok),
            ("another task", lanes.held, pal.dim),
            ("a later date", lanes.parked, pal.dim.with_alpha(0.45)),
        ];
        self.ring.set(Ring {
            parts: parts.iter().map(|(_, v, c)| (*v as f64, *c)).collect(),
            big: lanes.open().to_string(),
            small: "open tasks".into(),
        });
        ui::clear(&self.legend);
        for (name, v, color) in parts {
            let line = hbox(8);
            line.append(&ui::markup(
                &format!(
                    "<span foreground=\"{}\">●</span> {name}",
                    color.with_alpha(1.0).hex()
                ),
                &[],
            ));
            line.append(&ui::spring());
            line.append(&label(&v.to_string(), &["num", "bright"]));
            self.legend.append(&line);
        }

        ui::clear(&self.facts);
        let fact = |big: String, small: &str| {
            let t = vbox(2);
            t.add_css_class("tile");
            t.append(&label(&big, &["fact", "num"]));
            t.append(&ui::wrapped(small, &["dim"], 2));
            t
        };
        self.facts.append(&fact(
            p.decisions_open.to_string(),
            if p.decisions_open == 1 {
                "decision is open"
            } else {
                "decisions are open"
            },
        ));
        let ruled = p.picks_taken + p.picks_passed;
        if ruled > 0 {
            self.facts.append(&fact(
                format!("{} of {ruled}", p.picks_taken),
                "rulings took the agent's pick, over six weeks",
            ));
        }
        if let Some(h) = p.decision_hours {
            let shown = if h >= 48.0 {
                format!("{:.0} d", h / 24.0)
            } else {
                format!("{h:.0} h")
            };
            self.facts.append(&fact(
                shown,
                "a decision stays open, at the median over six weeks",
            ));
        }
    }

    pub fn play(&self) {
        self.ring.play();
    }
}

fn row(s: &Snapshot, c: &Card, most: usize, tx: &Tx, clocks: &ui::Clocks) -> gtk::Button {
    let pal = theme::current();
    let line = hbox(14);

    let mark = vbox(0);
    mark.add_css_class("desk-mark");
    mark.set_size_request(ui::scaled(66.0), -1);
    mark.set_valign(gtk::Align::Center);
    if !c.frees.is_empty() {
        let n = label(&c.frees.len().to_string(), &["big", "num", "caution"]);
        n.set_xalign(0.5);
        let w = label("frees", &["small", "caution"]);
        w.set_xalign(0.5);
        mark.append(&n);
        mark.append(&w);
    } else {
        let glyph = if c.decision { "◆" } else { "■" };
        let l = label(
            glyph,
            &["glyph", if c.decision { "violet" } else { "caution" }],
        );
        l.set_xalign(0.5);
        mark.append(&l);
    }
    line.append(&mark);

    let mid = vbox(4);
    mid.set_hexpand(true);
    mid.append(&ui::wrapped(&c.title, &["row-title"], 2));
    let meta = hbox(6);
    meta.append(&ui::project(&c.project));
    if let Some(p) = ui::priority(c.priority) {
        meta.append(&p);
    }
    if c.decision {
        meta.append(&chip("decision", "violet"));
    }
    if c.blocked {
        meta.append(&chip(&format!("waits on {}", c.waits_on.len()), "plain"));
    }
    let since = c.started.unwrap_or(c.entry);
    let age_lbl = label(
        &match ui::age(s, c).as_str() {
            "now" => "new".to_string(),
            age => format!("open {age}"),
        },
        &["dim", "small"],
    );
    clocks.watch(&age_lbl, move |now| {
        match clock::span(now - since).as_str() {
            "now" => "new".to_string(),
            age => format!("open {age}"),
        }
    });
    meta.append(&age_lbl);
    mid.append(&meta);
    if !c.frees.is_empty() {
        let names: Vec<&str> = c
            .frees
            .iter()
            .filter_map(|u| s.card(u))
            .map(|f| f.title.as_str())
            .collect();
        mid.append(&ui::wrapped(
            &format!("then: {}", names.join(" · ")),
            &["dim", "small"],
            2,
        ));
    }
    line.append(&mid);

    if !c.frees.is_empty() {
        let bar = Canvas::new(
            ui::scaled(130.0),
            ui::scaled(9.0),
            vec![
                (c.frees.len() as f64, pal.warn),
                ((most - c.frees.len()) as f64, pal.fg.with_alpha(0.0)),
            ],
            |f, parts: &Vec<(f64, Rgba)>| charts::split(f, parts),
        );
        bar.area.set_valign(gtk::Align::Center);
        line.append(&bar.area);
    }

    let b = ui::row_button(&line, &["row"]);
    ui::named(&b, "row", &c.uuid);
    let (tx, uuid) = (tx.clone(), c.uuid.clone());
    b.connect_clicked(move |_| open(&tx, &uuid));
    b
}
