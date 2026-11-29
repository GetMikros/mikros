//! The keyboard layouts and variants that the xkb data lists in
//! `rules/base.lst` (MIKSPEC-0104.R3).

/// The file of the lists, in the xkb data of the system.
pub const LIST: &str = "/system/share/X11/xkb/rules/base.lst";

/// A keyboard layout with its variants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The name that goes into the file, such as `us`.
    pub code: String,
    /// What the list says about it, such as `English (US)`.
    pub name: String,
    /// The variants, each with the name that goes into the file and what
    /// the list says about it.
    pub variants: Vec<(String, String)>,
}

/// The layouts of the list in `text`, in the order of the list, each with its
/// variants. Lines of the other sections, and lines that do not have the form
/// of an entry, are left out.
pub fn parse(text: &str) -> Vec<Layout> {
    let mut layouts: Vec<Layout> = Vec::new();
    // Which section the lines belong to: the layouts or the variants.
    let mut section = "";
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('!') {
            section = name.trim();
            continue;
        }
        let entry = line.trim();
        let Some((code, rest)) = entry.split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        match section {
            "layout" => layouts.push(Layout {
                code: code.to_owned(),
                name: rest.to_owned(),
                variants: Vec::new(),
            }),
            "variant" => {
                // `plisi           al: Albanian (Plisi)`: the layout that
                // the variant belongs to, then what it is.
                let Some((layout, name)) = rest.split_once(": ") else {
                    continue;
                };
                if let Some(found) = layouts.iter_mut().find(|l| l.code == layout) {
                    found
                        .variants
                        .push((code.to_owned(), name.trim().to_owned()));
                }
            }
            _ => {}
        }
    }
    layouts
}

/// The layouts of `layouts` whose name or code holds `filter`, ignoring
/// case; all of them for an empty filter.
pub fn matching<'a>(layouts: &'a [Layout], filter: &str) -> Vec<&'a Layout> {
    let filter = filter.trim().to_lowercase();
    layouts
        .iter()
        .filter(|l| {
            filter.is_empty()
                || l.code.to_lowercase().contains(&filter)
                || l.name.to_lowercase().contains(&filter)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "\
! model
  pc86            Generic 86-key PC
! layout
  al              Albanian
  us              English (US)
! variant
  plisi           al: Albanian (Plisi)
  intl            us: English (US, intl., with dead keys)
  nope            xx: Lost
! option
  grp             Switching to another layout
";

    #[test]
    fn reads_the_layouts_and_gives_each_its_variants() {
        let layouts = parse(LIST);
        assert_eq!(layouts.len(), 2);
        assert_eq!(layouts[0].code, "al");
        assert_eq!(layouts[0].name, "Albanian");
        assert_eq!(
            layouts[0].variants,
            [("plisi".to_owned(), "Albanian (Plisi)".to_owned())]
        );
        assert_eq!(layouts[1].code, "us");
        assert_eq!(
            layouts[1].variants,
            [(
                "intl".to_owned(),
                "English (US, intl., with dead keys)".to_owned()
            )]
        );
    }

    #[test]
    fn leaves_out_models_options_and_variants_of_unknown_layouts() {
        let layouts = parse(LIST);
        assert!(layouts.iter().all(|l| l.code != "pc86" && l.code != "grp"));
        assert!(
            layouts
                .iter()
                .all(|l| l.variants.iter().all(|(v, _)| v != "nope"))
        );
        assert!(parse("").is_empty());
        assert!(parse("! layout\n  broken\n").is_empty());
    }

    #[test]
    fn filters_by_name_or_code_ignoring_case() {
        let layouts = parse(LIST);
        assert_eq!(matching(&layouts, "").len(), 2);
        assert_eq!(matching(&layouts, "ENGLISH")[0].code, "us");
        assert_eq!(matching(&layouts, "al")[0].code, "al");
        assert!(matching(&layouts, "zzz").is_empty());
    }
}
