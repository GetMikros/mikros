use crate::*;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::{format, vec};

const OWNER: &str = "system.mikros.files";

/// Reads `text`. A first-party file must place its settings, which these
/// tests are not about, so each setting of one is given a place here; the
/// placement is checked in `layout_tests`.
fn read(text: &str, first_party: bool) -> Parsed {
    let source = Source {
        owner: OWNER,
        first_party,
        registered_version: None,
        pages: None,
    };
    let text = if first_party {
        text.replace("- {key:", "- {place: p/s, key:")
    } else {
        text.to_string()
    };
    parse(text.as_bytes(), &source)
}

/// The file with `settings` as its list, which are indented by two.
fn file(settings: &str) -> String {
    format!("version: 1\nowner: {OWNER}\nschema_version: 3\nsettings:\n{settings}")
}

fn codes(parsed: &Parsed) -> Vec<&'static str> {
    parsed.problems.iter().map(|p| p.code.name()).collect()
}

fn one(setting: &str, first_party: bool) -> Parsed {
    read(&file(setting), first_party)
}

fn kind_of(parsed: &Parsed) -> Kind {
    parsed.schema.as_ref().expect("a schema").settings[0]
        .def
        .kind
        .clone()
}

#[test]
fn reads_the_settings_of_every_type() {
    let text = file(
        "  - {key: a, type: bool, default: true}\n\
         \x20 - {key: b, type: int, default: 20, min: 10, max: 30, step: 5, unit: px}\n\
         \x20 - {key: c, type: number, default: 0.5, min: 0, max: 1, step: 0.25}\n\
         \x20 - {key: d, type: string, default: hi, max_length: 4}\n\
         \x20 - {key: e, type: enum, default: x, options: {x: One, y: Two}}\n\
         \x20 - {key: f, type: multi_enum, default: [x], options: [{value: x, label: One}, {value: y, label: Two}], max_count: 2}\n\
         \x20 - {key: g, type: color, default: red, custom: true, names: [{value: red, label: Red, light: '#ff0000', dark: '#cc0000'}]}\n",
    );
    let parsed = read(&text, true);
    assert!(parsed.problems.is_empty(), "{:?}", codes(&parsed));

    let schema = parsed.schema.unwrap();
    assert_eq!(schema.settings.len(), 7);
    let keys: Vec<&str> = schema.settings.iter().map(|s| s.def.key.as_str()).collect();
    assert_eq!(keys[0], "system.mikros.files/a");
    assert_eq!(schema.settings[1].def.default, Value::Int(20));
    assert_eq!(schema.settings[1].unit.as_deref(), Some("px"));
    assert_eq!(schema.settings[2].def.default, Value::Number(0.5));
    assert_eq!(schema.settings[0].view, View::Switch);
    assert_eq!(schema.settings[4].view, View::Dropdown);
    assert_eq!(schema.schema_version, Some(3));
}

#[test]
fn a_full_key_must_start_with_the_owner() {
    let ok = one(
        "  - {key: system.mikros.files/a, type: bool, default: true}\n",
        true,
    );
    assert!(ok.problems.is_empty());

    let other = one("  - {key: other.app/a, type: bool, default: true}\n", true);
    assert_eq!(codes(&other), ["key_outside_owner_namespace"]);
    let bad = one("  - {key: Bad, type: bool, default: true}\n", true);
    assert_eq!(codes(&bad), ["invalid_key"]);
    assert!(bad.schema.is_none());
}

#[test]
fn a_key_is_declared_once() {
    let text = "  - {key: a, type: bool, default: true}\n  - {key: system.mikros.files/a, type: bool, default: false}\n";
    assert_eq!(codes(&one(text, true)), ["duplicate_key"]);
}

/// Each setting of `cases` is alone in a file and has exactly the problem
/// that goes with it.
fn each_has(cases: &[(&str, &str)]) {
    for (setting, code) in cases {
        let parsed = one(&format!("  - {{key: a, {setting}}}\n"), true);
        assert_eq!(codes(&parsed), [*code], "{setting}");
    }
}

#[test]
#[rustfmt::skip]
fn the_default_must_be_valid() {
    each_has(&[
        ("type: int, default: 50, min: 0, max: 10", "default_out_of_range"),
        ("type: int, default: 7, min: 0, max: 10, step: 5", "default_step_mismatch"),
        ("type: string, default: toolong, max_length: 3", "default_out_of_range"),
        ("type: enum, default: z, options: {x: One}", "default_not_in_options"),
        ("type: color, default: red, custom: true", "default_not_in_options"),
        ("type: int, default: hello", "invalid_type"),
        ("type: int", "missing_field"),
    ]);
}

#[test]
#[rustfmt::skip]
fn bounds_must_make_sense() {
    each_has(&[
        ("type: int, default: 3, min: 5, max: 1", "invalid_bounds"),
        ("type: int, default: 3, step: 2", "invalid_bounds"),
        ("type: int, default: 3, min: 0, step: 0", "invalid_bounds"),
        ("type: int, default: 3, min: 0, step: -1", "invalid_bounds"),
        ("type: string, default: x, max_length: 2000", "invalid_bounds"),
        ("type: multi_enum, default: [], options: {x: X}, max_count: 17", "invalid_bounds"),
    ]);

    let value = format!("type: multi_enum, default: [], options: {{{}: X}}", "v".repeat(65));
    each_has(&[(&value, "invalid_bounds")]);
}

#[test]
fn a_view_must_be_of_the_type() {
    let ok = one("  - {key: a, type: int, default: 1, view: stepper}\n", true);
    assert_eq!(ok.schema.unwrap().settings[0].view, View::Stepper);
    let bad = one(
        "  - {key: a, type: bool, default: true, view: slider}\n",
        true,
    );
    assert_eq!(codes(&bad), ["view_not_allowed"]);
}

#[test]
fn scope_and_protection() {
    let system = one(
        "  - {key: a, type: bool, default: true, scope: system}\n",
        true,
    );
    let setting = &system.schema.unwrap().settings[0];
    assert_eq!(setting.def.scope, Scope::System);
    assert_eq!(setting.def.protection, Protection::Admin);

    let conflict = one(
        "  - {key: a, type: bool, default: true, scope: system, protection: open}\n",
        true,
    );
    assert_eq!(codes(&conflict), ["protection_conflict"]);
}

#[test]
fn a_third_party_may_not_have_what_is_of_the_system() {
    for extra in [
        "scope: system",
        "protection: admin",
        "read_permission: a.b.c",
        "owner_method: {protocol: p, get: g, set: s, permission: a.b.c}",
    ] {
        let text = format!("  - {{key: a, type: bool, default: true, {extra}}}\n");
        let third = one(&text, false);
        assert!(
            codes(&third).contains(&"third_party_scope_not_allowed"),
            "{extra}"
        );
        assert!(one(&text, true).problems.is_empty(), "{extra}");
    }
}

#[test]
fn an_owner_method_makes_a_setting_owner_backed() {
    let text = "  - {key: a, type: bool, default: true, owner_method: {protocol: p, get: g, set: s, permission: a.b.c}}\n";
    let parsed = one(text, true);
    assert!(parsed.schema.unwrap().settings[0].def.owner_backed);

    let missing = one(
        "  - {key: a, type: bool, default: true, owner_method: {protocol: p, get: g}}\n",
        true,
    );
    assert_eq!(codes(&missing), ["missing_field"]);
}

#[test]
fn option_sets_stand_for_their_lists() {
    let text = "version: 1\nowner: system.mikros.files\noption_sets:\n  sizes: [{value: s, label: Small}, {value: l, label: Large}]\nsettings:\n  - {key: a, type: enum, default: s, options: {use: sizes}}\n";
    let parsed = read(text, true);
    assert!(parsed.problems.is_empty(), "{:?}", codes(&parsed));
    assert_eq!(
        kind_of(&parsed),
        Kind::Enum {
            options: Options::Listed(vec!["s".into(), "l".into()])
        }
    );

    let unknown = read(&text.replace("use: sizes", "use: nope"), true);
    assert_eq!(codes(&unknown), ["unknown_option_set"]);
}

#[test]
fn a_member_that_nothing_lists_is_a_warning() {
    let text = format!(
        "version: 1\nowner: {OWNER}\nextra: 1\nsettings:\n  - {{key: a, type: bool, default: true, colour: red}}\n  - {{key: b, type: int, default: 1, enabled_when: {{key: a, equals: true, also: 1}}}}\n"
    );
    let parsed = read(&text, true);
    let warnings: Vec<_> = parsed.problems.iter().filter(|p| p.warning).collect();
    assert_eq!(warnings.len(), 3, "{:?}", parsed.problems);
    assert!(warnings.iter().all(|p| p.code.name() == "unknown_member"));
    assert!(parsed.schema.is_some());
}

#[test]
fn an_enumeration_has_one_source_of_options() {
    let neither = one("  - {key: a, type: enum, default: x}\n", true);
    assert_eq!(codes(&neither), ["invalid_options"]);
    let both = one(
        "  - {key: a, type: enum, default: x, options: {x: X}, options_from: {kind: folder, path: /system/share/x, pattern: '*.png'}}\n",
        true,
    );
    assert_eq!(codes(&both), ["invalid_options"]);
    let other = one(
        "  - {key: a, type: bool, default: true, options: {x: X}}\n",
        true,
    );
    assert_eq!(codes(&other), ["invalid_options"]);

    let from = one(
        "  - {key: a, type: enum, default: x.png, options_from: {kind: folder, path: /system/share/x, pattern: '*.png'}}\n",
        true,
    );
    assert!(from.problems.is_empty());
    let kind = kind_of(&from);
    assert_eq!(
        kind,
        Kind::Enum {
            options: Options::Dynamic
        }
    );
}

#[test]
fn the_file_has_its_owner_and_version() {
    let source = Source {
        owner: OWNER,
        first_party: true,
        registered_version: None,
        pages: None,
    };
    let wrong_owner = parse(b"version: 1\nowner: other.app\n", &source);
    assert_eq!(codes(&wrong_owner), ["owner_mismatch"]);
    let wrong_version = parse(b"version: 2\nowner: system.mikros.files\n", &source);
    assert_eq!(codes(&wrong_version), ["owner_mismatch"]);
    let nothing = parse(b"settings: []\n", &source);
    assert_eq!(codes(&nothing), ["missing_field", "missing_field"]);
}

#[test]
fn yaml_that_is_not_allowed_or_not_yaml() {
    let source = Source {
        owner: OWNER,
        first_party: true,
        registered_version: None,
        pages: None,
    };
    assert_eq!(
        codes(&parse(b"version: &a 1\n", &source)),
        ["yaml_not_allowed"]
    );
    assert_eq!(
        codes(&parse(b"a: 1\n---\nb: 2\n", &source)),
        ["yaml_not_allowed"]
    );
    assert_eq!(codes(&parse(b"a: [1\n", &source)), ["yaml_parse_error"]);
    assert!(parse(b"a: [1\n", &source).schema.is_none());
}

#[test]
fn migration_fields_are_checked() {
    let since = one("  - {key: a, type: bool, default: true, since: 4}\n", true);
    assert_eq!(codes(&since), ["since_exceeds_schema_version"]);

    let collision = "  - {key: a, type: bool, default: true}\n  - {key: b, type: bool, default: true, renamed_from: a}\n";
    assert_eq!(codes(&one(collision, true)), ["renamed_from_collision"]);
    let fine = one(
        "  - {key: b, type: bool, default: true, renamed_from: old, since: 2}\n",
        true,
    );
    assert!(fine.problems.is_empty());

    let source = Source {
        owner: OWNER,
        first_party: true,
        registered_version: Some(5),
        pages: None,
    };
    let text = file("  - {place: p/s, key: a, type: bool, default: true}\n");
    assert_eq!(
        codes(&parse(text.as_bytes(), &source)),
        ["schema_version_decreased"]
    );
}

#[test]
fn limits_are_kept() {
    let label = "x".repeat(257);
    let long = one(
        &format!("  - {{key: a, type: bool, default: true, label: {label}}}\n"),
        true,
    );
    assert_eq!(codes(&long), ["limit_exceeded"]);
    let third = "x".repeat(161);
    let long = one(
        &format!("  - {{key: a, type: bool, default: true, label: {third}}}\n"),
        false,
    );
    assert_eq!(codes(&long), ["limit_exceeded"]);

    let many: String = (0..1025)
        .map(|i| format!("  - {{key: k{i}, type: bool, default: true}}\n"))
        .collect();
    assert_eq!(codes(&read(&file(&many), true)), ["limit_exceeded"]);
}

#[test]
fn a_condition_names_a_key_and_a_value() {
    let text = "  - {key: a, type: bool, default: true, enabled_when: {key: b, equals: true}}\n";
    let declared = format!("{text}  - {{key: b, type: bool, default: true}}\n");
    let ok = one(&declared, true);
    assert!(ok.problems.is_empty(), "{:?}", codes(&ok));
    let setting = &ok.schema.unwrap().settings[0];
    assert_eq!(
        setting.enabled_when.as_ref().unwrap().equals,
        Some(Value::Bool(true))
    );

    let unknown = one(text, true);
    assert_eq!(codes(&unknown), ["enabled_when_unknown_key"]);

    let both = one(
        "  - {key: a, type: bool, default: true, enabled_when: {key: b, equals: 1, not_equals: 2}}\n",
        true,
    );
    assert_eq!(codes(&both), ["missing_field"]);
}
