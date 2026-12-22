//! Lowercase RFC UUIDs in the installed private journal formats.
pub(crate) fn canonical_lower(text: &str) -> bool {
    uuid::Uuid::try_parse(text).is_ok_and(|id| {
        id.hyphenated().to_string() == text
            && (id.is_nil()
                || id.is_max()
                || (matches!(id.get_variant(), uuid::Variant::RFC4122)
                    && (1..=8).contains(&id.get_version_num())))
    })
}
