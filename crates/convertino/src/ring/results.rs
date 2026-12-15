//! Thumbnails, results, notifications and preferences.

#[allow(clippy::wildcard_imports)]
use super::*;

impl Ring {
    /// Asks the worker for a thumbnail of the single loaded file (spec 5.6)
    /// and fades it into the hub when it arrives. Optional: nothing changes
    /// if it fails or the file is not previewable.
    pub(super) fn request_preview(&self) {
        let token = CancelToken::new();
        let path = {
            let mut s = self.0.state.borrow_mut();
            if let Some(t) = s.preview_cancel.replace(token.clone()) {
                t.cancel();
            }
            s.preview = None;
            match s.files.as_slice() {
                [one] => one.path.clone(),
                _ => return,
            }
        };
        let engine = self.0.engine.clone();
        let weak = self.weak();
        glib::spawn_future_local(async move {
            let job = token.clone();
            let made = gio::spawn_blocking(move || engine.preview(&path, &job)).await;
            let (Some(i), Ok(Some(p))) = (weak.upgrade(), made) else {
                return;
            };
            if token.is_cancelled() {
                return;
            }
            let (w, h, mut rgba) = top_square(p.width as usize, p.height as usize, p.rgba);
            frame(&mut rgba, w, h);
            let bytes = glib::Bytes::from_owned(rgba);
            let texture = gdk::MemoryTexture::new(
                w as i32,
                h as i32,
                gdk::MemoryFormat::R8g8b8a8,
                &bytes,
                w * 4,
            );
            let r = Ring(i);
            r.0.state.borrow_mut().preview = Some(texture.clone().upcast());
            if r.phase() == Phase::Menu {
                r.0.stage.hub().set_preview(Some(texture.upcast_ref()));
                if let Some(t) = r.0.state.borrow().loaded_at {
                    r.time_to_paint("drop to preview", t);
                }
            }
        });
    }

    pub(super) fn notify_done(&self, title: &str, ok: bool) {
        let heading = if ok {
            format!("{title} is ready")
        } else {
            "Couldn't convert".to_owned()
        };
        let n = gio::Notification::new(&heading);
        if !ok {
            n.set_body(Some(title));
        }
        n.set_default_action("app.show");
        self.0.app.send_notification(Some("result"), &n);
    }

    pub(super) fn result_file(&self) -> Option<gio::File> {
        let s = self.0.state.borrow();
        match s.outputs.as_slice() {
            [one] => Some(gio::File::for_path(&one.output)),
            [] => None,
            // Results in several folders: the first one's folder.
            [first, ..] => s
                .folder
                .as_deref()
                .or_else(|| first.output.parent())
                .map(gio::File::for_path),
        }
    }

    pub(super) fn open_result(&self) {
        let Some(file) = self.result_file() else {
            return;
        };
        let launcher = gtk::FileLauncher::new(Some(&file));
        let weak = self.weak();
        launcher.launch(Some(&self.0.window), gio::Cancellable::NONE, move |res| {
            if let Some(i) = weak.upgrade() {
                if res.is_err() {
                    i.toasts.add_toast(adw::Toast::new(
                        "No app is set up to open this kind of file",
                    ));
                } else {
                    Ring(i).hide();
                }
            }
        });
    }

    pub(super) fn show_in_files(&self) {
        let Some(file) = self.result_file() else {
            return;
        };
        let launcher = gtk::FileLauncher::new(Some(&file));
        let weak = self.weak();
        launcher.open_containing_folder(Some(&self.0.window), gio::Cancellable::NONE, move |res| {
            if let (Some(i), Ok(())) = (weak.upgrade(), res) {
                Ring(i).hide();
            }
        });
    }

    pub(super) fn show_details(&self) {
        let details = self.0.state.borrow().error_details.clone();
        let body = if details.is_empty() {
            "No more details are available.".to_owned()
        } else {
            details
        };
        let dialog = adw::AlertDialog::new(Some("Details"), Some(&body));
        dialog.add_response("close", "Close");
        dialog.present(Some(&self.0.window));
    }

    pub(super) fn open_preferences(&self) {
        let weak = self.weak();
        prefs::show(&self.0.window, Settings::load(), move |change| {
            let s = Settings::modify(change);
            if let Some(i) = weak.upgrade() {
                i.settings.replace(s);
            }
        });
    }
}

/// Keeps the top square of a tall picture, such as a document page, so
/// its heading is large enough to recognise in the hub.
fn top_square(w: usize, h: usize, mut rgba: Vec<u8>) -> (usize, usize, Vec<u8>) {
    if h > w * 6 / 5 {
        rgba.truncate(w * w * 4);
        (w, w, rgba)
    } else {
        (w, h, rgba)
    }
}

/// Darkens a preview's outermost pixels slightly, so a white page or photo
/// edge stays visible on the light hub.
fn frame(rgba: &mut [u8], w: usize, h: usize) {
    for y in 0..h {
        for x in 0..w {
            if x != 0 && y != 0 && x + 1 != w && y + 1 != h {
                continue;
            }
            let i = (y * w + x) * 4;
            if let Some(px) = rgba.get_mut(i..i + 4) {
                for c in px.iter_mut().take(3) {
                    *c = (u16::from(*c) * 4 / 5) as u8;
                }
                if let Some(a) = px.get_mut(3) {
                    *a = (*a).max(48);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tall_pictures_keep_their_top() {
        let (w, h, px) = super::top_square(2, 4, vec![7u8; 2 * 4 * 4]);
        assert_eq!((w, h, px.len()), (2, 2, 16));
        let (w, h, _) = super::top_square(4, 4, vec![0u8; 64]);
        assert_eq!((w, h), (4, 4));
    }

    #[test]
    fn frame_darkens_only_the_edge() {
        let mut px = vec![255u8; 3 * 3 * 4];
        super::frame(&mut px, 3, 3);
        assert_eq!(&px[16..20], &[255, 255, 255, 255], "centre untouched");
        assert_eq!(&px[0..4], &[204, 204, 204, 255]);
    }
}
