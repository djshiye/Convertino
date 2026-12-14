//! Open-time measurements for spec 12, printed only with `CONVERTINO_TIMING`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use gtk::glib;

use super::Ring;

impl Ring {
    /// With `CONVERTINO_TIMING` set, prints how long after `since` the next
    /// frame was painted, and the wall-clock time of that paint (for the
    /// spec 12 measurements). Does nothing otherwise.
    pub(super) fn time_to_paint(&self, what: &'static str, since: Instant) {
        if std::env::var_os("CONVERTINO_TIMING").is_none() {
            return;
        }
        self.0.window.add_tick_callback(move |w, _| {
            if let Some(clock) = w.frame_clock() {
                let id: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
                let id2 = id.clone();
                let handler = clock.connect_after_paint(move |c| {
                    let wall = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis());
                    eprintln!(
                        "convertino-timing {what}: {} ms (painted at {wall})",
                        since.elapsed().as_millis()
                    );
                    if let Some(h) = id2.borrow_mut().take() {
                        c.disconnect(h);
                    }
                });
                id.replace(Some(handler));
            }
            glib::ControlFlow::Break
        });
    }
}

/// With `CONVERTINO_TIMING` set, prints `what` with the monotonic clock in
/// microseconds, to line the open up against a key press or GNOME Shell
/// (spec 12 measurements). Does nothing otherwise.
pub(crate) fn mark(what: &str) {
    if std::env::var_os("CONVERTINO_TIMING").is_some() {
        eprintln!("convertino-mark {what} {}", glib::monotonic_time());
    }
}
