//! The board's palette: the one `waybill_core::theme` works out, held for
//! the thread that draws.

use std::cell::{Cell, RefCell};
pub use waybill_core::theme::{Palette, Rgba};

thread_local! {
    static CURRENT: RefCell<Palette> = RefCell::new(Palette::default());
    static SCALE: Cell<f64> = const { Cell::new(1.0) };
}

pub fn current() -> Palette {
    CURRENT.with(|p| p.borrow().clone())
}

pub fn set_current(p: Palette) {
    CURRENT.with(|c| *c.borrow_mut() = p);
}

pub fn scale() -> f64 {
    SCALE.with(Cell::get)
}

pub fn set_scale(s: f64) {
    SCALE.with(|c| c.set(s));
}
