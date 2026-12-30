//! Pulse: the charts. What gets added and finished, who the open work
//! waits on, when the work happens, where it goes and how long it takes.

use crate::charts::{self, Canvas, Ring};
use crate::theme::{self, Rgba};
use crate::ui::{self, hbox, label, vbox};
use gtk::prelude::*;
use std::cell::RefCell;
use waybill_core::model::{Outcome, Snapshot};
use waybill_core::pulse::{Bucket, DayStat};

struct Stat {
    root: gtk::Box,
    value: gtk::Label,
    aside: gtk::Label,
    spark: charts::Spark,
}

/// The quiet words at the far end of a tile's title. They end in an ellipsis
/// before they make the page wider than its window.
fn aside(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(text, classes);
    l.set_hexpand(true);
    l.set_xalign(1.0);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l
}

fn stat(title: &str) -> Stat {
    let root = vbox(2);
    root.add_css_class("tile");
    root.set_hexpand(true);
    let top = hbox(6);
    top.append(&label(title, &["tile-title"]));
    let aside = aside("", &["dim", "small", "num"]);
    top.append(&aside);
    let value = label("0", &["stat", "num"]);
    let spark = Canvas::new(
        0,
        ui::scaled(36.0),
        (vec![], theme::current().accent),
        |f, d: &(Vec<f32>, Rgba)| charts::spark(f, &d.0, d.1),
    );
    root.append(&top);
    root.append(&value);
    root.append(&spark.area);
    Stat {
        root,
        value,
        aside,
        spark,
    }
}

fn tile(title: &str, note: &str, chart: &impl IsA<gtk::Widget>) -> gtk::Box {
    let t = vbox(8);
    t.add_css_class("tile");
    t.set_hexpand(true);
    let head = hbox(8);
    head.append(&label(title, &["tile-title"]));
    head.append(&aside(note, &["dim", "small"]));
    t.append(&head);
    t.append(chart);
    t
}

pub struct PulseView {
    pub root: gtk::Box,
    stats: [Stat; 4],
    flow: Canvas<Vec<DayStat>>,
    open: Canvas<Vec<DayStat>>,
    punch: Canvas<Vec<Vec<u32>>>,
    cycle: Canvas<Vec<Bucket>>,
    ring: Canvas<Ring>,
    ring_tile: gtk::Box,
    ring_legend: gtk::Box,
    projects: gtk::Box,
    sparks: RefCell<Vec<charts::Spark>>,
}

impl PulseView {
    pub fn new() -> PulseView {
        let root = vbox(0);
        root.add_css_class("pulse");
        let page = vbox(12);

        let stats = [
            stat("Finished today"),
            stat("Finished this week"),
            stat("Visits this week"),
            stat("Open now"),
        ];
        let row = hbox(12);
        row.set_homogeneous(true);
        for s in &stats {
            row.append(&s.root);
        }
        page.append(&row);

        let flow = Canvas::new(0, ui::scaled(280.0), Vec::new(), |f, d: &Vec<DayStat>| {
            charts::flow(f, d)
        });
        let ring = Canvas::new(
            0,
            ui::scaled(195.0),
            Ring {
                parts: vec![],
                big: String::new(),
                small: String::new(),
            },
            charts::ring,
        );
        let ring_legend = vbox(4);
        let ring_box = vbox(10);
        ring_box.append(&ring.area);
        ring_box.append(&ring_legend);
        let row = hbox(12);
        let flow_tile = tile(
            "Flow",
            "finished above the line, dropped below, added dashed; six weeks",
            &flow.area,
        );
        let ring_tile = tile("This week", "", &ring_box);
        ring_tile.set_hexpand(false);
        row.append(&flow_tile);
        row.append(&ring_tile);
        page.append(&row);

        let open = Canvas::new(0, ui::scaled(240.0), Vec::new(), |f, d: &Vec<DayStat>| {
            charts::open_work(f, d)
        });
        let punch = Canvas::new(0, ui::scaled(240.0), Vec::new(), |f, d: &Vec<Vec<u32>>| {
            charts::punch(f, d)
        });
        let row = hbox(12);
        row.set_homogeneous(true);
        row.append(&tile("Open work", "at the end of each day", &open.area));
        row.append(&tile(
            "When the work happens",
            "visits by weekday and hour",
            &punch.area,
        ));
        page.append(&row);

        let projects = vbox(4);
        let cycle = Canvas::new(0, ui::scaled(230.0), Vec::new(), |f, d: &Vec<Bucket>| {
            charts::cycle(f, d)
        });
        let row = hbox(12);
        row.set_homogeneous(true);
        row.append(&tile(
            "Projects",
            "finished per day over two weeks",
            &projects,
        ));
        row.append(&tile(
            "How long a task lives",
            "from added to closed, six weeks",
            &cycle.area,
        ));
        page.append(&row);

        root.append(&ui::scrolled_wide(&page));
        let view = PulseView {
            root,
            stats,
            flow,
            open,
            punch,
            cycle,
            ring,
            ring_tile,
            ring_legend,
            projects,
            sparks: RefCell::new(vec![]),
        };
        view.apply_scale();
        view
    }

    pub fn apply_scale(&self) {
        self.flow.area.set_content_height(ui::scaled(280.0));
        self.open.area.set_content_height(ui::scaled(240.0));
        self.punch.area.set_content_height(ui::scaled(240.0));
        self.cycle.area.set_content_height(ui::scaled(230.0));
        self.ring.area.set_content_height(ui::scaled(195.0));
        self.ring_tile.set_size_request(ui::scaled(320.0), -1);
        for s in &self.stats {
            s.spark.area.set_content_height(ui::scaled(36.0));
        }
    }

    pub fn set(&self, s: &Snapshot) {
        let pal = theme::current();
        let p = &s.pulse;
        let last = |n: usize, f: &dyn Fn(&DayStat) -> u32| -> Vec<f32> {
            p.days
                .iter()
                .skip(p.days.len().saturating_sub(n))
                .map(|d| f(d) as f32)
                .collect()
        };
        let [today, week, visits, open] = &self.stats;
        today.value.set_label(&p.lanes.done.to_string());
        today.aside.set_label(&match p.lanes.dropped {
            0 => "14 days".to_string(),
            n => format!("{n} dropped"),
        });
        today.spark.set((last(14, &|d| d.done), pal.ok));
        week.value.set_label(&p.done_week.to_string());
        let dropped_week = p.dropped_week.total();
        week.aside.set_label(&if dropped_week > 0 {
            format!("{dropped_week} dropped · {} added", p.added_week)
        } else {
            format!("{} added", p.added_week)
        });
        week.spark.set((last(28, &|d| d.done), pal.ok));
        visits.value.set_label(&p.visits_week.to_string());
        visits
            .aside
            .set_label(&format!("{:.0}% name a commit", p.commit_share * 100.0));
        visits.spark.set((last(28, &|d| d.visits), pal.teal));
        open.value.set_label(&p.lanes.open().to_string());
        open.aside.set_label(&format!("{} need you", p.lanes.yours));
        open.spark
            .set((last(42, &|d| d.open_yours + d.open_agents), pal.warn));

        self.flow.set(p.days.clone());
        self.open.set(p.days.clone());
        self.punch.set(p.punch.clone());
        self.cycle.set(p.cycle.clone());

        // Closed against added this week: are we gaining on the list? A
        // drop shrinks the list as a finish does, but it is not work done,
        // so the ring shows it apart.
        let mut parts: Vec<(String, u32, Rgba)> =
            vec![("finished".into(), p.done_week, pal.outcome(Outcome::Done))];
        for o in [
            Outcome::Wont,
            Outcome::Invalid,
            Outcome::Duplicate,
            Outcome::Dropped,
        ] {
            let n = p.dropped_week.get(o);
            if n > 0 {
                parts.push((
                    format!("{} {}", o.glyph(), o.name().to_lowercase()),
                    n,
                    pal.outcome(o),
                ));
            }
        }
        parts.push(("added".into(), p.added_week, pal.warn));
        let net = (p.done_week + dropped_week) as i64 - p.added_week as i64;
        self.ring.set(Ring {
            parts: parts.iter().map(|(_, v, c)| (*v as f64, *c)).collect(),
            big: format!("{}{}", if net > 0 { "+" } else { "" }, net),
            small: if net >= 0 {
                "ahead of what came in".into()
            } else {
                "behind what came in".into()
            },
        });
        ui::clear(&self.ring_legend);
        for (name, v, color) in &parts {
            let line = hbox(8);
            line.append(&ui::markup(
                &format!(
                    "<span foreground=\"{}\">●</span> {}",
                    color.hex(),
                    ui::esc(name)
                ),
                &[],
            ));
            line.append(&ui::spring());
            line.append(&label(&v.to_string(), &["num", "bright"]));
            self.ring_legend.append(&line);
        }
        // How the decisions of the six weeks landed.
        let ruled = p.decisions_done + p.decisions_dropped.total();
        if ruled > 0 {
            let line = hbox(8);
            line.add_css_class("decisions-line");
            let mut text = format!("Decisions: {} built", p.decisions_done);
            if p.decisions_dropped.wont > 0 {
                text.push_str(&format!(", {} left as is", p.decisions_dropped.wont));
            }
            let moot = ruled - p.decisions_done - p.decisions_dropped.wont;
            if moot > 0 {
                text.push_str(&format!(", {moot} moot"));
            }
            let l = ui::wrapped(&text, &["dim", "small"], 2);
            l.set_tooltip_text(Some(
                "Six weeks of closed decisions: settled and then built, ruled to leave things as they are (won't do), or made moot",
            ));
            line.append(&l);
            self.ring_legend.append(&line);
        }

        ui::clear(&self.projects);
        let mut sparks = Vec::new();
        let most = p
            .projects
            .iter()
            .map(|x| x.done_week)
            .max()
            .unwrap_or(0)
            .max(1) as f64;
        for project in p.projects.iter().take(9) {
            let color = pal.project(&project.name);
            let line = hbox(8);
            line.add_css_class("project-row");
            let name = ui::project(&project.name);
            name.set_size_request(ui::scaled(118.0), -1);
            line.append(&name);
            let spark = Canvas::new(
                ui::scaled(68.0),
                ui::scaled(22.0),
                (project.spark.iter().map(|v| *v as f32).collect(), color),
                |f, d: &(Vec<f32>, Rgba)| charts::spark(f, &d.0, d.1),
            );
            spark.area.set_valign(gtk::Align::Center);
            line.append(&spark.area);
            let bar = Canvas::new(
                0,
                ui::scaled(8.0),
                vec![
                    (project.done_week as f64, color),
                    (most - project.done_week as f64, pal.fg.with_alpha(0.0)),
                ],
                |f, parts: &Vec<(f64, Rgba)>| charts::split(f, parts),
            );
            bar.area.set_valign(gtk::Align::Center);
            line.append(&bar.area);
            let done = label(
                &format!("{} this week", project.done_week),
                &["num", "small"],
            );
            done.set_size_request(ui::scaled(88.0), -1);
            done.set_xalign(1.0);
            line.append(&done);
            let mut open = format!("{} open", project.open);
            if project.yours > 0 {
                open.push_str(&format!(", {} yours", project.yours));
            }
            // How much of what closed here was dropped: a high share says
            // the project files work it does not mean to do.
            let closed = project.done_span + project.dropped_span;
            let rate = if closed > 0 {
                (project.dropped_span as f64 / closed as f64 * 100.0).round() as u32
            } else {
                0
            };
            let drop_rate = label(
                &if project.dropped_span > 0 {
                    format!("{rate}% dropped")
                } else {
                    String::new()
                },
                &["num", "small", if rate >= 25 { "caution" } else { "dim" }],
            );
            drop_rate.set_size_request(ui::scaled(76.0), -1);
            drop_rate.set_xalign(1.0);
            drop_rate.set_tooltip_text(Some(&format!(
                "{} finished and {} dropped over six weeks",
                project.done_span, project.dropped_span
            )));
            line.append(&drop_rate);
            let open = label(&open, &["num", "small", "dim"]);
            open.set_size_request(ui::scaled(102.0), -1);
            open.set_xalign(1.0);
            line.append(&open);
            self.projects.append(&line);
            sparks.push(spark);
        }
        *self.sparks.borrow_mut() = sparks;
    }

    pub fn play(&self) {
        for s in &self.stats {
            s.spark.play();
        }
        self.flow.play();
        self.open.play();
        self.punch.play();
        self.cycle.play();
        self.ring.play();
        for s in self.sparks.borrow().iter() {
            s.play();
        }
    }
}
