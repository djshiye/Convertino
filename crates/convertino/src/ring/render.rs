//! Drawing each state: wedges, hub text, panels and focus.

#[allow(clippy::wildcard_imports)]
use super::*;

impl Ring {
    pub(super) fn render(&self) {
        let i = &self.0;
        let st = &i.stage;
        let hub = st.hub();
        let state = i.state.borrow();
        let phase = state.phase.clone().unwrap_or(Phase::Idle);
        if phase == Phase::Idle && state.paste_note {
            hub.add_css_class("note")
        } else {
            hub.remove_css_class("note")
        }
        st.set_family_mode(phase == Phase::Idle);
        // Rim key numbers only where a number key does something (6.1).
        if model::number_keys_work(&phase) {
            st.remove_css_class("no-keys");
        } else {
            st.add_css_class("no-keys");
        }
        // Only a cut-short file name gets a tooltip; Menu sets it below.
        hub.set_tooltip_text(None);
        let wedges = st.wedges();
        clear(&st.top());
        clear(&st.bottom());
        for w in &wedges {
            for c in ["active", "faded", "quiet", "family"] {
                w.remove_css_class(c);
            }
            w.set_lit(false);
            w.set_notch(false);
            w.set_sensitive(true);
            w.set_hint_always(state.touch);
        }
        match &phase {
            Phase::Idle => {
                self.show_families(&wedges);
                hub.set_mode(HubMode::Idle);
                let sub = if state.paste_note {
                    "Copy a file\nin Files first"
                } else {
                    "or press Ctrl+V"
                };
                hub.set_text(Some("folder-open-symbolic"), "Choose a file", sub);
                hub.update_property(&[gtk::accessible::Property::Label("Choose a file…")]);
                st.update_property(&[gtk::accessible::Property::Label("Formats")]);
            }
            Phase::DragOver => match &state.hover {
                Hover::Targets { from, shown } => {
                    self.show_slots(&wedges, *from, shown);
                    hub.set_mode(HubMode::DragOver);
                    hub.set_text(Some("folder-download-symbolic"), "Release on a format", "");
                }
                Hover::Unsupported => {
                    st.set_sectors(&[]);
                    hub.set_mode(HubMode::DragRefused);
                    hub.set_text(Some("dialog-error-symbolic"), "Can't convert this file", "");
                }
                Hover::Unknown => {
                    st.set_sectors(&[]);
                    hub.set_mode(HubMode::DragOver);
                    hub.set_text(Some("folder-download-symbolic"), "Release to choose", "");
                }
            },
            Phase::Menu => {
                if let Some(from) = state.files.first().map(|f| f.format) {
                    self.show_slots(&wedges, from, &state.shown);
                }
                self.render_file_hub(&state.files);
            }
            Phase::Converting {
                target,
                progress,
                current,
            } => {
                let idx = state
                    .shown
                    .iter()
                    .position(|s| s.offered && s.slot.format == *target);
                // Cancel goes in the lower band, or the upper one when the
                // chosen wedge sits at the bottom.
                let chosen_low = idx
                    .and_then(|i| state.shown.get(i))
                    .is_some_and(|s| (135.0..=225.0).contains(&s.slot.angle));
                let cancel_at = if chosen_low { 0.0 } else { 180.0 };
                for (n, w) in wedges.iter().enumerate() {
                    if Some(n) == idx {
                        w.add_css_class("active");
                    } else {
                        // Other wedges fade but keep their labels, except
                        // the ones under Cancel, so it reads cleanly.
                        w.add_css_class("faded");
                        let under_cancel = state
                            .shown
                            .get(n)
                            .is_some_and(|s| slots::distance(s.slot.angle, cancel_at) < 40.0);
                        if under_cancel {
                            w.add_css_class("quiet");
                        }
                    }
                    w.set_focusable(false);
                }
                let cancel_panel = if chosen_low { st.top() } else { st.bottom() };
                hub.set_mode(HubMode::Progress(*progress));
                let pct = progress.map(|p| format!("{}%", (p * 100.0).round() as u32));
                let total = state.files.len();
                let title = match (&pct, total) {
                    (Some(p), 1) => p.clone(),
                    (Some(p), _) => format!("{current} of {total} · {p}"),
                    (None, 1) => "Converting…".to_owned(),
                    (None, _) => format!("{current} of {total}"),
                };
                let left = match (state.started, progress) {
                    (Some(t), Some(p)) => {
                        model::time_left(t.elapsed().as_secs_f64(), *p).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                hub.set_text(None, &title, &left);
                hub.update_property(&[gtk::accessible::Property::Label(&format!(
                    "Converting to {}",
                    target.label()
                ))]);
                let cancel = gtk::Button::with_label("Cancel");
                cancel.add_css_class("pill");
                cancel.set_halign(gtk::Align::Center);
                cancel.connect_clicked({
                    let f = self.with(|r| r.cancel());
                    move |_| f()
                });
                cancel_panel.append(&cancel);
            }
            Phase::Success => {
                st.set_sectors(&[]);
                hub.set_mode(HubMode::Success);
                hub.set_text(Some("object-select-symbolic"), "Converted", "");
                hub.update_property(&[gtk::accessible::Property::Label("Converted")]);
                let top = st.top();
                let (title, sub) = success_text(&state, &self.downloads());
                let name = gtk::Label::new(Some(&model::middle_ellipsis(&title, 30)));
                name.add_css_class("heading");
                name.set_tooltip_text(Some(&title));
                let where_ = gtk::Label::new(Some(&sub));
                where_.add_css_class("secondary");
                where_.set_wrap(true);
                where_.set_justify(gtk::Justification::Center);
                top.append(&name);
                top.append(&where_);
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.set_halign(gtk::Align::Center);
                let show = gtk::Button::with_label("Show in Files");
                show.add_css_class("pill");
                show.connect_clicked({
                    let f = self.with(|r| r.show_in_files());
                    move |_| f()
                });
                let open = gtk::Button::with_label(if state.outputs.len() > 1 {
                    "Open Folder"
                } else {
                    "Open"
                });
                open.add_css_class("pill");
                open.add_css_class("suggested-action");
                open.connect_clicked({
                    let f = self.with(|r| r.open_result());
                    move |_| f()
                });
                row.append(&show);
                row.append(&open);
                st.bottom().append(&row);
            }
            Phase::Error => {
                st.set_sectors(&[]);
                hub.set_mode(HubMode::Error);
                hub.set_text(Some("dialog-error-symbolic"), "Couldn't convert", "");
                hub.update_property(&[gtk::accessible::Property::Label("Couldn't convert")]);
                let (title, body) = error_text(&state);
                let t = gtk::Label::new(Some(&title));
                t.add_css_class("heading");
                t.set_wrap(true);
                t.set_justify(gtk::Justification::Center);
                let b = gtk::Label::new(Some(&body));
                b.add_css_class("secondary");
                b.set_wrap(true);
                b.set_justify(gtk::Justification::Center);
                b.set_max_width_chars(34);
                st.top().append(&t);
                st.top().append(&b);
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.set_halign(gtk::Align::Center);
                let details = gtk::Button::with_label("Details");
                details.add_css_class("pill");
                details.connect_clicked({
                    let f = self.with(|r| r.show_details());
                    move |_| f()
                });
                let choose = gtk::Button::with_label("Choose File…");
                choose.add_css_class("pill");
                choose.add_css_class("suggested-action");
                choose.connect_clicked({
                    let f = self.with(|r| r.choose(None));
                    move |_| f()
                });
                row.append(&details);
                row.append(&choose);
                st.bottom().append(&row);
            }
        }
        for w in &wedges {
            w.refresh_hint();
        }
        st.refresh_colors();
    }

    pub(super) fn render_file_hub(&self, files: &[Loaded]) {
        let hub = self.0.stage.hub();
        hub.set_mode(HubMode::File);
        let Some(first) = files.first() else { return };
        let icon = family_icon(first.format.family());
        if files.len() == 1 {
            let name = model::file_name(&first.path);
            let sub = format!(
                "{} · {}",
                first.format.label(),
                model::human_size(first.size)
            );
            hub.set_text(Some(icon), "", &sub);
            let shown = hub.set_file_title(&name);
            hub.set_tooltip_text(model::hub_tooltip(&Phase::Menu, files, &shown).as_deref());
            if let Some(t) = &self.0.state.borrow().preview {
                hub.set_preview(Some(t));
            }
            hub.update_property(&[gtk::accessible::Property::Label(&format!(
                "{name}, {}, {}",
                first.format.description(),
                model::human_size(first.size)
            ))]);
        } else {
            let label = model::batch_label(files);
            let total: u64 = files.iter().map(|f| f.size).sum();
            hub.set_text(Some(icon), &label, &model::human_size(total));
            hub.update_property(&[gtk::accessible::Property::Label(&label)]);
        }
    }

    pub(super) fn focus_default(&self) {
        let st = &self.0.stage;
        match self.phase() {
            Phase::Menu => {
                let (shown, from) = {
                    let s = self.0.state.borrow();
                    (s.shown.clone(), s.files.first().map(|f| f.format))
                };
                let last = from
                    .and_then(|f| self.0.settings.borrow().last_target(f.id()))
                    .and_then(|id| Format::from_id(&id));
                if let Some(w) =
                    slots::default_focus(&shown, last).and_then(|i| st.wedges().get(i).cloned())
                {
                    w.grab_focus();
                }
            }
            Phase::Success | Phase::Error | Phase::Converting { .. } => {
                // The suggested button (Open, Choose File…), or Cancel.
                let mut last = None;
                let mut stack: Vec<gtk::Widget> = vec![st.top().upcast(), st.bottom().upcast()];
                while let Some(w) = stack.pop() {
                    if w.is::<gtk::Button>()
                        && (last.is_none() || w.has_css_class("suggested-action"))
                    {
                        last = Some(w.clone());
                    }
                    let mut c = w.last_child();
                    while let Some(x) = c {
                        stack.push(x.clone());
                        c = x.prev_sibling();
                    }
                }
                if let Some(b) = last {
                    b.grab_focus();
                }
            }
            _ => {
                st.hub().grab_focus();
            }
        }
    }

    /// The Idle ring: seven evenly spaced family wedges.
    fn show_families(&self, wedges: &[crate::wedge::Wedge]) {
        let sectors: Vec<Sector> = slots::even(FAMILIES.len())
            .into_iter()
            .map(|(start, end, label)| Sector { start, end, label })
            .collect();
        self.0.stage.set_sectors(&sectors);
        for (n, (w, fam)) in wedges.iter().zip(FAMILIES).enumerate() {
            w.add_css_class("family");
            w.set_content(fam.label, "", Some(fam.icon), Some(n + 1));
            // The name is the visible label (WCAG 2.5.3); what it does is
            // said after it, in place of the tooltip.
            w.set_accessible_role_label(fam.label, &(n + 1).to_string());
            w.update_property(&[gtk::accessible::Property::Description(fam.action)]);
            w.set_tooltip_text(Some(&format!("{} · {}", fam.label, n + 1)));
        }
    }

    /// A family's fixed slots for one input (spec 9.8): a wedge for each
    /// target offered and a notch for the rest.
    fn show_slots(&self, wedges: &[crate::wedge::Wedge], from: Format, shown: &[Shown]) {
        let sectors: Vec<Sector> = shown
            .iter()
            .map(|s| Sector {
                start: s.start,
                end: s.end,
                label: s.slot.angle,
            })
            .collect();
        self.0.stage.set_sectors(&sectors);
        let count = shown.iter().filter(|s| s.offered).count();
        let mut pos = 0;
        for (w, s) in wedges.iter().zip(shown) {
            let label = s.slot.format.label();
            if !s.offered {
                w.set_content("", "", None, None);
                w.set_notch(true);
                w.set_tooltip_text(None);
                continue;
            }
            pos += 1;
            w.set_content(label, s.slot.hint, None, Some(usize::from(s.slot.key)));
            let name = format!("{label}, {}", s.slot.hint.to_lowercase());
            w.set_accessible_role_label(&name, &s.slot.key.to_string());
            w.update_property(&[gtk::accessible::Property::Description(&format!(
                "{pos} of {count}"
            ))]);
            w.set_tooltip_text(Some(&format!("{label} · {}", s.slot.key)));
        }
        self.0
            .stage
            .update_property(&[gtk::accessible::Property::Label(&format!(
                "Formats for {}",
                from.label()
            ))]);
    }
}

pub(super) fn success_text(s: &State, downloads: &std::path::Path) -> (String, String) {
    match s.outputs.as_slice() {
        [one] => {
            let size = std::fs::metadata(&one.output).map(|m| m.len()).unwrap_or(0);
            let folder = one.output.parent().unwrap_or(downloads);
            let place = if one.is_folder || size == 0 {
                model::saved_in(folder, Some(downloads))
            } else {
                format!(
                    "{} · {}",
                    model::saved_in(folder, Some(downloads)),
                    model::human_size(size)
                )
            };
            (model::file_name(&one.output), place)
        }
        many => {
            let folder = s.folder.clone().unwrap_or_else(|| downloads.to_path_buf());
            (
                format!("{} files converted", many.len()),
                model::saved_in(&folder, Some(downloads)),
            )
        }
    }
}

pub(super) fn error_text(s: &State) -> (String, String) {
    match s.failures.first() {
        Some((text, _)) => {
            let (t, b) = text.split_once('\n').unwrap_or((text.as_str(), ""));
            (t.to_owned(), b.to_owned())
        }
        None => ("Couldn't convert".into(), String::new()),
    }
}
