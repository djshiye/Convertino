//! The keys in a portal's `trigger_description`.

/// The keys in a `trigger_description`. Portals word it differently:
/// GNOME 51 says "Press <Alt><Super>c", others give "Super+Alt+C" or a bare
/// accelerator. An accelerator inside the text wins; otherwise a leading
/// "Press" is dropped, so callers can write their own sentence around it.
pub(super) fn keys_of(description: &str) -> String {
    let d = description.trim();
    if let Some(start) = d.find('<') {
        let accel = d[start..].trim_end_matches(['.', ' ']);
        if is_accelerator(accel) {
            return accel.to_owned();
        }
    }
    d.strip_prefix("Press ").unwrap_or(d).trim().to_owned()
}

/// `<Mod>…key` with at least one modifier, checked without GTK (the light
/// resident never starts GTK).
fn is_accelerator(s: &str) -> bool {
    let mut rest = s;
    let mut mods = 0;
    while let Some(after) = rest.strip_prefix('<') {
        let Some(end) = after.find('>') else {
            return false;
        };
        let name = after.get(..end).unwrap_or_default();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return false;
        }
        mods += 1;
        rest = after.get(end + 1..).unwrap_or_default();
    }
    mods > 0 && !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
