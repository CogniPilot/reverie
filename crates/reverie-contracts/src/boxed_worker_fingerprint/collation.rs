//! Reproduce the installed Office's historical mount sort in Rust.
use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
use icu_locale_core::{Locale, locale, subtags::variant};
use std::sync::OnceLock;

const DEFAULT: Locale = locale!("en-US");

pub(super) fn office() -> Option<&'static CollatorBorrowed<'static>> {
    static COLLATION: OnceLock<Option<CollatorBorrowed<'static>>> = OnceLock::new();
    COLLATION
        .get_or_init(|| collator(selected_locale(|name| std::env::var(name).ok())))
        .as_ref()
}

fn selected_locale(read: impl Fn(&str) -> Option<String>) -> Locale {
    let selected = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(read)
        .find(|locale| !locale.is_empty());
    selected.as_deref().map_or(DEFAULT, parse_locale)
}

fn parse_locale(raw: &str) -> Locale {
    let (raw, modifier) = raw.split_once('@').unwrap_or((raw, ""));
    let base = raw.split_once('.').map_or(raw, |(base, _)| base);
    if matches!(base, "" | "C" | "POSIX") {
        return DEFAULT;
    }
    let base = base.replace('_', "-");
    let mut selected: Locale = if !modifier.is_empty()
        && let Ok(with_variant) = format!("{base}-{modifier}").parse()
    {
        with_variant
    } else {
        base.parse().unwrap_or(DEFAULT)
    };
    // The former Office's default Intl.Collator discarded the POSIX collation
    // variant while retaining its language and region.
    selected.id.variants.remove(&variant!("posix"));
    selected
}

pub(super) fn collator(locale: Locale) -> Option<CollatorBorrowed<'static>> {
    Collator::try_new(locale.into(), CollatorOptions::default()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_locale_matches_the_installed_office_precedence() {
        for (environment, expected) in [
            ([("", ""), ("", ""), ("", "")], locale!("en-US")),
            ([("LANG", "C.UTF-8"), ("", ""), ("", "")], locale!("en-US")),
            (
                [("LANG", "en_US_POSIX.UTF-8"), ("", ""), ("", "")],
                locale!("en-US"),
            ),
            (
                [("LANG", "fr_FR.UTF-8@POSIX"), ("", ""), ("", "")],
                locale!("fr-FR"),
            ),
            (
                [
                    ("LC_ALL", ""),
                    ("LC_MESSAGES", "sv_SE.UTF-8"),
                    ("LANG", "en_US.UTF-8"),
                ],
                locale!("sv-SE"),
            ),
            (
                [
                    ("LC_ALL", "tr_TR.UTF-8"),
                    ("LC_MESSAGES", "de_DE.UTF-8"),
                    ("LANG", "sv_SE.UTF-8"),
                ],
                locale!("tr-TR"),
            ),
            (
                [
                    ("LC_COLLATE", "sv_SE.UTF-8"),
                    ("LC_CTYPE", "sv_SE.UTF-8"),
                    ("LANG", "en_US.UTF-8"),
                ],
                locale!("en-US"),
            ),
            (
                [
                    ("LANG", "de_DE.UTF-8@collation=phonebook"),
                    ("", ""),
                    ("", ""),
                ],
                locale!("de-DE"),
            ),
            (
                [("LANG", "sr_RS.UTF-8@latin"), ("", ""), ("", "")],
                locale!("sr-RS-latin"),
            ),
        ] {
            let actual = selected_locale(|name| {
                environment
                    .iter()
                    .find(|(key, _)| key == &name)
                    .map(|(_, value)| (*value).to_owned())
            });
            assert_eq!(actual, expected, "{environment:?}");
        }
    }

    #[test]
    fn accented_paths_follow_the_installed_locale() {
        for (locale, expected) in [
            (
                locale!("en-US"),
                ["/work/A", "/work/ä", "/work/a_z", "/work/a-z", "/work/z"],
            ),
            (
                locale!("sv-SE"),
                ["/work/A", "/work/a_z", "/work/a-z", "/work/z", "/work/ä"],
            ),
        ] {
            let collator = collator(locale).unwrap();
            let mut paths = ["/work/a-z", "/work/a_z", "/work/A", "/work/ä", "/work/z"];
            paths.sort_by(|left, right| {
                let left: Vec<_> = left.encode_utf16().collect();
                let right: Vec<_> = right.encode_utf16().collect();
                collator.compare_utf16(&left, &right)
            });
            assert_eq!(paths, expected);
        }
    }
}
