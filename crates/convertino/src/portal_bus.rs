//! The D-Bus connection the portal calls use.

use std::cell::RefCell;
use std::collections::HashMap;

use gtk::prelude::*;
use gtk::{gio, glib};

use super::{DESKTOP, PORTAL_PATH, PortalError, with_timeout};

thread_local! {
    static PORTAL_BUS: RefCell<Option<gio::DBusConnection>> = const { RefCell::new(None) };
}

/// The D-Bus connection for portal calls. Outside a sandbox the portal
/// learns our app ID only from a `Register` that is the first portal call on
/// the connection, and GTK has already asked the Settings portal on the
/// shared one. So host processes get a connection of their own, registered
/// first. Without that, GNOME 49 refuses `BindShortcuts`.
pub(super) async fn portal_bus() -> Result<gio::DBusConnection, PortalError> {
    if let Some(c) = PORTAL_BUS.with(|b| b.borrow().clone()) {
        return Ok(c);
    }
    let conn = if std::path::Path::new("/.flatpak-info").exists() {
        gio::bus_get_future(gio::BusType::Session)
            .await
            .map_err(|_| PortalError::Unavailable)?
    } else {
        let address =
            gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE)
                .map_err(|_| PortalError::Unavailable)?;
        let conn = gio::DBusConnection::for_address_future(
            &address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
        )
        .await
        .map_err(|_| PortalError::Unavailable)?;
        register_host_app(&conn).await;
        conn
    };
    PORTAL_BUS.with(|b| *b.borrow_mut() = Some(conn.clone()));
    Ok(conn)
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
