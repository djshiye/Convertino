//! Desktop portals, spoken over the session bus with GIO (no extra crates).
//!
//! - `org.freedesktop.portal.GlobalShortcuts`: the "Open Convertino" shortcut
//!   (design spec 13). Its `Activated` signal carries an XDG activation token
//!   that lets the ring map focused and on top.
//! - `org.freedesktop.portal.Background`: permission to stay resident and to
//!   start at login (design spec 12).
//!
//! Every failure (no portal, no backend, user cancelled) ends in a plain
//! `Err` or `State::Unavailable`; nothing here panics or blocks the UI.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const BACKGROUND_IFACE: &str = "org.freedesktop.portal.Background";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";

/// The shortcut ID, description and trigger offered to the portal.
const SHORTCUT_ID: &str = "open";
const SHORTCUT_DESCRIPTION: &str = "Open Convertino";
const PREFERRED_TRIGGER: &str = "<Super><Alt>c";

/// How long quick portal calls may take before we give up.
const QUICK: Duration = Duration::from_secs(8);

/// Why a portal call did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalError {
    /// No portal, no backend, or the call is not supported.
    Unavailable,
    /// The user closed the portal's dialog.
    Cancelled,
    /// Anything else.
    Failed,
}

/// What we know about the GlobalShortcuts portal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Still asking.
    Probing,
    /// Missing, unsupported or refused: use the fallback.
    Unavailable,
    /// A session is open and listening.
    Ready,
}

type Listener = Box<dyn Fn() -> glib::ControlFlow>;

struct Inner {
    state: Cell<State>,
    version: Cell<u32>,
    conn: RefCell<Option<gio::DBusConnection>>,
    session: RefCell<Option<String>>,
    trigger: RefCell<Option<String>>,
    /// An `Activated` arrived with no activation token (spec 13 fallback).
    no_token: Cell<bool>,
    started: Cell<bool>,
    subscription: RefCell<Option<gio::SignalSubscription>>,
    counter: Cell<u32>,
    listeners: RefCell<Vec<Listener>>,
}

/// The GlobalShortcuts portal client. Cheap to clone; main thread only.
#[derive(Clone)]
pub struct Shortcuts(Rc<Inner>);

thread_local! {
    static SHARED: Shortcuts = Shortcuts(Rc::new(Inner {
        state: Cell::new(State::Probing),
        version: Cell::new(0),
        conn: RefCell::default(),
        session: RefCell::default(),
        trigger: RefCell::default(),
        no_token: Cell::new(false),
        started: Cell::new(false),
        subscription: RefCell::default(),
        counter: Cell::new(0),
        listeners: RefCell::default(),
    }));
}

/// The one client for this process.
pub fn shared() -> Shortcuts {
    SHARED.with(Clone::clone)
}

impl Shortcuts {
    /// Current state of the portal.
    pub fn state(&self) -> State {
        self.0.state.get()
    }

    /// True when the portal cannot be used, or it gave no activation token:
    /// Preferences then offers "Set a shortcut in Settings".
    pub fn needs_fallback(&self) -> bool {
        self.0.state.get() == State::Unavailable || self.0.no_token.get()
    }

    /// The trigger the portal reports for the shortcut, for display.
    pub fn trigger(&self) -> Option<String> {
        self.0.trigger.borrow().clone()
    }

    /// Calls `f` whenever the state or trigger changes, until it returns
    /// `Break` (so a closure can drop itself once its widget is gone).
    pub fn connect_changed<F: Fn() -> glib::ControlFlow + 'static>(&self, f: F) {
        self.0.listeners.borrow_mut().push(Box::new(f));
    }

    fn changed(&self) {
        // Listeners may add listeners, so work on a taken copy.
        let list = std::mem::take(&mut *self.0.listeners.borrow_mut());
        let keep: Vec<Listener> = list
            .into_iter()
            .filter(|f| f() == glib::ControlFlow::Continue)
            .collect();
        self.0.listeners.borrow_mut().splice(0..0, keep);
    }

    fn set_state(&self, s: State) {
        if self.0.state.replace(s) != s {
            self.changed();
        }
    }

    /// Opens a session, listens for `Activated` and learns the bound keys.
    /// `on_activate` gets the activation token, if the portal gave one. Safe
    /// to call once; later calls do nothing.
    pub async fn start<F: Fn(Option<String>) + 'static>(&self, on_activate: F) {
        if self.0.started.replace(true) {
            return;
        }
        if self.try_start(on_activate).await.is_err() {
            self.set_state(State::Unavailable);
        }
    }

    async fn try_start<F: Fn(Option<String>) + 'static>(
        &self,
        on_activate: F,
    ) -> Result<(), PortalError> {
        let conn = gio::bus_get_future(gio::BusType::Session)
            .await
            .map_err(|_| PortalError::Unavailable)?;
        register_host_app(&conn).await;
        // The `version` property doubles as the "is the portal there" test.
        let version = with_timeout(conn.call_future(
            Some(DESKTOP),
            PORTAL_PATH,
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&(SHORTCUTS_IFACE, "version").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
        ))
        .await?
        .map_err(|_| PortalError::Unavailable)?;
        let version = version
            .try_child_value(0)
            .and_then(|v| v.as_variant())
            .and_then(|v| v.get::<u32>())
            .unwrap_or(1);
        self.0.version.set(version);
        *self.0.conn.borrow_mut() = Some(conn.clone());

        let token = self.next_token();
        let results = self
            .request(
                &conn,
                SHORTCUTS_IFACE,
                "CreateSession",
                |tok| {
                    let opts = dict(&[
                        ("handle_token", tok.to_variant()),
                        ("session_handle_token", token.to_variant()),
                    ]);
                    tuple([opts])
                },
                Some(QUICK),
            )
            .await?;
        let session = results
            .lookup::<String>("session_handle")
            .ok()
            .flatten()
            .ok_or(PortalError::Failed)?;
        *self.0.session.borrow_mut() = Some(session.clone());

        // Listen before asking anything else, so no activation is missed.
        let this = self.clone();
        let sid = session.clone();
        let sub = conn.subscribe_to_signal(
            Some(DESKTOP),
            Some(SHORTCUTS_IFACE),
            Some("Activated"),
            Some(PORTAL_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |sig| {
                let Some((session, id, token)) = parse_activated(sig.parameters) else {
                    return;
                };
                if session == sid && id == SHORTCUT_ID {
                    if token.is_none() {
                        this.0.no_token.set(true);
                        this.changed();
                    }
                    on_activate(token);
                }
            },
        );
        self.0.subscription.replace(Some(sub));

        // Learn the keys already bound, without asking the user anything.
        let listed = self
            .request(
                &conn,
                SHORTCUTS_IFACE,
                "ListShortcuts",
                |tok| session_and_opts(&session, tok),
                Some(QUICK),
            )
            .await;
        if let Ok(r) = listed {
            *self.0.trigger.borrow_mut() = parse_trigger(&r);
            if self.0.trigger.borrow().is_some() {
                crate::settings::set_shortcut_bound();
            }
        }
        // A new session starts with nothing bound. Once the user has
        // approved the shortcut, binding it again is silent on GNOME.
        if self.0.trigger.borrow().is_none() && crate::settings::shortcut_bound() {
            let again = self
                .request(
                    &conn,
                    SHORTCUTS_IFACE,
                    "BindShortcuts",
                    |tok| bind_params(&session, tok),
                    Some(QUICK),
                )
                .await;
            if let Ok(r) = again {
                *self.0.trigger.borrow_mut() = parse_trigger(&r);
            }
        }
        self.set_state(State::Ready);
        self.changed();
        Ok(())
    }

    /// Pretends the portal is there, for design-review screenshots.
    #[cfg(feature = "screenshots")]
    pub fn debug_ready(&self, trigger: &str) {
        *self.0.trigger.borrow_mut() = Some(trigger.to_owned());
        self.0.no_token.set(false);
        self.0.state.set(State::Ready);
        self.changed();
    }

    /// Waits (briefly) until the first probe is done.
    pub async fn settled(&self) {
        for _ in 0..100 {
            if self.state() != State::Probing || !self.0.started.get() {
                return;
            }
            glib::timeout_future(Duration::from_millis(50)).await;
        }
    }

    /// Asks the portal to bind the shortcut. GNOME shows its own dialog
    /// where the user accepts the suggested keys or picks others. Returns
    /// the keys bound.
    pub async fn bind(&self) -> Result<Option<String>, PortalError> {
        self.settled().await;
        let (conn, session) = self.session()?;
        let results = self
            .request(
                &conn,
                SHORTCUTS_IFACE,
                "BindShortcuts",
                |tok| bind_params(&session, tok),
                // The user may take as long as they like.
                None,
            )
            .await?;
        let trigger = parse_trigger(&results);
        if trigger.is_some() {
            crate::settings::set_shortcut_bound();
        }
        *self.0.trigger.borrow_mut() = trigger.clone();
        self.changed();
        Ok(trigger)
    }

    /// Opens the portal's own shortcut settings (portal version 2), or asks
    /// to bind again on older portals.
    pub async fn configure(
        &self,
        activation_token: Option<&str>,
    ) -> Result<Option<String>, PortalError> {
        self.settled().await;
        let (conn, session) = self.session()?;
        if self.0.version.get() < 2 {
            return self.bind().await;
        }
        let mut opts = Vec::new();
        if let Some(t) = activation_token.filter(|t| !t.is_empty()) {
            opts.push(("activation_token", t.to_variant()));
        }
        let params = tuple([object_path(&session), "".to_variant(), dict(&opts)]);
        with_timeout(conn.call_future(
            Some(DESKTOP),
            PORTAL_PATH,
            SHORTCUTS_IFACE,
            "ConfigureShortcuts",
            Some(&params),
            None,
            gio::DBusCallFlags::NONE,
            -1,
        ))
        .await?
        .map_err(|_| PortalError::Unavailable)?;
        Ok(self.trigger())
    }

    fn session(&self) -> Result<(gio::DBusConnection, String), PortalError> {
        match (
            self.0.state.get(),
            self.0.conn.borrow().clone(),
            self.0.session.borrow().clone(),
        ) {
            (State::Ready, Some(c), Some(s)) => Ok((c, s)),
            _ => Err(PortalError::Unavailable),
        }
    }

    fn next_token(&self) -> String {
        let n = self.0.counter.get() + 1;
        self.0.counter.set(n);
        format!("convertino{n}")
    }

    /// Runs a portal call that answers through a `Request` object: subscribe
    /// to its `Response` first, call, then wait. `build` gets the handle token
    /// and returns the call's parameters. Returns the `results` dictionary.
    async fn request(
        &self,
        conn: &gio::DBusConnection,
        iface: &str,
        method: &str,
        build: impl FnOnce(&str) -> glib::Variant,
        timeout: Option<Duration>,
    ) -> Result<glib::VariantDict, PortalError> {
        request(conn, &self.next_token(), iface, method, build, timeout).await
    }
}

/// The free-standing form of [`Shortcuts::request`].
async fn request(
    conn: &gio::DBusConnection,
    token: &str,
    iface: &str,
    method: &str,
    build: impl FnOnce(&str) -> glib::Variant,
    timeout: Option<Duration>,
) -> Result<glib::VariantDict, PortalError> {
    let sender = conn.unique_name().ok_or(PortalError::Failed)?;
    let path = request_path(&sender, token);
    let (tx, rx) = async_channel::bounded::<(u32, glib::Variant)>(1);
    // Dropping the subscription unsubscribes, on every exit path.
    let _sub = conn.subscribe_to_signal(
        Some(DESKTOP),
        Some(REQUEST_IFACE),
        Some("Response"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
        move |sig| {
            let params = sig.parameters;
            if let (Some(code), Some(results)) = (
                params.try_child_value(0).and_then(|v| v.get::<u32>()),
                params.try_child_value(1),
            ) {
                let _ = tx.try_send((code, results));
            }
        },
    );
    let call = conn.call_future(
        Some(DESKTOP),
        PORTAL_PATH,
        iface,
        method,
        Some(&build(token)),
        None,
        gio::DBusCallFlags::NONE,
        -1,
    );
    async {
        with_timeout_opt(call, timeout)
            .await?
            .map_err(|_| PortalError::Unavailable)?;
        let (code, results) = with_timeout_opt(rx.recv(), timeout)
            .await?
            .map_err(|_| PortalError::Failed)?;
        match code {
            0 => Ok(glib::VariantDict::new(Some(&results))),
            1 => Err(PortalError::Cancelled),
            _ => Err(PortalError::Failed),
        }
    }
    .await
}

async fn with_timeout<T>(f: impl std::future::Future<Output = T>) -> Result<T, PortalError> {
    with_timeout_opt(f, Some(QUICK)).await
}

async fn with_timeout_opt<T>(
    f: impl std::future::Future<Output = T>,
    timeout: Option<Duration>,
) -> Result<T, PortalError> {
    match timeout {
        Some(t) => glib::future_with_timeout(t, f)
            .await
            .map_err(|_| PortalError::Unavailable),
        None => Ok(f.await),
    }
}

/// Asks the Background portal to let Convertino stay resident and start at
/// login. Denial is not an error worth showing: the ring just opens cold.
pub async fn request_background() -> Result<(), PortalError> {
    let conn = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|_| PortalError::Unavailable)?;
    let results = request(
        &conn,
        "convertino_bg",
        BACKGROUND_IFACE,
        "RequestBackground",
        |tok| {
            let opts = dict(&[
                ("handle_token", tok.to_variant()),
                (
                    "reason",
                    "Open the ring instantly with your shortcut".to_variant(),
                ),
                ("autostart", true.to_variant()),
                (
                    "commandline",
                    ["convertino", "--gapplication-service"].to_variant(),
                ),
            ]);
            tuple(["".to_variant(), opts])
        },
        Some(Duration::from_secs(120)),
    )
    .await?;
    let _ = results;
    Ok(())
}

// ----- helpers (pure, tested) -------------------------------------------

/// `/org/freedesktop/portal/desktop/request/<sender>/<token>`, where the
/// sender is the unique bus name without the colon and with dots as
/// underscores.
fn request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

fn dict(entries: &[(&str, glib::Variant)]) -> glib::Variant {
    let d = glib::VariantDict::new(None);
    for (k, v) in entries {
        d.insert_value(k, v);
    }
    d.end()
}

fn tuple<const N: usize>(items: [glib::Variant; N]) -> glib::Variant {
    glib::Variant::tuple_from_iter(items)
}

fn object_path(p: &str) -> glib::Variant {
    glib::variant::ObjectPath::try_from(p.to_owned())
        .map(|o| o.to_variant())
        .unwrap_or_else(|_| "/".to_variant())
}

/// `BindShortcuts (o session, a(sa{sv}) shortcuts, s parent, a{sv} opts)`.
fn bind_params(session: &str, token: &str) -> glib::Variant {
    let shortcut: Vec<(String, HashMap<String, glib::Variant>)> = vec![(
        SHORTCUT_ID.to_owned(),
        HashMap::from([
            ("description".to_owned(), SHORTCUT_DESCRIPTION.to_variant()),
            (
                "preferred_trigger".to_owned(),
                PREFERRED_TRIGGER.to_variant(),
            ),
        ]),
    )];
    let opts = dict(&[("handle_token", token.to_variant())]);
    tuple([
        object_path(session),
        shortcut.to_variant(),
        "".to_variant(),
        opts,
    ])
}

fn session_and_opts(session: &str, token: &str) -> glib::Variant {
    let opts = dict(&[("handle_token", token.to_variant())]);
    tuple([object_path(session), opts])
}

/// Parses `Activated (o session, s id, t timestamp, a{sv} options)`.
fn parse_activated(params: &glib::Variant) -> Option<(String, String, Option<String>)> {
    let session = params.try_child_value(0)?.str()?.to_owned();
    let id = params.try_child_value(1)?.str()?.to_owned();
    let opts = glib::VariantDict::new(Some(&params.try_child_value(3)?));
    let token = opts
        .lookup::<String>("activation_token")
        .ok()
        .flatten()
        .filter(|t| !t.is_empty());
    Some((session, id, token))
}

/// The first shortcut's `trigger_description` in a `results` dictionary
/// holding `shortcuts: a(sa{sv})`.
fn parse_trigger(results: &glib::VariantDict) -> Option<String> {
    let shortcuts = results.lookup_value("shortcuts", None)?;
    for i in 0..shortcuts.n_children() {
        let entry = shortcuts.child_value(i);
        let (Some(id), Some(props)) = (entry.try_child_value(0), entry.try_child_value(1)) else {
            continue;
        };
        if id.str() != Some(SHORTCUT_ID) {
            continue;
        }
        let t = glib::VariantDict::new(Some(&props))
            .lookup::<String>("trigger_description")
            .ok()
            .flatten()
            .map(|t| keys_of(&t))
            .filter(|t| !t.is_empty());
        if t.is_some() {
            return t;
        }
    }
    None
}

/// Tells the portal who we are when not sandboxed. Portals find a Flatpak's
/// app ID themselves; a host process must register it, as its first portal
/// call, or GNOME 51 refuses GlobalShortcuts with "An app id is required".
/// GTK does this for the full app, but the light resident has no GTK.
/// "Already registered" and older portals without the registry are fine.
async fn register_host_app(conn: &gio::DBusConnection) {
    if std::path::Path::new("/.flatpak-info").exists() {
        return;
    }
    let empty: HashMap<String, glib::Variant> = HashMap::new();
    let _ = with_timeout(conn.call_future(
        Some(DESKTOP),
        PORTAL_PATH,
        "org.freedesktop.host.portal.Registry",
        "Register",
        Some(&(crate::APP_ID, empty).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
    ))
    .await;
}

#[path = "portal_keys.rs"]
mod keys;
use keys::keys_of;

#[cfg(test)]
#[path = "portal_tests.rs"]
mod tests;
