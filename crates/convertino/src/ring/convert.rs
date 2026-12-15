//! Loading files, running conversions and showing results.

use super::render::success_text;
#[allow(clippy::wildcard_imports)]
use super::*;
use crate::settings::OnConflict;

impl Ring {
    /// Detects the files' formats off the main thread, then shows the menu.
    pub fn load(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if self.is_busy() {
            // The running conversion owns the loaded files until it ends.
            self.0.toasts.add_toast(adw::Toast::new(
                "Wait for this conversion to finish, then add more files",
            ));
            return;
        }
        if paths.len() > model::MAX_FILES {
            self.show_error(
                "Too many files".into(),
                "Drop up to 100 files at a time.".into(),
                String::new(),
            );
            return;
        }
        let started = Instant::now();
        let epoch = {
            let mut s = self.0.state.borrow_mut();
            s.load_epoch += 1;
            s.load_epoch
        };
        let weak = self.weak();
        glib::spawn_future_local(async move {
            let detected = gio::spawn_blocking(move || {
                paths
                    .into_iter()
                    .map(|p| {
                        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                        let res = convertino_core::detect(&p);
                        (p, size, res)
                    })
                    .collect::<Vec<_>>()
            })
            .await;
            let (Some(i), Ok(detected)) = (weak.upgrade(), detected) else {
                return;
            };
            let r = Ring(i);
            // A newer load, or a conversion started meanwhile, wins.
            if r.0.state.borrow().load_epoch != epoch || r.is_busy() {
                return;
            }
            r.time_to_paint("drop to wedges", started);
            r.0.state.borrow_mut().loaded_at = Some(started);
            r.loaded(detected);
        });
    }

    pub(super) fn loaded(&self, detected: Vec<(PathBuf, u64, Result<Format, ConvertError>)>) {
        let mut files = Vec::new();
        let mut first_error = None;
        for (path, size, res) in detected {
            match res {
                Ok(format) => files.push(Loaded { path, format, size }),
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some((model::file_name(&path), e));
                    }
                }
            }
        }
        if files.is_empty() {
            let (name, e) =
                first_error.unwrap_or_else(|| (String::new(), ConvertError::UnknownFormat));
            self.announce(&format!("{}. {}", e.title(), e.body(&name)), true);
            self.show_error(e.title(), e.body(&name), e.details());
            return;
        }
        let Some(first) = files.first() else { return };
        let engine = &self.0.engine;
        let targets = model::shared_targets(&files, |f| engine.targets(f));
        if targets.is_empty() {
            let (title, body) = if files.len() > 1 {
                (
                    "These files don't share a format".to_owned(),
                    "Drop files of one kind at a time.".to_owned(),
                )
            } else {
                let tool = engine
                    .targets(first.format)
                    .into_iter()
                    .find_map(|t| t.missing);
                let e = tool.map_or(ConvertError::UnknownFormat, ConvertError::MissingTool);
                (e.title(), e.body(&model::file_name(&first.path)))
            };
            self.show_error(title, body, String::new());
            return;
        }
        if let Some((name, _)) = &first_error {
            self.0.toasts.add_toast(adw::Toast::new(&format!(
                "{name} couldn't be read and was left out"
            )));
        }
        let summary = if files.len() == 1 {
            format!("{} loaded", model::file_name(&first.path))
        } else {
            format!("{} loaded", model::batch_label(&files))
        };
        let offered: Vec<Format> = targets.iter().map(|t| t.format).collect();
        let shown = slots::arrange(slots::layout(first.format), &offered);
        let last = self
            .0
            .settings
            .borrow()
            .last_target(first.format.id())
            .and_then(|id| Format::from_id(&id));
        let focus = slots::default_focus(&shown, last);
        let n = offered.len();
        let where_ = focus
            .and_then(|f| {
                let s = shown.get(f)?;
                let pos = shown.iter().take(f + 1).filter(|s| s.offered).count();
                Some(format!(
                    " {}, {pos} of {n}, key {}.",
                    s.slot.format.label(),
                    s.slot.key
                ))
            })
            .unwrap_or_default();
        let pending = {
            let mut s = self.0.state.borrow_mut();
            s.files = files;
            s.targets = targets;
            s.shown = shown;
            s.lit = None;
            s.outputs.clear();
            s.failures.clear();
            s.pending.take().filter(|t| offered.contains(t))
        };
        self.set_phase(Phase::Menu);
        self.0.stage.fan_out();
        self.request_preview();
        if let Some(t) = pending {
            // Released on a format while dragging (E1): convert at once.
            self.convert(t);
            return;
        }
        self.focus_default();
        let formats = if n == 1 { "format" } else { "formats" };
        self.announce(
            &format!(
                "{summary}. {n} {formats}.{where_} Press a number to convert, or Escape to close."
            ),
            false,
        );
    }

    pub(super) fn show_error(&self, title: String, body: String, details: String) {
        {
            let mut s = self.0.state.borrow_mut();
            s.error_details = details;
            s.outputs.clear();
            s.files.clear();
        }
        self.set_phase_error(title, body);
    }

    pub(super) fn set_phase_error(&self, title: String, body: String) {
        self.0.state.borrow_mut().failures =
            vec![(format!("{title}\n{body}"), ConvertError::Failed)];
        self.set_phase(Phase::Error);
        self.focus_default();
    }

    // ----- converting ----------------------------------------------------

    pub(super) fn downloads(&self) -> PathBuf {
        settings::downloads()
    }

    /// Converts the loaded files to `target`: asks where to save when
    /// Preferences say so, and about a taken name when they say so.
    pub(super) fn convert(&self, target: Format) {
        let from = self.0.state.borrow().files.first().map(|f| f.format);
        let st = Settings::modify(|s| {
            if let Some(from) = from {
                s.set_last_target(from.id(), target.id());
            }
        });
        let (ask, place) = (st.ask_output, st.output);
        self.0.settings.replace(st);
        let folder = match place {
            OutputPlace::Downloads => Some(self.downloads()),
            OutputPlace::NextToOriginal => None,
        };
        if !ask {
            self.check_conflict(target, folder);
            return;
        }
        let initial = folder.or_else(|| {
            let s = self.0.state.borrow();
            s.files
                .first()
                .and_then(|f| f.path.parent().map(PathBuf::from))
        });
        let dialog = gtk::FileDialog::builder()
            .title("Save Converted Files In")
            .accept_label("Save Here")
            .modal(true)
            .build();
        if let Some(f) = initial {
            dialog.set_initial_folder(Some(&gio::File::for_path(f)));
        }
        let weak = self.weak();
        dialog.select_folder(Some(&self.0.window), gio::Cancellable::NONE, move |res| {
            let Some(i) = weak.upgrade() else { return };
            // Dismissed: stay on the menu.
            if let Some(dir) = res.ok().and_then(|f| f.path()) {
                Ring(i).check_conflict(target, Some(dir));
            }
        });
    }

    /// With "Ask" for taken names, one file whose result name exists gets
    /// "Replace holiday.jpg?" first (spec 7.2). Otherwise converts at once.
    pub(super) fn check_conflict(&self, target: Format, folder: Option<PathBuf>) {
        let taken = {
            let s = self.0.state.borrow();
            match (s.files.as_slice(), self.0.settings.borrow().on_conflict) {
                ([one], OnConflict::Ask) => {
                    let dir = folder
                        .clone()
                        .or_else(|| one.path.parent().map(PathBuf::from));
                    let name = convertino_core::naming::candidate(
                        &convertino_core::naming::clean_stem(&one.path),
                        target.extension(),
                        0,
                    );
                    dir.map(|d| d.join(&name))
                        .filter(|p| p.symlink_metadata().is_ok_and(|m| m.is_file()))
                        .map(|_| name)
                }
                _ => None,
            }
        };
        let Some(name) = taken else {
            self.start(target, folder, false);
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&format!("Replace \u{201c}{name}\u{201d}?")),
            Some("A file with this name already exists. Replacing it overwrites its contents."),
        );
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("keep", "Keep Both"),
            ("replace", "Replace"),
        ]);
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("keep"));
        dialog.set_close_response("cancel");
        let weak = self.weak();
        dialog.connect_response(None, move |_, response| {
            let Some(i) = weak.upgrade() else { return };
            let r = Ring(i);
            match response {
                "keep" => r.start(target, folder.clone(), false),
                "replace" => r.start(target, folder.clone(), true),
                _ => r.focus_default(),
            }
        });
        dialog.present(Some(&self.0.window));
    }

    /// Runs the conversion. `folder` `None` means next to each original;
    /// where that folder can't be written, the result goes to Downloads.
    pub(super) fn start(&self, target: Format, folder: Option<PathBuf>, replace: bool) {
        let files = self.0.state.borrow().files.clone();
        let options = self.0.settings.borrow().options();
        let downloads = self.downloads();
        let token = CancelToken::new();
        {
            let mut s = self.0.state.borrow_mut();
            s.cancel = Some(token.clone());
            s.started = Some(Instant::now());
            s.outputs.clear();
            s.failures.clear();
            s.folder = None;
            s.moved = 0;
            s.last_announced = None;
        }
        self.set_phase(Phase::Converting {
            target,
            progress: Some(0.0),
            current: 1,
        });
        self.focus_default();
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let engine = self.0.engine.clone();
        std::thread::spawn(move || {
            for (index, f) in files.iter().enumerate() {
                if token.is_cancelled() {
                    break;
                }
                let mut req = Request {
                    input: f.path.clone(),
                    to: target,
                    folder: folder.clone(),
                    replace,
                    options,
                };
                let progress_tx = tx.clone();
                let mut last = Instant::now() - Duration::from_secs(1);
                let mut progress = |fraction: f32| {
                    if last.elapsed() > Duration::from_millis(50) || fraction >= 1.0 {
                        last = Instant::now();
                        let _ = progress_tx.send_blocking(Msg::Progress { index, fraction });
                    }
                };
                let mut result = engine.convert(&req, &mut progress, &token);
                let mut moved = false;
                if folder.is_none() && result == Err(ConvertError::FolderNotWritable) {
                    // Next to the original is not writable here (a read-only
                    // disk, or Flatpak's per-file document folder): Downloads.
                    req.folder = Some(downloads.clone());
                    req.replace = false;
                    result = engine.convert(&req, &mut progress, &token);
                    moved = result.is_ok();
                }
                if tx
                    .send_blocking(Msg::Finished {
                        index,
                        result,
                        moved,
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = tx.send_blocking(Msg::AllDone);
        });
        let weak = self.weak();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(i) = weak.upgrade() else { return };
                Ring(i).on_msg(msg, target);
            }
        });
    }

    pub(super) fn on_msg(&self, msg: Msg, target: Format) {
        match msg {
            Msg::Progress { index, fraction } => {
                let total = self.0.state.borrow().files.len().max(1);
                if !matches!(self.phase(), Phase::Converting { .. }) {
                    return;
                }
                let overall = (index as f32 + fraction) / total as f32;
                self.0.state.borrow_mut().phase = Some(Phase::Converting {
                    target,
                    progress: Some(overall),
                    current: index + 1,
                });
                self.render_progress_only(target, overall, index + 1);
                self.announce_progress(overall);
            }
            Msg::Finished {
                index,
                result,
                moved,
            } => {
                let name = self
                    .0
                    .state
                    .borrow()
                    .files
                    .get(index)
                    .map(|f| model::file_name(&f.path))
                    .unwrap_or_default();
                let mut s = self.0.state.borrow_mut();
                match result {
                    Ok(o) => {
                        s.moved += usize::from(moved);
                        s.outputs.push(o);
                    }
                    Err(e) => s.failures.push((name, e)),
                }
            }
            Msg::AllDone => self.finished(),
        }
    }

    pub(super) fn render_progress_only(&self, target: Format, overall: f32, current: usize) {
        let hub = self.0.stage.hub();
        hub.set_mode(HubMode::Progress(Some(overall)));
        let s = self.0.state.borrow();
        let total = s.files.len();
        let pct = format!("{}%", (overall * 100.0).round() as u32);
        let title = if total > 1 {
            format!("{current} of {total} · {pct}")
        } else {
            pct
        };
        let left = s
            .started
            .and_then(|t| model::time_left(t.elapsed().as_secs_f64(), overall))
            .unwrap_or_default();
        hub.set_text(None, &title, &left);
        hub.update_property(&[
            gtk::accessible::Property::Label(&format!("Converting to {}", target.label())),
            gtk::accessible::Property::ValueNow(f64::from(overall * 100.0)),
        ]);
    }

    /// Every 25%, never more often than every 2 s (design spec 6.4).
    pub(super) fn announce_progress(&self, overall: f32) {
        let quarter = ((overall * 4.0).floor() as u32).min(3) * 25;
        if quarter == 0 {
            return;
        }
        let due = {
            let s = self.0.state.borrow();
            // The job's start counts as an announcement, so a quick job
            // says nothing until it is done.
            match s.last_announced {
                Some((q, t)) => q != quarter && t.elapsed() >= Duration::from_secs(2),
                None => s
                    .started
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(2)),
            }
        };
        if due {
            self.0.state.borrow_mut().last_announced = Some((quarter, Instant::now()));
            self.announce(&format!("{quarter} percent"), false);
        }
    }

    pub(super) fn finished(&self) {
        let visible = self.0.window.is_visible();
        let (ok, failed, end, total, moved) = {
            let mut s = self.0.state.borrow_mut();
            let asked = s.cancel.take().is_some_and(|t| t.is_cancelled());
            let errors: Vec<ConvertError> = s.failures.iter().map(|(_, e)| e.clone()).collect();
            s.folder = model::common_folder(s.outputs.iter().map(|o| o.output.as_path()));
            let end = model::run_end(s.outputs.len(), &errors, asked);
            (
                s.outputs.len(),
                s.failures.len(),
                end,
                s.files.len(),
                s.moved,
            )
        };
        if let model::End::Cancelled { saved } = end {
            self.set_phase(Phase::Menu);
            self.focus_default();
            let note = model::cancelled_note(saved, total);
            self.0.toasts.add_toast(adw::Toast::new(&note));
            self.announce(&format!("{note}."), false);
            return;
        }
        if moved > 0 {
            self.0.toasts.add_toast(adw::Toast::new(
                "Saved in Downloads, as the original's folder can't be written to",
            ));
        }
        if failed == 0 {
            self.set_phase(Phase::Success);
            self.focus_default();
            let (title, sub) = success_text(&self.0.state.borrow(), &self.downloads());
            self.announce(&format!("Converted. {title} {}.", spoken(&sub)), true);
            if !visible {
                self.notify_done(&title, true);
            }
        } else {
            let details = {
                let s = self.0.state.borrow();
                s.failures
                    .iter()
                    .map(|(n, e)| format!("{n}: {}", e.details()))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let (title, body) = {
                let s = self.0.state.borrow();
                match (ok, s.failures.first()) {
                    (0, Some((name, e))) => (e.title(), e.body(name)),
                    (_, _) => (
                        format!("{ok} of {} converted", ok + failed),
                        if failed == 1 {
                            "One file couldn't be converted.".into()
                        } else {
                            format!("{failed} files couldn't be converted.")
                        },
                    ),
                }
            };
            self.0.state.borrow_mut().error_details = details;
            self.announce(&format!("{title}. {body}"), true);
            self.set_phase_error(title.clone(), body);
            if !visible {
                self.notify_done(&title, false);
            }
        }
    }

    pub(super) fn cancel(&self) {
        if let Some(t) = self.0.state.borrow().cancel.as_ref() {
            t.cancel();
        }
    }
}

/// The success line as Orca should say it: "Saved in Downloads · 20 KB"
/// becomes "saved in Downloads, 20 KB" (folder names keep their case).
fn spoken(line: &str) -> String {
    let line = line.replace(" · ", ", ");
    let mut chars = line.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => line,
    }
}

#[cfg(test)]
mod spoken_tests {
    use super::spoken;

    #[test]
    fn success_line_reads_well() {
        assert_eq!(
            spoken("Saved in Downloads · 20 KB"),
            "saved in Downloads, 20 KB"
        );
        assert_eq!(spoken(""), "");
    }
}
