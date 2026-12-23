use crate::problem::Code;
use crate::{Page, check_pages, page_ids};
use alloc::vec::Vec;

const FULL: &str = "pages:
  - id: display
    label: Display
    description: How it looks
    icon: monitor
    order: 2
    keywords: [screen, monitor]
    sections:
      - {id: layout, label: Layout, order: 1}
      - {id: night, label: Night, order: 0}
  - id: apps
    label: Apps
    icon: grid
    order: 1
    keywords: []
    apps_page: true
    sections: []
";

fn codes(text: &str) -> Vec<(&'static str, bool)> {
    let found = check_pages(text.as_bytes());
    found
        .problems
        .iter()
        .map(|p| (p.code.name(), p.warning))
        .collect()
}

fn ids_of(pages: &[Page]) -> Vec<&str> {
    pages.iter().map(|p| p.id.as_str()).collect()
}

#[test]
fn the_file_without_pages_is_valid_and_has_none() {
    let found = check_pages(b"# no design yet\npages: []\n");
    assert!(found.problems.is_empty() && found.pages.is_empty());
    assert!(!found.failed());
}

#[test]
fn pages_and_sections_are_in_the_order_of_their_order_with_ties_by_the_file() {
    let found = check_pages(FULL.as_bytes());
    assert!(found.problems.is_empty(), "{:?}", found.problems);

    assert_eq!(ids_of(&found.pages), ["apps", "display"]);
    let display = &found.pages[1];
    let sections: Vec<&str> = display.sections.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(sections, ["night", "layout"]);
    assert_eq!(display.description, "How it looks");
    assert!(found.pages[0].apps_page && !display.apps_page);
    assert_eq!(found.pages[0].description, "");

    let tied = "pages:
  - {id: b, label: B, icon: i, order: 5, keywords: [], sections: []}
  - {id: a, label: A, icon: i, order: 5, keywords: [], sections: []}
  - {id: c, label: C, icon: i, order: 0, keywords: [], sections: []}
";
    assert_eq!(ids_of(&check_pages(tied.as_bytes()).pages), ["c", "b", "a"]);
}

#[test]
fn the_ids_of_the_pages_and_their_sections_are_those_of_a_translation_file() {
    let found = check_pages(FULL.as_bytes());
    assert_eq!(
        page_ids(&found.pages),
        [
            "page:apps",
            "page:display",
            "section:display/night",
            "section:display/layout"
        ]
    );
}

#[test]
fn members_that_the_file_does_not_list_are_warned_of_and_the_file_is_read() {
    let text = "other: 1
pages:
  - {id: a, label: A, icon: i, order: 0, keywords: [], sections: [{id: s, label: S, order: 0, color: red}], extra: 7}
";
    let found = check_pages(text.as_bytes());
    assert!(!found.failed());
    assert_eq!(found.pages.len(), 1);
    let kinds: Vec<(&str, bool)> = found
        .problems
        .iter()
        .map(|p| (p.code.name(), p.warning))
        .collect();
    assert_eq!(kinds.len(), 3);
    assert!(kinds.iter().all(|k| *k == ("unknown_member", true)));
}

/// A file with one page whose members are those of `members`.
fn one(members: &str) -> alloc::string::String {
    alloc::format!("pages:\n  - {{{members}}}\n")
}

const WHOLE: &str = "id: a, label: A, icon: i, order: 0, keywords: [], sections: []";

fn refused(text: &str, code: &str) {
    let found = codes(text);
    assert!(found.contains(&(code, false)), "{text}: {found:?}");
    assert!(check_pages(text.as_bytes()).pages.is_empty(), "{text}");
}

#[test]
fn a_file_that_is_not_yaml_or_not_a_map_with_pages_is_refused() {
    refused("pages: [\n", "yaml_parse_error");
    refused("pages: &x []\n", "yaml_not_allowed");
    refused("- 1\n", "invalid_type");
    refused("pages: 5\n", "invalid_type");
    refused("a: 1\na: 2\n", "invalid_type");
    refused("other: 1\n", "missing_field");
    refused("pages:\n  - 5\n", "invalid_type");
}

#[test]
fn a_required_member_of_a_page_that_is_missing_is_refused() {
    for name in ["id", "label", "icon", "order", "keywords", "sections"] {
        let members: alloc::vec::Vec<&str> =
            WHOLE.split(", ").filter(|m| !m.starts_with(name)).collect();
        refused(&one(&members.join(", ")), "missing_field");
    }
}

#[test]
fn members_of_the_wrong_type_or_outside_their_range_are_refused() {
    for wrong in [
        "order: -1",
        "order: 4294967296",
        "order: x",
        "keywords: 5",
        "sections: 5",
        "apps_page: yes",
        "description: [a]",
    ] {
        let name = wrong.split(':').next().unwrap();
        let mut members: alloc::vec::Vec<&str> =
            WHOLE.split(", ").filter(|m| !m.starts_with(name)).collect();
        members.push(wrong);
        refused(&one(&members.join(", ")), "invalid_type");
    }
}

#[test]
fn an_id_that_is_not_of_a_to_z_0_to_9_and_underscore_is_refused() {
    for id in ["A", "a/b", "a b", "a-b", "''"] {
        refused(
            &one(&WHOLE.replace("id: a,", &alloc::format!("id: {id},"))),
            "invalid_page_id",
        );
    }

    let section = |id: &str| {
        let sections = alloc::format!("sections: [{{id: {id}, label: S, order: 0}}]");
        one(&WHOLE.replace("sections: []", &sections))
    };
    refused(&section("S"), "invalid_section_id");
    refused(&section("a/b"), "invalid_section_id");
    assert!(!check_pages(section("s_1").as_bytes()).failed());

    let no_order = one(&WHOLE.replace("sections: []", "sections: [{id: s, label: S}]"));
    refused(&no_order, "missing_field");
}

#[test]
fn ids_of_pages_and_of_sections_of_one_page_are_unique() {
    let twice = "pages:
  - {id: a, label: A, icon: i, order: 0, keywords: [], sections: []}
  - {id: a, label: B, icon: i, order: 1, keywords: [], sections: []}
";
    assert!(codes(twice).contains(&("invalid_page_id", false)));

    let same = "pages:
  - id: a
    label: A
    icon: i
    order: 0
    keywords: []
    sections: [{id: s, label: S, order: 0}, {id: s, label: T, order: 1}]
";
    assert!(codes(same).contains(&("invalid_section_id", false)));

    // The same section id on two pages is fine.
    let two = "pages:
  - {id: a, label: A, icon: i, order: 0, keywords: [], sections: [{id: s, label: S, order: 0}]}
  - {id: b, label: B, icon: i, order: 1, keywords: [], sections: [{id: s, label: S, order: 0}]}
";
    assert!(!check_pages(two.as_bytes()).failed());
}

#[test]
fn only_one_page_lists_the_apps() {
    let two = "pages:
  - {id: a, label: A, icon: i, order: 0, keywords: [], sections: [], apps_page: true}
  - {id: b, label: B, icon: i, order: 1, keywords: [], sections: [], apps_page: true}
";
    assert!(codes(two).contains(&("several_apps_pages", false)));
}

#[test]
fn the_limits_of_a_text_member_and_of_the_keywords_are_checked() {
    let with = |member: &str| {
        let name = member.split(':').next().unwrap();
        let members: Vec<&str> = WHOLE.split(", ").filter(|m| !m.starts_with(name)).collect();
        one(&alloc::format!("{}, {member}", members.join(", ")))
    };
    let long = |n: usize| "x".repeat(n);

    for (name, max) in [("label", 256), ("icon", 256), ("description", 512)] {
        assert!(!check_pages(with(&alloc::format!("{name}: {}", long(max))).as_bytes()).failed());

        let over = with(&alloc::format!("{name}: {}", long(max + 1)));
        assert!(codes(&over).contains(&("limit_exceeded", false)), "{name}");
    }

    let words = |n: usize, len: usize| {
        let list: Vec<alloc::string::String> = (0..n).map(|_| long(len)).collect();
        with(&alloc::format!("keywords: [{}]", list.join(", ")))
    };
    assert!(!check_pages(words(16, 64).as_bytes()).failed());
    assert!(codes(&words(17, 1)).contains(&("limit_exceeded", false)));
    assert!(codes(&words(1, 65)).contains(&("limit_exceeded", false)));
}

#[test]
fn the_limits_of_the_ids_and_of_the_file_are_checked() {
    let id = |n: usize| {
        alloc::format!(
            "pages:\n  - {{id: {}, label: A, icon: i, order: 0, keywords: [], sections: [{{id: {}, label: S, order: 0}}]}}\n",
            "a".repeat(n),
            "b".repeat(n.min(65))
        )
    };
    assert!(!check_pages(id(64).as_bytes()).failed());
    assert!(codes(&id(65)).contains(&("invalid_section_id", false)));
}

#[test]
fn at_most_64_pages_and_512_sections_and_a_file_of_1_mib() {
    let page = |n: usize, sections: usize| {
        let list: Vec<alloc::string::String> = (0..sections)
            .map(|s| alloc::format!("{{id: s{s}, label: S, order: {s}}}"))
            .collect();
        alloc::format!(
            "  - {{id: p{n}, label: P, icon: i, order: {n}, keywords: [], sections: [{}]}}\n",
            list.join(", ")
        )
    };
    let pages = |count: usize, sections: usize| {
        let mut text = alloc::string::String::from("pages:\n");
        (0..count).for_each(|n| text.push_str(&page(n, sections)));
        text
    };

    assert!(!check_pages(pages(64, 8).as_bytes()).failed());
    assert!(codes(&pages(65, 0)).contains(&("limit_exceeded", false)));
    assert!(codes(&pages(64, 9)).contains(&("limit_exceeded", false)));

    let big = alloc::format!("pages: []\n# {}\n", "x".repeat(1 << 20));
    assert!(codes(&big).contains(&("limit_exceeded", false)));
}

#[test]
fn the_codes_have_their_names() {
    assert_eq!(Code::InvalidPageId.name(), "invalid_page_id");
    assert_eq!(Code::InvalidSectionId.name(), "invalid_section_id");
    assert_eq!(Code::SeveralAppsPages.name(), "several_apps_pages");
}
