//! Everything drawn rather than laid out: the charts, the rail lines and the
//! small marks on cards. Each one is a `Canvas`: a drawing area with its
//! data, a grow-in animation and the pointer's position.

use crate::theme::{self, Palette, Rgba};
use crate::ui::wrap;
use gtk::cairo;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use waybill_core::lines::{Line, StopState};
use waybill_core::model::Outcome;
use waybill_core::pulse::{Bucket, DayStat};

/// Set for screenshots: every chart draws fully grown and nothing pulses.
pub static STILL: AtomicBool = AtomicBool::new(false);

pub fn animated() -> bool {
    !STILL.load(Ordering::Relaxed)
        && gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// What a draw function gets: the context, the size, and where things stand.
pub struct Frame<'a> {
    pub cr: &'a cairo::Context,
    pub w: f64,
    pub h: f64,
    /// 0 to 1 while the chart grows in.
    pub grow: f64,
    pub hover: Option<(f64, f64)>,
    pub pal: Palette,
    /// Seconds since the canvas was made, for things that pulse.
    pub beat: f64,
    /// Active bar-anchor scale factor (1.0 default, 1.15 comfort, 1.25 large).
    pub scale: f64,
}

impl Frame<'_> {
    pub fn ink(&self, c: Rgba, alpha: f64) {
        self.cr.set_source_rgba(c.0, c.1, c.2, c.3 * alpha);
    }

    pub fn font(&self, size: f64, bold: bool) {
        self.cr.select_font_face(
            &self.pal.font,
            cairo::FontSlant::Normal,
            if bold {
                cairo::FontWeight::Bold
            } else {
                cairo::FontWeight::Normal
            },
        );
        self.cr.set_font_size(size);
    }

    pub fn width(&self, s: &str) -> f64 {
        self.cr
            .text_extents(s)
            .map(|e| e.x_advance())
            .unwrap_or(0.0)
    }

    /// Draws `s` with its baseline at `y`; returns its width.
    pub fn text(&self, s: &str, x: f64, y: f64, align: Align) -> f64 {
        let w = self.width(s);
        let x = match align {
            Align::Left => x,
            Align::Center => x - w / 2.0,
            Align::Right => x - w,
        };
        self.cr.move_to(x.round(), y.round());
        let _ = self.cr.show_text(s);
        w
    }

    pub fn round_rect(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let cr = self.cr;
        cr.new_sub_path();
        cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
        cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
        cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
        cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
        cr.close_path();
    }

    fn fill(&self) {
        let _ = self.cr.fill();
    }

    fn stroke(&self) {
        let _ = self.cr.stroke();
    }

    /// A small box of lines next to the pointer, kept inside the canvas.
    fn tooltip(&self, x: f64, y: f64, lines: &[(String, Rgba)]) {
        let s = self.scale;
        let lh = 17.0 * s;
        self.font(11.5 * s, false);
        let w = lines.iter().map(|(l, _)| self.width(l)).fold(0.0, f64::max) + 20.0 * s;
        let h = lines.len() as f64 * lh + 12.0 * s;
        let x = if x + 14.0 + w > self.w {
            x - 14.0 - w
        } else {
            x + 14.0
        };
        let y = (y - h / 2.0).clamp(2.0, (self.h - h - 2.0).max(2.0));
        self.round_rect(x, y, w, h, 7.0);
        self.ink(self.pal.well, 0.97);
        let _ = self.cr.fill_preserve();
        self.ink(self.pal.border, 1.0);
        self.cr.set_line_width(1.0);
        self.stroke();
        for (i, (line, color)) in lines.iter().enumerate() {
            self.ink(*color, 1.0);
            self.text(
                line,
                x + 10.0 * s,
                y + 16.5 * s + i as f64 * lh,
                Align::Left,
            );
        }
    }
}

/// A drawing area that owns its data.
pub struct Canvas<T: 'static> {
    pub area: gtk::DrawingArea,
    data: Rc<RefCell<T>>,
    grow: Rc<Cell<f64>>,
}

impl<T: 'static> Clone for Canvas<T> {
    fn clone(&self) -> Self {
        Canvas {
            area: self.area.clone(),
            data: self.data.clone(),
            grow: self.grow.clone(),
        }
    }
}

impl<T: 'static> Canvas<T> {
    /// `width` 0 means "as wide as there is room".
    pub fn new(width: i32, height: i32, data: T, draw: impl Fn(&Frame, &T) + 'static) -> Canvas<T> {
        let area = gtk::DrawingArea::new();
        area.set_content_height(height);
        if width > 0 {
            area.set_content_width(width);
        } else {
            area.set_hexpand(true);
        }
        let data = Rc::new(RefCell::new(data));
        let grow = Rc::new(Cell::new(1.0));
        let hover: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
        let motion = gtk::EventControllerMotion::new();
        // Weak: the area owns this controller, and a chart is built anew on
        // every redraw.
        let (h, a) = (hover.clone(), area.downgrade());
        motion.connect_motion(move |_, x, y| {
            h.set(Some((x, y)));
            if let Some(a) = a.upgrade() {
                a.queue_draw();
            }
        });
        let (h, a) = (hover.clone(), area.downgrade());
        motion.connect_leave(move |_| {
            h.set(None);
            if let Some(a) = a.upgrade() {
                a.queue_draw();
            }
        });
        area.add_controller(motion);
        let born = std::time::Instant::now();
        let (d, g) = (data.clone(), grow.clone());
        area.set_draw_func(move |_, cr, w, h| {
            let frame = Frame {
                cr,
                w: w as f64,
                h: h as f64,
                grow: g.get(),
                hover: hover.get(),
                pal: theme::current(),
                beat: if animated() {
                    born.elapsed().as_secs_f64()
                } else {
                    0.0
                },
                scale: theme::scale(),
            };
            draw(&frame, &d.borrow());
        });
        Canvas { area, data, grow }
    }

    pub fn set(&self, data: T) {
        *self.data.borrow_mut() = data;
        self.area.queue_draw();
    }

    /// The chart's data, for a handler on its own area to read: holding
    /// the canvas there would keep both alive forever.
    pub fn data(&self) -> Rc<RefCell<T>> {
        self.data.clone()
    }

    /// Grows the chart in from nothing.
    pub fn play(&self) {
        if !animated() {
            self.grow.set(1.0);
            self.area.queue_draw();
            return;
        }
        self.grow.set(0.0);
        let grow = self.grow.clone();
        let start: Cell<Option<i64>> = Cell::new(None);
        self.area.add_tick_callback(move |a, clock| {
            let now = clock.frame_time();
            let t0 = start.get().unwrap_or(now);
            start.set(Some(t0));
            let t = ((now - t0) as f64 / 700_000.0).min(1.0);
            grow.set(1.0 - (1.0 - t).powi(3));
            a.queue_draw();
            if t >= 1.0 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// Keeps redrawing while on screen, for charts with something that
    /// pulses.
    pub fn keep_beating(&self) {
        if !animated() {
            return;
        }
        // Off screen the callback is taken away: it would keep the frame
        // clock running behind whatever is shown instead.
        let tick: Rc<RefCell<Option<gtk::TickCallbackId>>> = Rc::new(RefCell::new(None));
        let t = tick.clone();
        self.area.connect_map(move |a| {
            let last: Cell<Option<i64>> = Cell::new(None);
            let id = a.add_tick_callback(move |a, clock| {
                let now = clock.frame_time();
                if last
                    .get()
                    .is_none_or(|prev| now.saturating_sub(prev) >= 120_000)
                {
                    last.set(Some(now));
                    a.queue_draw();
                }
                glib::ControlFlow::Continue
            });
            if let Some(old) = t.replace(Some(id)) {
                old.remove();
            }
        });
        self.area.connect_unmap(move |_| {
            if let Some(id) = tick.take() {
                id.remove();
            }
        });
    }
}

/// A sparkline: its values and its color.
pub type Spark = Canvas<(Vec<f32>, Rgba)>;

/// A round number at or above `v` for the top of an axis, chosen so the
/// four grid lines under it are whole numbers too.
fn nice(v: f64) -> f64 {
    if v <= 8.0 {
        return if v <= 4.0 { 4.0 } else { 8.0 };
    }
    let mag = 10f64.powf((v / 1.2).log10().floor()).max(10.0);
    for step in [1.2, 1.6, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0] {
        if v <= step * mag {
            return step * mag;
        }
    }
    12.0 * mag
}

/// A line through `pts` that eases between them without overshooting.
fn smooth(cr: &cairo::Context, pts: &[(f64, f64)]) {
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            cr.line_to(x, y);
        } else {
            let (px, py) = pts[i - 1];
            let mx = (px + x) / 2.0;
            cr.curve_to(mx, py, mx, y, x, y);
        }
    }
}

struct Plot {
    x0: f64,
    y0: f64,
    w: f64,
    h: f64,
    top: f64,
}

impl Plot {
    fn x(&self, i: usize, n: usize) -> f64 {
        self.x0 + self.w * i as f64 / (n.max(2) - 1) as f64
    }

    fn y(&self, v: f64, grow: f64) -> f64 {
        self.y0 + self.h - (v / self.top).clamp(0.0, 1.0) * self.h * grow
    }
}

/// Grid lines, their values, weekend bands and a date under every Monday.
/// `below` is room under the base line (the flow chart hangs its drops
/// there); the dates go under it.
fn axes(f: &Frame, p: &Plot, days: &[DayStat], below: f64) {
    let n = days.len();
    let step = p.w / (n.max(2) - 1) as f64;
    for (i, d) in days.iter().enumerate() {
        if d.weekday >= 5 {
            f.ink(f.pal.fg, 0.035);
            f.cr.rectangle(p.x(i, n) - step / 2.0, p.y0, step, p.h + below);
            f.fill();
        }
    }
    let s = f.scale;
    f.font(10.5 * s, false);
    f.cr.set_line_width(1.0);
    for k in 0..=4 {
        let v = p.top * k as f64 / 4.0;
        let y = (p.y0 + p.h - p.h * k as f64 / 4.0).round() + 0.5;
        f.ink(f.pal.fg, if k == 0 { 0.22 } else { 0.07 });
        f.cr.move_to(p.x0, y);
        f.cr.line_to(p.x0 + p.w, y);
        f.stroke();
        f.ink(f.pal.dim, 1.0);
        f.text(
            &format!("{}", v.round()),
            p.x0 - 9.0 * s,
            y + 3.5 * s,
            Align::Right,
        );
    }
    for (i, d) in days.iter().enumerate() {
        if d.weekday == 0 {
            f.ink(f.pal.dim, 1.0);
            f.text(
                &d.label,
                p.x(i, n),
                p.y0 + p.h + below + 18.0 * s,
                Align::Center,
            );
        }
    }
}

fn area(f: &Frame, p: &Plot, pts: &[(f64, f64)], color: Rgba, strength: f64) {
    let (Some(first), Some(last)) = (pts.first(), pts.last()) else {
        return;
    };
    let base = p.y0 + p.h;
    f.cr.move_to(first.0, base);
    smooth(f.cr, pts);
    f.cr.line_to(last.0, base);
    f.cr.close_path();
    let g = cairo::LinearGradient::new(0.0, p.y0, 0.0, base);
    g.add_color_stop_rgba(0.0, color.0, color.1, color.2, 0.46 * strength);
    g.add_color_stop_rgba(1.0, color.0, color.1, color.2, 0.02);
    let _ = f.cr.set_source(&g);
    f.fill();
}

fn line(f: &Frame, pts: &[(f64, f64)], color: Rgba, width: f64) {
    f.cr.new_path();
    smooth(f.cr, pts);
    f.ink(color, 1.0);
    f.cr.set_line_width(width);
    f.cr.set_line_join(cairo::LineJoin::Round);
    f.stroke();
}

/// A dot with a soft ring around it: the end of a line, or a hovered point.
fn bead(f: &Frame, x: f64, y: f64, color: Rgba) {
    let k = f.scale.sqrt();
    f.ink(color, 0.22);
    f.cr.arc(x, y, 7.5 * k, 0.0, TAU);
    f.fill();
    f.ink(f.pal.panel, 1.0);
    f.cr.arc(x, y, 4.2 * k, 0.0, TAU);
    f.fill();
    f.ink(color, 1.0);
    f.cr.arc(x, y, 3.0 * k, 0.0, TAU);
    f.fill();
}

fn nearest(f: &Frame, p: &Plot, n: usize) -> Option<usize> {
    let (x, _) = f.hover?;
    if n == 0 || x < p.x0 - 6.0 || x > p.x0 + p.w + 6.0 {
        return None;
    }
    let i = ((x - p.x0) / p.w * (n.max(2) - 1) as f64).round();
    Some((i.max(0.0) as usize).min(n - 1))
}

fn legend(f: &Frame, x: f64, y: f64, items: &[(&str, Rgba)]) {
    let s = f.scale;
    f.font(11.0 * s, false);
    let sw = 10.0 * s;
    let mut x = x;
    for (name, color) in items {
        f.ink(*color, 1.0);
        f.round_rect(x, y - sw * 0.85, sw, sw, 3.0);
        f.fill();
        f.ink(f.pal.fg, 1.0);
        x += sw + 6.0 * s + f.text(name, x + sw + 5.0 * s, y + s, Align::Left) + 16.0 * s;
    }
}

/// Finished and added per day: the main chart. Drops hang below the base
/// line, stacked by reason, so a day of tidying reads as tidying and not
/// as a day of shipping.
pub fn flow(f: &Frame, days: &[DayStat]) {
    let s = f.scale;
    let most_dropped = days.iter().map(|d| d.drops.total()).max().unwrap_or(0);
    let x0 = (42.0 * s).round();
    let y0 = (32.0 * s).round();
    let room = f.h - (60.0 * s).round();
    let band = if most_dropped > 0 {
        (room * 0.26).round()
    } else {
        0.0
    };
    let p = Plot {
        x0,
        y0,
        w: f.w - x0 - 16.0,
        h: room - band,
        top: nice(days.iter().map(|d| d.done.max(d.added)).max().unwrap_or(0) as f64),
    };
    if p.w < 40.0 || days.is_empty() {
        return;
    }
    let n = days.len();
    axes(f, &p, days, band);
    let done: Vec<(f64, f64)> = (0..n)
        .map(|i| (p.x(i, n), p.y(days[i].done as f64, f.grow)))
        .collect();
    let added: Vec<(f64, f64)> = (0..n)
        .map(|i| (p.x(i, n), p.y(days[i].added as f64, f.grow)))
        .collect();
    let finished = f.pal.outcome(Outcome::Done);
    area(f, &p, &done, finished, 1.0);
    f.cr.set_dash(&[2.5, 4.5], 0.0);
    f.cr.set_line_cap(cairo::LineCap::Round);
    line(f, &added, f.pal.warn, 1.8);
    f.cr.set_dash(&[], 0.0);
    line(f, &done, finished, 2.4);

    // The drops, under the line.
    let base = p.y0 + p.h;
    let reasons = [
        Outcome::Wont,
        Outcome::Invalid,
        Outcome::Duplicate,
        Outcome::Dropped,
    ];
    if band > 0.0 {
        let top = nice(most_dropped as f64);
        let unit = (band - 6.0) / top * f.grow;
        let bar = (p.w / n as f64 * 0.56).clamp(2.0, 12.0);
        for (i, d) in days.iter().enumerate() {
            let mut y = base + 2.0;
            for o in reasons {
                let h = d.drops.get(o) as f64 * unit;
                if h > 0.0 {
                    f.ink(f.pal.outcome(o), 0.9);
                    f.cr.rectangle(p.x(i, n) - bar / 2.0, y, bar, h);
                    f.fill();
                    y += h;
                }
            }
        }
        f.font(10.5 * s, false);
        f.ink(f.pal.dim, 1.0);
        f.text(
            &format!("{}", top.round()),
            p.x0 - 9.0 * s,
            base + band - 2.0,
            Align::Right,
        );
    }

    let mut keys: Vec<(&str, Rgba)> = vec![("finished", finished), ("added", f.pal.warn)];
    for o in reasons {
        if days.iter().any(|d| d.drops.get(o) > 0) {
            keys.push((o.name(), f.pal.outcome(o)));
        }
    }
    legend(f, p.x0, 15.0 * s, &keys);
    match nearest(f, &p, n) {
        Some(i) => {
            let x = done[i].0;
            f.ink(f.pal.fg, 0.25);
            f.cr.set_line_width(1.0);
            f.cr.move_to(x.round() + 0.5, p.y0);
            f.cr.line_to(x.round() + 0.5, base + band);
            f.stroke();
            bead(f, x, added[i].1, f.pal.warn);
            bead(f, x, done[i].1, finished);
            let d = &days[i];
            let mut lines = vec![
                (d.label.clone(), f.pal.bright),
                (format!("{} finished", d.done), finished),
            ];
            for o in reasons {
                let k = d.drops.get(o);
                if k > 0 {
                    lines.push((format!("{k} {}", o.name().to_lowercase()), f.pal.outcome(o)));
                }
            }
            lines.push((format!("{} added", d.added), f.pal.warn));
            lines.push((format!("{} visits", d.visits), f.pal.dim));
            f.tooltip(x, done[i].1.min(added[i].1), &lines);
        }
        None => {
            if let Some(&(x, y)) = done.last() {
                bead(f, x, y, finished);
            }
        }
    }
}

/// Open work at the end of each day, the user's stacked on the agents'.
pub fn open_work(f: &Frame, days: &[DayStat]) {
    let s = f.scale;
    let x0 = (42.0 * s).round();
    let y0 = (32.0 * s).round();
    let p = Plot {
        x0,
        y0,
        w: f.w - x0 - 16.0,
        h: f.h - (60.0 * s).round(),
        top: nice(
            days.iter()
                .map(|d| d.open_yours + d.open_agents)
                .max()
                .unwrap_or(0) as f64,
        ),
    };
    if p.w < 40.0 || days.is_empty() {
        return;
    }
    let n = days.len();
    axes(f, &p, days, 0.0);
    let agents: Vec<(f64, f64)> = (0..n)
        .map(|i| (p.x(i, n), p.y(days[i].open_agents as f64, f.grow)))
        .collect();
    let both: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            (
                p.x(i, n),
                p.y((days[i].open_agents + days[i].open_yours) as f64, f.grow),
            )
        })
        .collect();
    // The top band is the user's: fill between the two lines.
    f.cr.new_path();
    smooth(f.cr, &both);
    let back: Vec<(f64, f64)> = agents.iter().rev().copied().collect();
    smooth(f.cr, &back);
    f.cr.close_path();
    f.ink(f.pal.warn, 0.30);
    f.fill();
    area(f, &p, &agents, f.pal.accent, 0.8);
    line(f, &agents, f.pal.accent, 2.0);
    line(f, &both, f.pal.warn, 2.0);
    legend(
        f,
        p.x0,
        15.0 * s,
        &[
            ("waiting on you", f.pal.warn),
            ("waiting on agents", f.pal.accent),
        ],
    );
    if let Some(i) = nearest(f, &p, n) {
        let x = both[i].0;
        f.ink(f.pal.fg, 0.25);
        f.cr.set_line_width(1.0);
        f.cr.move_to(x.round() + 0.5, p.y0);
        f.cr.line_to(x.round() + 0.5, p.y0 + p.h);
        f.stroke();
        bead(f, x, agents[i].1, f.pal.accent);
        bead(f, x, both[i].1, f.pal.warn);
        let d = &days[i];
        f.tooltip(
            x,
            both[i].1,
            &[
                (d.label.clone(), f.pal.bright),
                (format!("{} waiting on you", d.open_yours), f.pal.warn),
                (format!("{} waiting on agents", d.open_agents), f.pal.accent),
            ],
        );
    } else if let (Some(&(x, y)), Some(&(_, ya))) = (both.last(), agents.last()) {
        bead(f, x, ya, f.pal.accent);
        bead(f, x, y, f.pal.warn);
    }
}

/// Visits by weekday and hour.
pub fn punch(f: &Frame, grid: &[Vec<u32>]) {
    let s = f.scale;
    let (x0, y0) = ((42.0 * s).round(), 8.0);
    let cell = ((f.w - x0 - 8.0) / 24.0)
        .min((f.h - y0 - (24.0 * s).round()) / 7.0)
        .max(4.0);
    let gap = (cell * 0.14).max(1.5);
    let max = grid.iter().flatten().copied().max().unwrap_or(0).max(1) as f64;
    let width = cell * 24.0;
    let x0 = x0 + ((f.w - x0 - 8.0 - width) / 2.0).max(0.0);
    f.font(10.5 * s, false);
    let mut tip = None;
    for (row, hours) in grid.iter().enumerate().take(7) {
        let y = y0 + row as f64 * cell;
        f.ink(f.pal.dim, 1.0);
        f.text(
            waybill_core::clock::WEEKDAYS[row],
            x0 - 9.0 * s,
            y + cell / 2.0 + 3.5 * s,
            Align::Right,
        );
        for (hour, &v) in hours.iter().enumerate().take(24) {
            let x = x0 + hour as f64 * cell;
            // The square root keeps a quiet hour visible next to a loud one.
            let heat = (v as f64 / max).sqrt() * f.grow;
            f.round_rect(
                x + gap / 2.0,
                y + gap / 2.0,
                cell - gap,
                cell - gap,
                cell * 0.22,
            );
            if v == 0 {
                f.ink(f.pal.fg, 0.045);
            } else {
                let c = f.pal.accent.mix(f.pal.bright, (heat - 0.75).max(0.0));
                f.ink(c, 0.14 + 0.86 * heat);
            }
            f.fill();
            if let Some((hx, hy)) = f.hover
                && hx >= x
                && hx < x + cell
                && hy >= y
                && hy < y + cell
            {
                f.round_rect(x + 0.5, y + 0.5, cell - 1.0, cell - 1.0, cell * 0.24);
                f.ink(f.pal.bright, 0.9);
                f.cr.set_line_width(1.2);
                f.stroke();
                tip = Some((x + cell, y + cell / 2.0, row, hour, v));
            }
        }
    }
    f.ink(f.pal.dim, 1.0);
    for hour in [0, 6, 12, 18, 23] {
        f.text(
            &format!("{hour:02}"),
            x0 + (hour as f64 + 0.5) * cell,
            y0 + 7.0 * cell + 17.0 * s,
            Align::Center,
        );
    }
    if let Some((x, y, row, hour, v)) = tip {
        f.tooltip(
            x,
            y,
            &[
                (
                    format!("{} {hour:02}:00", waybill_core::clock::WEEKDAYS[row]),
                    f.pal.bright,
                ),
                (format!("{v} visits in 4 weeks"), f.pal.accent),
            ],
        );
    }
}

/// A ring cut into shares, with a number in the middle.
pub struct Ring {
    pub parts: Vec<(f64, Rgba)>,
    pub big: String,
    pub small: String,
}

pub fn ring(f: &Frame, r: &Ring) {
    let (cx, cy) = (f.w / 2.0, f.h / 2.0);
    let radius = (f.w.min(f.h) / 2.0 - 8.0).max(10.0);
    let thick = (radius * 0.26).max(8.0);
    let total: f64 = r.parts.iter().map(|p| p.0).sum();
    f.cr.set_line_width(thick);
    f.cr.set_line_cap(cairo::LineCap::Butt);
    f.ink(f.pal.fg, 0.06);
    f.cr.arc(cx, cy, radius - thick / 2.0, 0.0, TAU);
    f.stroke();
    if total > 0.0 {
        let gap = 0.035;
        let mut at = -FRAC_PI_2;
        for (v, color) in &r.parts {
            let sweep = v / total * TAU * f.grow;
            if sweep > gap {
                f.ink(*color, 1.0);
                f.cr.arc(
                    cx,
                    cy,
                    radius - thick / 2.0,
                    at + gap / 2.0,
                    at + sweep - gap / 2.0,
                );
                f.stroke();
            }
            at += sweep;
        }
    }
    let s = f.scale;
    f.font(radius * 0.44, true);
    f.ink(f.pal.bright, 1.0);
    f.text(&r.big, cx, cy + radius * 0.10, Align::Center);
    let mut sub_fs = 11.0 * s;
    f.font(sub_fs, false);
    let inner = (radius - thick) * 1.58;
    let w = f.width(&r.small);
    if w > inner && w > 0.0 {
        sub_fs *= inner / w;
        f.font(sub_fs, false);
    }
    f.ink(f.pal.dim, 1.0);
    f.text(
        &r.small,
        cx,
        cy + radius * 0.10 + (18.0 * s).min(radius * 0.34),
        Align::Center,
    );
}

/// How long tasks lived: one bar per bucket, and beside it an outline for
/// the drops that lived that long.
pub fn cycle(f: &Frame, buckets: &[Bucket]) {
    let s = f.scale;
    let n = buckets.len().max(1) as f64;
    let any_drops = buckets.iter().any(|b| b.drops > 0);
    let (x0, y0, h) = (
        8.0,
        (if any_drops { 36.0 } else { 24.0 }) * s,
        f.h - (if any_drops { 62.0 } else { 50.0 }) * s,
    );
    let slot = (f.w - 16.0) / n;
    let bar = (slot * if any_drops { 0.36 } else { 0.62 }).min(64.0);
    let gap = if any_drops { 4.0 } else { 0.0 };
    let pair = if any_drops { bar * 2.0 + gap } else { bar };
    let max = buckets
        .iter()
        .map(|b| b.count.max(b.drops))
        .max()
        .unwrap_or(0)
        .max(1) as f64;
    let total: u32 = buckets.iter().map(|b| b.count).sum();
    let finished = f.pal.outcome(Outcome::Done);
    let gone = f.pal.fg.with_alpha(0.55);
    if any_drops {
        legend(
            f,
            x0,
            15.0 * s,
            &[("finished", finished), ("dropped", gone)],
        );
    }
    for (i, b) in buckets.iter().enumerate() {
        let x = x0 + slot * i as f64 + (slot - pair) / 2.0;
        let bh = (b.count as f64 / max * h * f.grow).max(2.0);
        let y = y0 + h - bh;
        let hot = f
            .hover
            .is_some_and(|(hx, _)| hx >= x0 + slot * i as f64 && hx < x0 + slot * (i + 1) as f64);
        let g = cairo::LinearGradient::new(0.0, y, 0.0, y0 + h);
        let c = finished;
        g.add_color_stop_rgba(0.0, c.0, c.1, c.2, if hot { 1.0 } else { 0.9 });
        g.add_color_stop_rgba(1.0, c.0, c.1, c.2, if hot { 0.5 } else { 0.25 });
        f.round_rect(x, y, bar, bh, 5.0);
        let _ = f.cr.set_source(&g);
        f.fill();
        f.font(11.5 * s, true);
        f.ink(f.pal.bright, 1.0);
        let shown = if hot && total > 0 {
            format!("{}%", (b.count as f64 / total as f64 * 100.0).round())
        } else {
            b.count.to_string()
        };
        f.text(&shown, x + bar / 2.0, y - 6.0 * s, Align::Center);
        // A drop is an outline beside it: it lived, but nothing shipped.
        if b.drops > 0 {
            let dx = x + bar + gap;
            let dh = (b.drops as f64 / max * h * f.grow).max(2.0);
            let dy = y0 + h - dh;
            f.cr.set_dash(&[3.0, 2.0], 0.0);
            f.round_rect(dx + 0.5, dy + 0.5, bar - 1.0, dh - 1.0, 5.0);
            f.ink(gone, 1.0);
            f.cr.set_line_width(1.2);
            f.stroke();
            f.cr.set_dash(&[], 0.0);
            f.font(10.5 * s, false);
            f.ink(f.pal.dim, 1.0);
            f.text(
                &b.drops.to_string(),
                dx + bar / 2.0,
                dy - 6.0 * s,
                Align::Center,
            );
        }
        f.font(10.5 * s, false);
        f.ink(f.pal.dim, 1.0);
        f.text(&b.label, x + pair / 2.0, y0 + h + 18.0 * s, Align::Center);
    }
    f.ink(f.pal.fg, 0.22);
    f.cr.set_line_width(1.0);
    f.cr.move_to(x0, (y0 + h).round() + 0.5);
    f.cr.line_to(f.w - 8.0, (y0 + h).round() + 0.5);
    f.stroke();
}

/// A small line with an area under it and a dot at its end, in `color`.
pub fn spark(f: &Frame, values: &[f32], color: Rgba) {
    if values.len() < 2 {
        return;
    }
    let max = values.iter().copied().fold(1.0f32, f32::max) as f64;
    let n = values.len();
    let h = f.h - 6.0;
    let pts: Vec<(f64, f64)> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = 3.0 + (f.w - 6.0) * i as f64 / (n - 1) as f64;
            (x, 3.0 + h - (*v as f64 / max) * h * f.grow)
        })
        .collect();
    f.cr.move_to(pts[0].0, f.h);
    smooth(f.cr, &pts);
    f.cr.line_to(pts[n - 1].0, f.h);
    f.cr.close_path();
    let g = cairo::LinearGradient::new(0.0, 0.0, 0.0, f.h);
    g.add_color_stop_rgba(0.0, color.0, color.1, color.2, 0.34);
    g.add_color_stop_rgba(1.0, color.0, color.1, color.2, 0.0);
    let _ = f.cr.set_source(&g);
    f.fill();
    line(f, &pts, color, 1.6);
    let (x, y) = pts[n - 1];
    f.ink(color, 1.0);
    f.cr.arc(x, y, 2.4, 0.0, TAU);
    f.fill();
}

/// Fourteen tiny bars: a card's visits per day.
pub fn activity(f: &Frame, days: &[u16]) {
    let n = days.len().max(1) as f64;
    let slot = f.w / n;
    let max = days.iter().copied().max().unwrap_or(0).max(1) as f64;
    for (i, &v) in days.iter().enumerate() {
        let h = if v == 0 {
            1.5
        } else {
            (v as f64 / max * f.h).max(3.0)
        };
        f.round_rect(
            i as f64 * slot + 0.5,
            f.h - h,
            (slot - 1.5).max(1.0),
            h,
            1.0,
        );
        f.ink(
            if v == 0 { f.pal.dim } else { f.pal.accent },
            if v == 0 { 0.35 } else { 0.9 },
        );
        f.fill();
    }
}

/// One thin bar split by share.
pub fn split(f: &Frame, parts: &[(f64, Rgba)]) {
    let total: f64 = parts.iter().map(|p| p.0).sum();
    f.round_rect(0.0, 0.0, f.w, f.h, f.h / 2.0);
    f.cr.clip();
    f.ink(f.pal.fg, 0.08);
    f.cr.rectangle(0.0, 0.0, f.w, f.h);
    f.fill();
    if total <= 0.0 {
        return;
    }
    let mut x = 0.0;
    for (v, color) in parts {
        let w = v / total * f.w * f.grow;
        f.ink(*color, 1.0);
        f.cr.rectangle(x, 0.0, (w - 1.5).max(0.0), f.h);
        f.fill();
        x += w;
    }
}

/// A week of visits by the hour, with a mark for each finished task.
pub struct Ribbon {
    /// One entry per hour, oldest first, ending with the current hour.
    pub visits: Vec<u32>,
    pub done: Vec<u32>,
    /// (hour index, label) where a day starts.
    pub days: Vec<(usize, String)>,
}

pub fn ribbon(f: &Frame, r: &Ribbon) {
    let n = r.visits.len();
    if n == 0 {
        return;
    }
    let s = f.scale;
    let (x0, y0, h) = (4.0, (18.0 * s).round(), f.h - (44.0 * s).round());
    let slot = (f.w - 8.0) / n as f64;
    let max = r.visits.iter().copied().max().unwrap_or(0).max(1) as f64;
    f.font(10.5 * s, false);
    for (at, label) in &r.days {
        let x = (x0 + *at as f64 * slot).round() + 0.5;
        f.ink(f.pal.fg, 0.12);
        f.cr.set_line_width(1.0);
        f.cr.move_to(x, 4.0);
        f.cr.line_to(x, y0 + h + 4.0);
        f.stroke();
        f.ink(f.pal.dim, 1.0);
        f.text(label, x + 5.0, y0 + h + 19.0 * s, Align::Left);
    }
    let mut tip = None;
    for i in 0..n {
        let x = x0 + i as f64 * slot;
        let v = r.visits[i] as f64;
        let hot = f.hover.is_some_and(|(hx, _)| hx >= x && hx < x + slot);
        if v > 0.0 {
            let bh = (v / max * h * f.grow).max(2.0);
            f.round_rect(x + 0.5, y0 + h - bh, (slot - 1.0).max(1.0), bh, 1.5);
            f.ink(
                if hot { f.pal.bright } else { f.pal.accent },
                0.35 + 0.65 * (v / max),
            );
            f.fill();
        }
        if r.done.get(i).copied().unwrap_or(0) > 0 {
            let k = s.sqrt();
            f.ink(f.pal.ok, 1.0);
            f.cr.arc(
                x + slot / 2.0,
                9.0 * s,
                (slot / 2.5).clamp(1.8 * k, 3.4 * k),
                0.0,
                TAU,
            );
            f.fill();
        }
        if hot {
            tip = Some((x, i));
        }
    }
    f.ink(f.pal.fg, 0.22);
    f.cr.move_to(x0, (y0 + h).round() + 0.5);
    f.cr.line_to(f.w - 4.0, (y0 + h).round() + 0.5);
    f.stroke();
    if let Some((x, i)) = tip {
        let back = n - 1 - i;
        let ago = match back {
            0 => "this hour".to_string(),
            1..24 => format!("{back} h ago"),
            _ => format!("{} d {} h ago", back / 24, back % 24),
        };
        f.tooltip(
            x,
            f.h / 2.0,
            &[
                (ago, f.pal.bright),
                (format!("{} visits", r.visits[i]), f.pal.accent),
                (
                    format!("{} finished", r.done.get(i).copied().unwrap_or(0)),
                    f.pal.ok,
                ),
            ],
        );
    }
}

/// A rail line and the stops the pointer can reach, filled in as it draws.
pub struct Rail {
    pub line: Line,
    pub hits: RefCell<Vec<(f64, f64, String)>>,
}

pub const RAIL_DX: f64 = 176.0;
pub const RAIL_DY: f64 = 86.0;
const RAIL_X0: f64 = 96.0;
const RAIL_Y0: f64 = 30.0;

pub fn rail_size(line: &Line, scale: f64) -> (i32, i32) {
    let dx = RAIL_DX * scale;
    let dy = RAIL_DY * scale;
    let x0 = RAIL_X0 * scale;
    let y0 = RAIL_Y0 * scale;
    (
        (x0 * 2.0 + (line.cols.max(1) - 1) as f64 * dx).round() as i32,
        (y0 + 58.0 * scale + (line.tracks.max(1) - 1) as f64 * dy).round() as i32,
    )
}

/// The stop under the pointer, if any.
pub fn rail_hit(rail: &Rail, scale: f64, x: f64, y: f64) -> Option<String> {
    rail.hits
        .borrow()
        .iter()
        .find(|(sx, sy, _)| {
            (sx - x).abs() < 84.0 * scale && y > sy - 20.0 * scale && y < sy + 52.0 * scale
        })
        .map(|(_, _, uuid)| uuid.clone())
}

pub fn rail(f: &Frame, r: &Rail) {
    let line = &r.line;
    let scale = f.scale;
    let k = scale.sqrt();
    let dx = RAIL_DX * scale;
    let dy = RAIL_DY * scale;
    let x0 = RAIL_X0 * scale;
    let y0 = RAIL_Y0 * scale;
    let color = f.pal.project(&line.project);
    let at = |i: usize| {
        let s = &line.stops[i];
        (x0 + s.col as f64 * dx, y0 + s.track as f64 * dy)
    };
    let hot = f.hover.and_then(|(x, y)| rail_hit(r, scale, x, y));
    f.cr.set_line_cap(cairo::LineCap::Round);
    // Track first, travelled track over it.
    for pass in 0..2 {
        for &(a, b) in &line.links {
            let travelled = line.stops[a].state == StopState::Done;
            if (pass == 1) != travelled {
                continue;
            }
            let ((x1, y1), (x2, y2)) = (at(a), at(b));
            let reach = if travelled { f.grow } else { 1.0 };
            f.cr.move_to(x1, y1);
            if (y1 - y2).abs() < 0.5 {
                f.cr.line_to(x1 + (x2 - x1) * reach, y2);
            } else {
                // Leave along the track, swing over, arrive along the track.
                let bend = (x2 - x1).min(dx) * 0.5;
                f.cr.line_to(x2 - bend * 2.0 + bend * 0.4, y1);
                f.cr.curve_to(
                    x2 - bend * 0.7,
                    y1,
                    x2 - bend * 0.9,
                    y2,
                    x2 - bend * 0.2,
                    y2,
                );
                f.cr.line_to(x2, y2);
            }
            f.cr.set_line_width(7.5 * k);
            f.ink(
                if travelled {
                    color
                } else {
                    color.mix(f.pal.tile, 0.66)
                },
                1.0,
            );
            f.stroke();
        }
    }
    let mut hits = Vec::with_capacity(line.stops.len());
    let mut tip: Option<(f64, f64, String, String, Rgba)> = None;
    for (i, s) in line.stops.iter().enumerate() {
        let (x, y) = at(i);
        hits.push((x, y, s.uuid.clone()));
        let is_hot = hot.as_deref() == Some(s.uuid.as_str());
        let live = matches!(s.state, StopState::Next | StopState::Doing);
        let mark = match (s.state, s.yours) {
            (StopState::Doing, _) => f.pal.ok,
            (_, true) => f.pal.warn,
            (StopState::Done, _) => color,
            (StopState::Next, _) => f.pal.bright,
            _ => f.pal.dim,
        };
        if live || is_hot {
            let pulse = if live {
                (f.beat * 2.4).sin() * 0.5 + 0.5
            } else {
                1.0
            };
            f.ink(mark, 0.10 + 0.14 * pulse);
            f.cr.arc(x, y, 16.0 * k + 3.0 * pulse, 0.0, TAU);
            f.fill();
        }
        let shape = |size: f64| {
            if s.yours {
                f.round_rect(x - size, y - size, size * 2.0, size * 2.0, 3.5 * k);
            } else {
                f.cr.new_sub_path();
                f.cr.arc(x, y, size, 0.0, TAU);
            }
        };
        shape(10.5 * k);
        f.ink(f.pal.panel, 1.0);
        f.fill();
        shape(8.5 * k);
        let solid = matches!(s.state, StopState::Done | StopState::Doing)
            || (s.yours && s.state == StopState::Next);
        if solid {
            f.ink(mark, 1.0);
            f.fill();
        } else {
            f.ink(f.pal.well, 1.0);
            let _ = f.cr.fill_preserve();
            f.ink(mark, 1.0);
            f.cr.set_line_width(2.6 * k);
            if s.state == StopState::Parked {
                f.cr.set_dash(&[3.0, 3.0], 0.0);
            }
            f.stroke();
            f.cr.set_dash(&[], 0.0);
        }
        if s.state == StopState::Done {
            // A tick.
            f.ink(f.pal.panel, 1.0);
            f.cr.set_line_width(2.2 * k);
            f.cr.move_to(x - 3.6 * k, y + 0.2 * k);
            f.cr.line_to(x - 1.0 * k, y + 2.8 * k);
            f.cr.line_to(x + 3.8 * k, y - 2.8 * k);
            f.stroke();
        }
        f.font(11.5 * scale, live || is_hot);
        f.ink(
            match s.state {
                StopState::Done => f.pal.dim,
                _ if live || is_hot => f.pal.bright,
                _ => f.pal.fg,
            },
            1.0,
        );
        for (idx, text) in wrap(&s.title, 22, 2).iter().enumerate() {
            f.text(
                text,
                x,
                y + 29.0 * scale + idx as f64 * 15.0 * scale,
                Align::Center,
            );
        }
        if is_hot {
            let state_label = match (s.state, s.yours) {
                (StopState::Done, _) => "finished",
                (StopState::Doing, _) => "started",
                (StopState::Next, true) => "needs you",
                (StopState::Next, false) => "next up",
                (StopState::Waiting, true) => "needs you (waiting)",
                (StopState::Waiting, false) => "waiting",
                (StopState::Parked, _) => "parked",
            };
            tip = Some((x, y, s.title.clone(), state_label.to_string(), mark));
        }
    }
    if let Some((tx, ty, title, state_label, color)) = tip {
        f.tooltip(tx, ty, &[(title, f.pal.bright), (state_label, color)]);
    }
    *r.hits.borrow_mut() = hits;
}

/// Compact circular progress ring showing how often the user took agents'
/// picks (`taken / (taken + passed)`).
pub fn pick_gauge(f: &Frame, data: &(u32, u32)) {
    let (taken, passed) = *data;
    let total = taken + passed;
    let (cx, cy) = (f.w / 2.0, f.h / 2.0);
    let r = (f.w.min(f.h) / 2.0 - 4.0 * f.scale).max(8.0);
    let thick = (5.0 * f.scale).max(3.5);
    f.cr.set_line_width(thick);
    f.cr.set_line_cap(cairo::LineCap::Round);
    f.ink(f.pal.fg, 0.14);
    f.cr.arc(cx, cy, r, 0.0, TAU);
    f.stroke();
    let label = if total == 0 {
        "-".to_string()
    } else {
        let share = taken as f64 / total as f64;
        let sweep = share * TAU * f.grow;
        if sweep > 0.01 {
            f.ink(f.pal.violet, 1.0);
            f.cr.arc(cx, cy, r, -FRAC_PI_2, -FRAC_PI_2 + sweep);
            f.stroke();
        }
        format!("{}%", (share * 100.0).round())
    };
    f.font(10.5 * f.scale, true);
    f.ink(f.pal.bright, 1.0);
    f.text(&label, cx, cy + 3.8 * f.scale, Align::Center);
}

/// Data for the Send card's freight-car queue graphic.
pub struct FreightCars {
    /// Up to 3 `(priority, is_bug)` ready cars to draw directly.
    pub cars: Vec<(char, bool)>,
    pub overflow: usize,
    pub yours: usize,
    pub held: usize,
}

/// Draws ready tasks as solid-backed freight cars coupled along a track,
/// leading toward waiting hands or held tasks.
pub fn freight_cars(f: &Frame, q: &FreightCars) {
    let s = f.scale;
    let k = s.sqrt();
    let cy = f.h / 2.0;
    let car_h = (28.0 * s).min(f.h - 6.0).max(20.0);
    let car_y = cy - car_h / 2.0;
    let gap = 8.0 * s;
    let has_tail = q.yours > 0 || q.held > 0;
    let show_overflow = q.overflow > 0;
    let shown_cars = q.cars.len().min(3);
    let slots = shown_cars + usize::from(show_overflow);

    let pad_x = 4.0 * s;
    let arrow_w = if has_tail { 20.0 * s } else { 0.0 };
    let tail_w = if has_tail { 64.0 * s } else { 0.0 };
    let avail =
        (f.w - pad_x * 2.0 - arrow_w - tail_w - gap * slots.saturating_sub(1) as f64).max(40.0);
    let car_w = if slots == 0 {
        0.0
    } else {
        (avail / slots as f64).min(68.0 * s).max(40.0 * s)
    };

    let mut x = pad_x;
    let mut car_boxes: Vec<(f64, f64, bool, String)> = Vec::new();
    for (pri, bug) in q.cars.iter().take(3) {
        let p = match pri {
            'H' | 'M' | 'L' => *pri,
            _ => '-',
        };
        let text = if *bug {
            format!("{p} bug")
        } else {
            format!("{p} task")
        };
        car_boxes.push((x, car_w, *bug, text));
        x += car_w + gap;
    }
    if show_overflow {
        car_boxes.push((
            x,
            (car_w * 0.72).max(32.0 * s),
            false,
            format!("+{}", q.overflow),
        ));
        x += (car_w * 0.72).max(32.0 * s);
    } else if shown_cars > 0 {
        x -= gap;
    }

    // Coupler segments strictly between cars (never behind text).
    f.cr.set_line_width(2.0 * k);
    f.ink(f.pal.border, 1.0);
    for w in car_boxes.windows(2) {
        let x1 = w[0].0 + w[0].1;
        let x2 = w[1].0;
        if x2 > x1 {
            f.cr.move_to(x1, cy);
            f.cr.line_to(x2, cy);
            f.stroke();
        }
    }

    // Draw solid-backed cars.
    f.font(9.5 * s, true);
    for (cx, cw, bug, text) in &car_boxes {
        f.round_rect(*cx, car_y, *cw, car_h, 5.5 * k);
        f.ink(f.pal.accent.mix(f.pal.well, 0.80), 1.0);
        let _ = f.cr.fill_preserve();
        f.ink(f.pal.accent, 0.88);
        f.cr.set_line_width(1.25 * k);
        f.stroke();

        if *bug {
            let dot_r = 3.0 * k;
            let text_w = f.width(text);
            let group_w = dot_r * 2.0 + 5.0 * s + text_w;
            let start_x = cx + (cw - group_w) / 2.0;
            f.ink(f.pal.bad, 1.0);
            f.cr.new_sub_path();
            f.cr.arc(start_x + dot_r, cy, dot_r, 0.0, TAU);
            f.fill();
            f.ink(f.pal.bright, 1.0);
            f.text(
                text,
                start_x + dot_r * 2.0 + 5.0 * s,
                cy + 3.4 * s,
                Align::Left,
            );
        } else {
            f.ink(f.pal.bright, 1.0);
            f.text(text, cx + cw / 2.0, cy + 3.4 * s, Align::Center);
        }
    }

    // Dashed arrow and waiting tail pill.
    if has_tail {
        let ax1 = x + 3.0 * s;
        let ax2 = ax1 + arrow_w - 6.0 * s;
        f.cr.set_dash(&[3.0 * k, 2.5 * k], 0.0);
        f.ink(f.pal.dim, 0.9);
        f.cr.set_line_width(1.5 * k);
        f.cr.move_to(ax1, cy);
        f.cr.line_to(ax2, cy);
        f.stroke();
        f.cr.set_dash(&[], 0.0);

        f.cr.set_line_cap(cairo::LineCap::Round);
        f.cr.move_to(ax2 - 3.5 * k, cy - 3.5 * k);
        f.cr.line_to(ax2 + 0.5 * k, cy);
        f.cr.line_to(ax2 - 3.5 * k, cy + 3.5 * k);
        f.stroke();

        let tx = ax2 + 5.0 * s;
        let th = car_h - 4.0 * s;
        let ty = cy - th / 2.0;
        let (tail_color, label) = if q.yours > 0 {
            (f.pal.warn, format!("{} yours", q.yours))
        } else {
            (f.pal.dim, format!("{} held", q.held))
        };
        f.round_rect(tx, ty, tail_w - 2.0 * s, th, 5.5 * k);
        f.ink(tail_color.mix(f.pal.well, 0.86), 1.0);
        let _ = f.cr.fill_preserve();
        f.cr.set_dash(&[3.0 * k, 2.5 * k], 0.0);
        f.ink(tail_color, 0.85);
        f.cr.set_line_width(1.15 * k);
        f.stroke();
        f.cr.set_dash(&[], 0.0);
        f.font(9.2 * s, true);
        f.ink(tail_color, 1.0);
        f.text(
            &label,
            tx + (tail_w - 2.0 * s) / 2.0,
            cy + 3.2 * s,
            Align::Center,
        );
    }
}

/// Data for the Hands card's mini fan-out rail graphic.
pub struct MiniRail {
    pub targets: Vec<String>,
    pub more: usize,
}

/// Draws the top unblocked hands task as a glowing amber square fanning out
/// along Bezier tracks to up to 3 unlocked downstream agent tasks.
pub fn mini_rail(f: &Frame, r: &MiniRail) {
    let s = f.scale;
    let k = s.sqrt();
    let count = r.targets.len().min(3);
    if count == 0 {
        return;
    }
    let rx = 20.0 * s;
    let ry = f.h / 2.0;
    let tx = (f.w * 0.34).clamp(74.0 * s, 108.0 * s);
    let ys: Vec<f64> = match count {
        1 => vec![ry],
        2 => vec![f.h * 0.30, f.h * 0.70],
        _ => vec![f.h * 0.19, f.h * 0.50, f.h * 0.81],
    };

    f.cr.set_line_cap(cairo::LineCap::Round);
    f.cr.set_line_width(2.2 * k);
    for &ty in &ys {
        let ex = rx + (tx - rx) * f.grow;
        let ey = ry + (ty - ry) * f.grow;
        let mx = (rx + ex) / 2.0;
        f.ink(f.pal.warn, 0.52);
        f.cr.move_to(rx, ry);
        if (ey - ry).abs() < 0.5 {
            f.cr.line_to(ex, ey);
        } else {
            f.cr.curve_to(mx, ry, mx, ey, ex, ey);
        }
        f.stroke();
    }

    // Glowing amber square (your hands task).
    let glow = 11.5 * k;
    f.ink(f.pal.warn, 0.22);
    f.round_rect(rx - glow, ry - glow, glow * 2.0, glow * 2.0, 5.0 * k);
    f.fill();
    let sq = 6.5 * k;
    f.ink(f.pal.warn, 1.0);
    f.round_rect(rx - sq, ry - sq, sq * 2.0, sq * 2.0, 2.8 * k);
    f.fill();

    // Unlocked cyan agent stops and short labels.
    let label_x = tx + 10.0 * s;
    let avail = (f.w - label_x - 4.0 * s).max(40.0);
    f.font(9.8 * s, false);
    let approx_chars = ((avail / (6.1 * s)).floor() as usize).max(8);
    for (i, &ty) in ys.iter().enumerate() {
        let stop_r = 4.2 * k;
        f.ink(f.pal.well, 1.0);
        f.cr.new_sub_path();
        f.cr.arc(tx, ty, stop_r, 0.0, TAU);
        let _ = f.cr.fill_preserve();
        f.ink(f.pal.accent, 1.0);
        f.cr.set_line_width(1.9 * k);
        f.stroke();

        let text = if i == count - 1 && r.more > 0 {
            format!("+{} more", r.more)
        } else {
            wrap(&r.targets[i], approx_chars, 1)
                .into_iter()
                .next()
                .unwrap_or_default()
        };
        f.ink(
            if i == count - 1 && r.more > 0 {
                f.pal.dim
            } else {
                f.pal.fg
            },
            1.0,
        );
        f.text(&text, label_x, ty + 3.4 * s, Align::Left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_tops_are_round() {
        assert_eq!(nice(0.0), 4.0);
        assert_eq!(nice(7.0), 8.0);
        assert_eq!(nice(11.0), 12.0);
        assert_eq!(nice(23.0), 40.0);
        assert_eq!(nice(45.0), 60.0);
        assert_eq!(nice(83.0), 100.0);
        assert_eq!(nice(197.0), 200.0);
        assert_eq!(nice(309.0), 400.0);
        assert_eq!(nice(1100.0), 1200.0);
    }
}
