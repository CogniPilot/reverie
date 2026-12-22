use super::{Refusal, ScreenRegex};

fn user(source: &str) -> ScreenRegex {
    ScreenRegex::user(source).unwrap_or_else(|refusal| panic!("{source}: {refusal}"))
}

fn refused(source: &str) -> Refusal {
    ScreenRegex::user(source).expect_err(source)
}

#[test]
fn class_escapes_keep_their_javascript_sets() {
    assert!(!user(r"^\d$").is_match("٣"));
    assert!(user(r"^\d$").is_match("7"));
    assert!(!user(r"^\w$").is_match("é"));
    assert!(user(r"^\s$").is_match("\u{feff}"));
    assert!(!user(r"^\s$").is_match("\u{85}"));
    assert!(user(r"^\S$").is_match("\u{85}"));
    assert!(user(r"^[^\s·]+$").is_match("Build"));
    assert!(!user(r"^[^\s·]+$").is_match("a·b"));
}

#[test]
fn dot_and_boundaries_read_as_in_javascript() {
    assert!(!user("^a.b$").is_match("a\rb"));
    assert!(!user("^a.b$").is_match("a\u{2028}b"));
    assert!(user("^a.b$").is_match("a\u{85}b"));
    assert!(user(r"\bs\b").is_match("é s"));
    assert!(user(r"x\b").is_match("xé"));
}

#[test]
fn hyphens_beside_class_escapes_are_literals() {
    let pattern = user(r"^[\w-.]+$");
    assert!(pattern.is_match("a-b.c"));
    assert!(!pattern.is_match("a,b"));
    assert!(user(r"^[\w.:/@+-]+$").is_match("gpt-5.5/x@y+z"));
}

#[test]
fn braces_that_count_nothing_are_literals() {
    assert!(user("a{2}").is_match("aa"));
    assert!(user("a{,2}").is_match("a{,2}"));
    assert!(user("{x}").is_match("{x}"));
    assert!(user(r"\u00a0\x41").is_match("\u{a0}A"));
}

#[test]
fn constructs_outside_the_subset_are_refused() {
    for (source, construct) in [
        ("(?!x)y", "negative look-ahead"),
        ("x(?=y)", "look-ahead"),
        ("(?<=x)y", "look-behind"),
        ("(?<n>x)", "named group"),
        ("(?i)x", "inline flag"),
        (r"(a)\1", r"\1"),
        (r"\p{L}", r"\p"),
        (r"\u{41}", "code point"),
        ("[]", "empty class"),
        ("[a--b]", "doubled hyphen"),
    ] {
        let refusal = refused(source);
        assert!(
            refusal.to_string().contains(construct),
            "{source}: {refusal}"
        );
    }
}

#[test]
fn the_typescript_guards_bind_user_patterns() {
    assert_eq!(refused(&"a".repeat(201)), Refusal::TooLong(201));
    assert_eq!(refused("(a+)+"), Refusal::NestedQuantifier);
    assert!(ScreenRegex::shipped(&"a".repeat(201)).is_ok());
}

#[test]
fn the_first_taking_part_group_is_the_answer() {
    let pattern = user("(?:x(a)|y(b))");
    assert_eq!(pattern.groups(), 2);
    let found = pattern.first_group_at("zyb", 0).expect("match");
    assert_eq!((found.start, found.group), (1, Some("b")));
    assert_eq!(user("ab").group_or_whole("xab"), Some("ab"));
    assert_eq!(user("a(b)?").group_or_whole("a"), Some("a"));
}
