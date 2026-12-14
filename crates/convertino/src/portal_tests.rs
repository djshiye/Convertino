//! Tests for `portal.rs`.

use super::*;

#[test]
fn request_path_follows_the_portal_rules() {
    assert_eq!(
        request_path(":1.42", "tok"),
        "/org/freedesktop/portal/desktop/request/1_42/tok"
    );
}

fn shortcuts_results(trigger: &str, id: &str) -> glib::VariantDict {
    let props: HashMap<String, glib::Variant> =
        HashMap::from([("trigger_description".into(), trigger.to_variant())]);
    let shortcuts = vec![(id.to_owned(), props)].to_variant();
    let d = glib::VariantDict::new(None);
    d.insert_value("shortcuts", &shortcuts);
    d
}

#[test]
fn keys_are_taken_out_of_the_description() {
    assert_eq!(keys_of("Press <Alt><Super>c"), "<Alt><Super>c");
    assert_eq!(keys_of("<Super><Alt>c"), "<Super><Alt>c");
    assert_eq!(keys_of("Super+Alt+C"), "Super+Alt+C");
    assert_eq!(keys_of("Press Super+Alt+C"), "Super+Alt+C");
    assert_eq!(keys_of("Press <Alt> then c"), "<Alt> then c");
    let r = shortcuts_results("Press <Alt><Super>c", "open");
    assert_eq!(parse_trigger(&r).as_deref(), Some("<Alt><Super>c"));
}

#[test]
fn trigger_is_read_from_the_bind_result() {
    let r = shortcuts_results("Super+Alt+C", "open");
    assert_eq!(parse_trigger(&r).as_deref(), Some("Super+Alt+C"));
    assert_eq!(parse_trigger(&shortcuts_results("X", "other")), None);
    assert_eq!(parse_trigger(&shortcuts_results("", "open")), None);
    assert_eq!(parse_trigger(&glib::VariantDict::new(None)), None);
}

#[test]
fn activated_gives_the_token() {
    let opts = dict(&[("activation_token", "tok-123".to_variant())]);
    let p = tuple([
        object_path("/s/1"),
        "open".to_variant(),
        5u64.to_variant(),
        opts,
    ]);
    assert_eq!(
        parse_activated(&p),
        Some(("/s/1".into(), "open".into(), Some("tok-123".into())))
    );
    let p = tuple([
        object_path("/s/1"),
        "open".to_variant(),
        5u64.to_variant(),
        dict(&[]),
    ]);
    assert_eq!(
        parse_activated(&p),
        Some(("/s/1".into(), "open".into(), None))
    );
    assert_eq!(parse_activated(&"junk".to_variant()), None);
}
