//! The light resident (design spec 12): keeps Convertino warm without GTK.
//!
//! A GTK process with its window hidden still holds 40–90 MB. The budget for
//! the resident process is 30 MB, so once the ring has been hidden and unused
//! for five minutes, the app replaces itself (`exec`, same process) with a
//! light resident. The light resident never starts GTK: it owns the app's
//! D-Bus name, listens for the global shortcut, and on any request replaces
//! itself again with the full app, passing the request and the activation
//! token on. That open is a cold open (spec 12 accepts that).
//!
//! The login autostart (`--gapplication-service`) starts light too.

use std::cell::Cell;
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::portal;

/// How long the ring stays hidden and unused before the app goes light.
pub const IDLE_DROP: Duration = Duration::from_secs(5 * 60);

/// The resident-memory budget from spec 12, in bytes.
pub const BUDGET_BYTES: u64 = 30 * 1024 * 1024;

/// The flag that starts the light resident.
pub const SERVICE_FLAG: &str = "--gapplication-service";

/// True when the arguments ask for the background service.
pub fn is_service(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| a == SERVICE_FLAG)
}

/// Runs the light resident: no GTK, no window, no timers.
pub fn run(app_id: &str) -> glib::ExitCode {
    let app = gio::Application::new(Some(app_id), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    // Only the first request replaces the process; later ones that arrive
    // before the exec are passed to the full app as a second launch.
    let leaving = Rc::new(Cell::new(false));

    app.connect_startup({
        let leaving = leaving.clone();
        move |app| {
            std::mem::forget(app.hold());
            let app = app.clone();
            let leaving = leaving.clone();
            glib::spawn_future_local(async move {
                portal::shared()
                    .start(move |token| become_full(&app, &leaving, vec!["--toggle".into()], token))
                    .await;
            });
        }
    });

    // Notification "Show" and anything else that names an action.
    let show = gio::SimpleAction::new("show", None);
    show.connect_activate({
        let app = app.clone();
        let leaving = leaving.clone();
        move |_, _| become_full(&app, &leaving, vec!["--toggle".into()], None)
    });
    app.add_action(&show);
    let quit = gio::SimpleAction::new("quit", None);
    quit.connect_activate({
        let app = app.clone();
        move |_, _| app.quit()
    });
    app.add_action(&quit);

    app.connect_activate({
        let leaving = leaving.clone();
        move |app| become_full(app, &leaving, Vec::new(), None)
    });

    app.connect_command_line(move |app, cmd| {
        let mut args: Vec<OsString> = Vec::new();
        for a in cmd.arguments().iter().skip(1) {
            match a.to_str() {
                // This process is the service already.
                Some(SERVICE_FLAG) => {}
                Some(s) if s.starts_with("--") => args.push(a.clone()),
                // Files: absolute paths, since the launch came from
                // another working folder.
                _ => {
                    if let Some(p) = cmd.create_file_for_arg(a).path() {
                        args.push(p.into_os_string());
                    }
                }
            }
        }
        // The login autostart itself: stay light.
        let only_service = cmd
            .arguments()
            .iter()
            .skip(1)
            .all(|a| a.to_str() == Some(SERVICE_FLAG));
        if !only_service {
            let token = token_of(cmd.platform_data().as_ref());
            become_full(app, &leaving, args, token);
        }
        glib::ExitCode::SUCCESS
    });

    app.run_with_args(&std::env::args().collect::<Vec<_>>())
}

/// Replaces this process with the full app, once the reply to the launch
/// that asked for it has gone out.
fn become_full(
    app: &gio::Application,
    leaving: &Rc<Cell<bool>>,
    args: Vec<OsString>,
    token: Option<String>,
) {
    if leaving.replace(true) {
        return;
    }
    let app = app.clone();
    let leaving = leaving.clone();
    glib::idle_add_local_once(move || {
        if let Some(conn) = app.dbus_connection() {
            let _ = conn.flush_sync(gio::Cancellable::NONE);
        }
        let err = replace_self(&args, token.as_deref());
        // Still here: the exec failed. Stay resident and say why once.
        eprintln!("convertino: could not open the ring: {err}");
        leaving.set(false);
    });
}

/// `exec`s this program with `args`, handing the activation token on in
/// the environment (GTK reads `XDG_ACTIVATION_TOKEN` at start-up). Returns
/// only on failure.
pub fn replace_self(args: &[OsString], token: Option<&str>) -> std::io::Error {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return e,
    };
    let mut cmd = Command::new(exe);
    cmd.args(args);
    match token.filter(|t| !t.is_empty()) {
        Some(t) => {
            cmd.env("XDG_ACTIVATION_TOKEN", t);
        }
        None => {
            cmd.env_remove("XDG_ACTIVATION_TOKEN");
        }
    }
    cmd.exec()
}

/// The activation token in a launch's platform data.
pub fn token_of(platform_data: Option<&glib::Variant>) -> Option<String> {
    let dict = glib::VariantDict::new(platform_data);
    ["activation-token", "desktop-startup-id"]
        .into_iter()
        .find_map(|key| dict.lookup::<String>(key).ok().flatten())
        .filter(|t| !t.is_empty())
}

/// This process's resident memory, from `/proc/self/statm`.
pub fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages.saturating_mul(4096))
}

/// Watches the full app: once every window has been hidden for
/// `IDLE_DROP`, the ring holds nothing unseen, and the process is over
/// budget, it goes light. `busy` reports a running conversion or a result
/// the person hasn't seen yet (the light app would open an empty ring).
pub struct IdleDrop {
    app: gtk::Application,
    busy: Box<dyn Fn() -> bool>,
    timer: std::cell::RefCell<Option<glib::SourceId>>,
}

impl IdleDrop {
    pub fn new(app: &gtk::Application, busy: impl Fn() -> bool + 'static) -> Rc<Self> {
        Rc::new(Self {
            app: app.clone(),
            busy: Box::new(busy),
            timer: std::cell::RefCell::default(),
        })
    }

    /// Call whenever a window is shown or hidden.
    pub fn poke(self: &Rc<Self>) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
        if self.any_visible() {
            return;
        }
        let this = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(IDLE_DROP, move || {
            let Some(this) = this.upgrade() else { return };
            this.timer.borrow_mut().take();
            this.fire();
        });
        self.timer.replace(Some(id));
    }

    fn any_visible(&self) -> bool {
        self.app.windows().iter().any(|w| w.is_visible())
    }

    fn fire(self: &Rc<Self>) {
        if self.any_visible() {
            return;
        }
        if (self.busy)() {
            // Try again later; the conversion will end on its own.
            self.poke();
            return;
        }
        if rss_bytes().is_some_and(|b| b <= BUDGET_BYTES) {
            return;
        }
        let err = replace_self(&[SERVICE_FLAG.into()], None);
        eprintln!("convertino: could not go light: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_flag_is_found() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_service(&a(&["convertino", "--gapplication-service"])));
        assert!(!is_service(&a(&["convertino", "--toggle"])));
        assert!(!is_service(&a(&["--gapplication-service"])));
    }

    #[test]
    fn rss_is_read() {
        assert!(rss_bytes().is_some_and(|b| b > 0));
    }

    #[test]
    fn token_is_read() {
        assert_eq!(token_of(None), None);
        let d = glib::VariantDict::new(None);
        d.insert("activation-token", "t");
        assert_eq!(token_of(Some(&d.end())).as_deref(), Some("t"));
    }
}
