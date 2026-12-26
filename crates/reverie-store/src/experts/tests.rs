//! Parity with the console. The expected values in `tests/console.json` were recorded by running the
//! console's own `apps/web/src/experts.ts` under zod 4.4.3 with its three project imports replaced:
//! the shipped CLI ids for the registry, a plain rename for the state writer, and a stand-in for the
//! icon rule (the cases use icons of one and three letters only).
use super::{
    Error, Refusal, Settings, State, credential, file::changed, modes::Modes, read, update,
};
use crate::StoreError;
use crate::faults::{self, Point};
use reverie_contracts::js_json::{self, Object, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

mod changes;
mod console_writer;
mod custody;

const CONSOLE: &str = include_str!("tests/console.json");
const NOW: f64 = 1_760_529_600_000.0;
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        faults::reset();
        let root = std::env::temp_dir().join(format!(
            "reverie-experts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }

    fn file(&self) -> PathBuf {
        self.0.join("experts.json")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn text(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        faults::reset();
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn json(text: &str) -> Value {
    js_json::parse(text, 64).expect("valid JSON")
}

fn compact(value: &Value) -> String {
    let mut text = String::new();
    js_json::stringify(value, &mut text);
    text
}

/// The recorded cases of one section.
fn recorded(section: &str) -> Vec<Object> {
    let Value::Object(mut sections) = json(CONSOLE) else {
        panic!("the recording is an object");
    };
    let Some(Value::Array(rows)) = sections.remove_named(section) else {
        panic!("the recording has no {section}");
    };
    rows.into_iter()
        .map(|row| match row {
            Value::Object(row) => row,
            _ => panic!("a recorded case is an object"),
        })
        .collect()
}

fn text(row: &Object, key: &str) -> Option<String> {
    match row.get(key) {
        Some(Value::String(units)) => Some(String::from_utf16(units).expect("recorded text")),
        _ => None,
    }
}

fn number(row: &Object, key: &str) -> f64 {
    match row.get(key) {
        Some(Value::Number(number)) => *number,
        _ => panic!("recorded {key}"),
    }
}

fn refused<T>(outcome: Result<T, Refusal>, row: &Object) {
    let refusal = outcome.err().expect("the console refused this case");
    assert_eq!(f64::from(refusal.status), number(row, "status"));
    assert_eq!(Some(refusal.message), text(row, "error"));
}

fn state(text: &str) -> State {
    State::parse(text.as_bytes(), Modes::shipped()).expect("a state the console accepts")
}

fn document(state: &State) -> String {
    compact(&Value::Object(state.document.clone()))
}

#[test]
fn a_file_is_read_as_the_console_reads_it() {
    for row in recorded("load") {
        let name = text(&row, "name").unwrap();
        let read = State::parse(text(&row, "text").unwrap().as_bytes(), Modes::shipped());
        match (read, text(&row, "state")) {
            (Ok(state), Some(expected)) => assert_eq!(document(&state), expected, "{name}"),
            (Err(Error::Damaged), None) => {}
            (read, expected) => panic!("{name}: {:?} for {expected:?}", read.map(|_| ())),
        }
    }
}

#[test]
fn a_template_body_is_checked_as_the_console_checks_it() {
    let empty = State::empty(Modes::shipped());
    for row in recorded("templates") {
        let id = text(&row, "id").unwrap();
        let outcome = empty.parsed_template(&id, row.get("body"), NOW);
        match text(&row, "template") {
            Some(expected) => assert_eq!(compact(&Value::Object(outcome.unwrap())), expected),
            None => refused(outcome, &row),
        }
    }
}

#[test]
fn settings_are_checked_as_the_console_checks_them() {
    for row in recorded("settings") {
        let outcome = Settings::parse(row.get("body"));
        match text(&row, "settings") {
            Some(expected) => assert_eq!(compact(&outcome.unwrap().value()), expected),
            None => refused(outcome, &row),
        }
    }
}

#[test]
fn a_write_is_accepted_or_refused_as_the_console_decides() {
    for row in recorded("writes") {
        let name = text(&row, "name").unwrap();
        let before = state(&text(&row, "before").unwrap());
        let Value::Object(next) = json(&text(&row, "next").unwrap()) else {
            panic!("{name}: the next state is an object");
        };
        let outcome = changed(before, |state| {
            state.document = next;
            Ok(())
        });
        match (outcome, text(&row, "file")) {
            (Ok((written, ())), Some(expected)) => {
                assert_eq!(
                    String::from_utf8(written.encode()).unwrap(),
                    expected,
                    "{name}"
                );
            }
            (Err(Error::Unwritable), None) => assert_eq!(number(&row, "status"), 0.0, "{name}"),
            (Err(Error::Refused(refusal)), None) => refused::<()>(Err(refusal), &row),
            (outcome, expected) => panic!("{name}: {:?} for {expected:?}", outcome.map(|_| ())),
        }
    }
}

#[test]
fn hires_count_against_the_caps_as_the_console_counts_them() {
    for row in recorded("usage") {
        let usage = state(&text(&row, "state").unwrap()).usage(number(&row, "at"));
        assert_eq!(usage.recent as f64, number(&row, "recent"));
        assert_eq!(usage.active as f64, number(&row, "active"));
    }
}

#[test]
fn text_that_looks_like_a_credential_is_found_as_the_console_finds_it() {
    let x = |count| "x".repeat(count);
    let key = |count| "A1".repeat(count);
    let marker = ["BEGIN", "PRIVATE KEY"];
    let link = |user: &str, password: &str| format!("https{}{user}:{password}@example.com", "://");
    let cases: Vec<(String, bool)> = vec![
        ("plain text".into(), false),
        (format!("sk-{}", x(16)), true),
        (format!("sk-{}", x(15)), false),
        (format!("ask-{}", x(20)), false),
        (format!("a sk-{}", "x_-".repeat(6)), true),
        (format!("_sk-{}", x(20)), false),
        (format!("-sk-{}", x(20)), true),
        (format!("ghp_{}", key(10)), true),
        (format!("ghp_{}A", key(9)), false),
        (format!("ghp_{}", "A_".repeat(10)), false),
        (format!("github_pat_{}", "a_".repeat(10)), true),
        (format!("github_pat_{}", "a".repeat(19)), false),
        (format!("xgithub_pat_{}", "a".repeat(20)), false),
        (format!("xoxb-{}", "a1-".repeat(4)), true),
        (format!("xoxb-{}", "a".repeat(9)), false),
        (format!("xoxz-{}", "a".repeat(12)), false),
        (format!("xoxp-{}", "-".repeat(10)), true),
        (format!("xox-{}", "a".repeat(12)), false),
        (format!("AKIA{}", key(8)), true),
        (format!("AKIA{}B", key(8)), false),
        (format!("AKIA{} x", key(8)), true),
        (format!("AKIA{}-", key(8)), true),
        (format!("AKIA{}", "a1".repeat(8)), false),
        (format!("xAKIA{}", key(8)), false),
        (format!("AKIA{}A", key(7)), false),
        (marker.join(" "), true),
        (marker.join(" RSA "), true),
        (marker.join("  OPENSSH  "), true),
        (marker.join(" rsa "), false),
        (marker.join(""), false),
        (marker.join(" PRIVATE "), true),
        (marker.join(" ").to_lowercase(), false),
        (marker.join(" A1 "), false),
        ("a".repeat(40), true),
        ("a".repeat(39), false),
        (format!("{0} {0}", "a".repeat(20)), false),
        ("A_-9".repeat(10), true),
        (format!("x {} y", "b".repeat(45)), true),
        (format!("{}.", "a".repeat(39)), false),
        (link("user", "pass"), true),
        (format!("https{}user@example.com", "://"), false),
        (link("user", ""), false),
        (link("", "pass"), false),
        (link("user", "pa:ss"), true),
        (link("us/er", "pass"), false),
        (link("user", "pa ss"), false),
        (format!("https{}user:pass", "://"), false),
        (format!("x{}a:b@", "://"), true),
        (format!("{}a:b@c", "://"), true),
        (link("user", "pass\u{a0}"), false),
        (link("u\u{feff}ser", "pass"), false),
        (link("a", "b:c"), true),
        (link("a", ":b"), true),
        (format!("see http{}x.y and mail a:b@c", "://"), false),
        (String::new(), false),
        ("reviewer@example.com".into(), false),
    ];
    for (text, found) in cases {
        let units: Vec<u16> = text.encode_utf16().collect();
        assert_eq!(credential::looks_like_credential(&units), found, "{text}");
    }
    let mut unpaired: Vec<u16> = format!("https{}exa", "://").encode_utf16().collect();
    unpaired.push(0xd800);
    unpaired.extend("mple:pw@x".encode_utf16());
    assert!(credential::looks_like_credential(&unpaired));
}

#[test]
fn the_first_credential_is_named_by_its_path() {
    let secret = format!("ghp_{}", "A1".repeat(10));
    let long = "a".repeat(40);
    let find = |text: String| credential::find(&json(&text), "");
    assert_eq!(find(format!(r#""{secret}""#)), Some("value".into()));
    assert_eq!(
        find(format!(r#"["ok",{{"a":"fine","b":["x","{secret}"]}}]"#)),
        Some("[1].b[1]".into())
    );
    // Keys are visited as JavaScript visits them: an index key before the rest.
    assert_eq!(
        find(format!(r#"{{"b":"{long}","2":"{long}"}}"#)),
        Some("2".into())
    );
    assert_eq!(find(r#"{"a":5,"b":null,"c":true}"#.into()), None);
    assert_eq!(
        find(format!(r#"{{"a":{{"b":{{"c":"{secret}"}}}}}}"#)),
        Some("a.b.c".into())
    );
}
