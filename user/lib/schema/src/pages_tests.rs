use crate::pages::{ids, parse};
use alloc::vec;

#[test]
fn the_file_of_the_image_without_pages_has_none() {
    assert_eq!(parse(b"# no design yet\npages: []\n"), Some(vec![]));
    assert_eq!(parse(b"other: 1\n"), Some(vec![]));
}

#[test]
fn a_page_has_the_members_of_the_file_and_its_sections() {
    let text = "pages:
  - id: display
    label: Display
    icon: monitor
    order: 2
    keywords: [screen, monitor]
    unknown_member: 7
    sections:
      - {id: layout, label: Layout, order: 1}
      - id: night
        label: Night
  - id: apps
    label: Apps
    apps_page: true
";
    let pages = parse(text.as_bytes()).unwrap();

    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].id, "display");
    assert_eq!(pages[0].icon, "monitor");
    assert_eq!(pages[0].order, Some(2));
    assert_eq!(pages[0].keywords, ["screen", "monitor"]);
    assert_eq!(pages[0].sections[0].order, Some(1));
    assert_eq!(pages[0].sections[1].order, None);
    assert!(!pages[0].apps_page);
    assert!(pages[1].apps_page);
    assert!(pages[1].sections.is_empty());
}

#[test]
fn the_ids_of_the_pages_and_their_sections_are_those_of_a_translation_file() {
    let text = "pages:\n  - {id: display, sections: [{id: layout}, {id: night}]}\n  - {id: apps}\n";
    let pages = parse(text.as_bytes()).unwrap();

    assert_eq!(
        ids(&pages),
        [
            "page:display",
            "section:display/layout",
            "section:display/night",
            "page:apps"
        ]
    );
}

#[test]
fn a_file_with_a_page_that_is_not_valid_gives_nothing() {
    for bad in [
        "pages: 5\n",
        "pages:\n  - label: No id\n",
        "pages:\n  - {id: a, order: x}\n",
        "pages:\n  - {id: a, order: -1}\n",
        "pages:\n  - {id: a, keywords: 5}\n",
        "pages:\n  - {id: a, apps_page: yes}\n",
        "pages:\n  - {id: a, sections: [{label: No id}]}\n",
        "pages: [\n",
    ] {
        assert_eq!(parse(bad.as_bytes()), None, "{bad}");
    }
}
