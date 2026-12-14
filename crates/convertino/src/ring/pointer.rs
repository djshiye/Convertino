//! Pointer selection, drag sniffing and theme following.

#[allow(clippy::wildcard_imports)]
use super::*;
use crate::geometry;

/// How far off an early drag position must be before the ring moves.
const REPLACE_PX: f32 = 24.0;

impl Ring {
    /// Follows the system style: colours, and the window's "hc" class for
    /// the high-contrast rules in style.css.
    pub(super) fn sync_theme(&self) {
        if adw::StyleManager::default().is_high_contrast() {
            self.0.window.add_css_class("hc");
        } else {
            self.0.window.remove_css_class("hc");
        }
        self.0.stage.refresh_colors();
    }

    /// Remembers whether the last press came from a touchscreen, where
    /// every wedge shows its second line (spec 6.6).
    pub(super) fn note_device(&self, device: Option<gdk::Device>) {
        let touch = device.is_some_and(|d| d.source() == gdk::InputSource::Touchscreen);
        let changed = {
            let mut s = self.0.state.borrow_mut();
            std::mem::replace(&mut s.touch, touch) != touch
        };
        if changed {
            for w in self.0.stage.wedges() {
                w.set_hint_always(touch);
                w.refresh_hint();
            }
        }
    }

    /// Places the ring from a pointer or drag position. Until the fade-in
    /// starts, the latest position wins, and one that arrives after Shell's
    /// zoom starts the fade at once. Positions sent during the zoom are
    /// scaled by it, so after the fade-in the first true position places
    /// the ring again if it is more than `REPLACE_PX` off.
    pub(super) fn note_pointer(&self, x: f64, y: f64) {
        let (x, y) = (x as f32, y as f32);
        let (revealed, settled, early, epoch) = {
            let s = self.0.state.borrow();
            (s.revealed, s.zoom_settled, s.placed_early, s.fade_epoch)
        };
        if !revealed {
            if self.0.stage.pointer() != Some((x, y)) {
                if !self.0.stage.has_pointer() {
                    mark("pointer");
                }
                self.0.stage.set_pointer(Some((x, y)));
            }
            self.0.state.borrow_mut().placed_early = !settled;
            if settled {
                self.reveal(epoch);
            }
            return;
        }
        if early && settled {
            if let Some((px, py)) = self.0.stage.pointer()
                && (px - x).hypot(py - y) > REPLACE_PX
            {
                self.0.stage.set_pointer(Some((x, y)));
            }
            self.0.state.borrow_mut().placed_early = false;
        }
    }

    /// The wedge a pointer at compass angle `a` and unscaled radius `r`
    /// selects, never a notch. `release` adds the 64 px margin past the rim.
    pub(super) fn pick(&self, a: f32, r: f32, release: bool) -> Option<usize> {
        if !geometry::in_band(r, release) {
            return None;
        }
        let s = self.0.state.borrow();
        match s.phase.as_ref().unwrap_or(&Phase::Idle) {
            Phase::Menu => slots::magnet(&s.shown, s.lit, a),
            Phase::DragOver => match &s.hover {
                Hover::Targets { shown, .. } => slots::magnet(shown, s.lit, a),
                _ => None,
            },
            Phase::Idle => slots::even(FAMILIES.len())
                .iter()
                .position(|(start, end, _)| slots::within(a, *start, *end, 0.0)),
            _ => None,
        }
    }

    /// Lights one wedge (or none) as the pointer's selection.
    pub(super) fn light(&self, lit: Option<usize>) {
        let changed = {
            let mut s = self.0.state.borrow_mut();
            std::mem::replace(&mut s.lit, lit) != lit
        };
        if !changed {
            return;
        }
        for (n, w) in self.0.stage.wedges().iter().enumerate() {
            w.set_lit(Some(n) == lit);
            w.refresh_hint();
        }
    }

    /// Reads a hovered drag's files (spike S1): when the compositor lets
    /// us, the ring shows the file's target wedges before the drop.
    pub(super) fn sniff(&self, paths: Vec<PathBuf>) {
        let serial = self.0.state.borrow().hover_serial;
        let weak = self.weak();
        glib::spawn_future_local(async move {
            let detected = gio::spawn_blocking(move || {
                paths
                    .iter()
                    .take(model::MAX_FILES)
                    .filter_map(|p| {
                        let format = convertino_core::detect(p).ok()?;
                        Some(Loaded {
                            path: p.clone(),
                            format,
                            size: 0,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .await;
            let (Some(i), Ok(files)) = (weak.upgrade(), detected) else {
                return;
            };
            let r = Ring(i);
            let hover = match files.first() {
                None => Hover::Unsupported,
                Some(first) => {
                    let engine = &r.0.engine;
                    let offered: Vec<Format> = model::shared_targets(&files, |f| engine.targets(f))
                        .iter()
                        .map(|t| t.format)
                        .collect();
                    if offered.is_empty() {
                        Hover::Unsupported
                    } else {
                        Hover::Targets {
                            from: first.format,
                            shown: slots::arrange(slots::layout(first.format), &offered),
                        }
                    }
                }
            };
            {
                let mut s = r.0.state.borrow_mut();
                if s.hover_serial != serial {
                    return;
                }
                s.hover = hover;
            }
            if r.phase() == Phase::DragOver {
                r.render();
                r.0.stage.fan_out();
            }
        });
    }
}
