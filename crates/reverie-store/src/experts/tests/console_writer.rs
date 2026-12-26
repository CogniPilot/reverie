//! The console's hiring code beside the Office: compare-and-replace, and its verdict on custom CLIs.
use super::super::replace;
use super::*;
use crate::cli_registry::{publish_modes, qualified};
use std::os::unix::fs::PermissionsExt;
use std::thread;

const BODY: &str = r#"{"name":"Beta","icon":"B","role":"Test writer","persona":"Writes small, focused tests.","defaults":{"mode":"claude"}}"#;
const EMPTY: &str = r#"{"version":2,"templates":[],"settings":{},"hires":[]}"#;

fn put(state: &mut State, id: &str, body: &str) -> Result<(), Refusal> {
    state
        .put_template(id, Some(&json(body)), NOW, |_| Ok(true))
        .map(|_| ())
}

/// The state text with `maxActive` set, as the console's code would change its parsed copy.
fn with_max_active(text: &str, value: f64) -> String {
    let Value::Object(mut state) = json(text) else {
        panic!("the state is an object");
    };
    let Some(Value::Object(settings)) = state.get_mut("settings") else {
        panic!("the state has settings");
    };
    settings.set("maxActive", Value::Number(value));
    compact(&Value::Object(state))
}

/// A store failure that left the file as it was (the lock was busy) is tried again.
fn patiently<T>(mut attempt: impl FnMut() -> Result<T, Error>) -> T {
    for _ in 0..200 {
        match attempt() {
            Ok(value) => return value,
            Err(Error::Store(error)) if !error.is_uncertain() => thread::yield_now(),
            Err(error) => panic!("{error:?}"),
        }
    }
    panic!("the store stayed busy");
}

#[test]
fn the_console_replaces_only_the_state_it_read() {
    let tree = Tree::new();
    tree.write("experts.json", EMPTY);
    let read_text = read(&tree.0, None, NOW).unwrap().text();
    let wanted = with_max_active(&read_text, 7.0);

    // The Office saved a template after the console read: the console's stale change is not written.
    update(&tree.0, None, NOW, |state| put(state, "beta", BODY)).unwrap();
    let saved = tree.text();
    assert!(!replace(&tree.0, None, NOW, &read_text, &wanted).unwrap());
    assert_eq!(tree.text(), saved);

    // Read again and repeat the change: both changes are now in the file.
    let fresh = read(&tree.0, None, NOW).unwrap().text();
    assert!(replace(&tree.0, None, NOW, &fresh, &with_max_active(&fresh, 7.0)).unwrap());
    let state = read(&tree.0, None, NOW).unwrap();
    assert!(state.template("beta").is_some());
    assert!(compact(state.settings()).contains(r#""maxActive":7"#));
}

#[test]
fn a_replacement_the_console_schema_or_its_hire_rules_refuse_writes_nothing() {
    let tree = Tree::new();
    let hired = r#"{"version":2,"templates":[],"settings":{},"hires":[{"id":"h1","templateId":"beta","sessionId":"s1","employeeId":"e1","by":"owner","reason":"work","hiredAt":1,"status":"active","startup":{"phase":"legacy"}}]}"#;
    tree.write("experts.json", hired);
    let before = read(&tree.0, None, NOW).unwrap().text();
    for refused in ["[]", "{ not json", r#"{"version":3}"#] {
        let outcome = replace(&tree.0, None, NOW, &before, refused);
        assert!(matches!(outcome, Err(Error::Unwritable)), "{refused}");
    }
    let emptied = before.replace(r#""hires":[{"#, r#""hires":[],"gone":[{"#);
    assert!(matches!(
        replace(&tree.0, None, NOW, &before, &emptied),
        Err(Error::Unwritable)
    ));
    let Value::Object(mut state) = json(&before) else {
        panic!("the state is an object");
    };
    state.set("hires", Value::Array(Vec::new()));
    let outcome = replace(&tree.0, None, NOW, &before, &compact(&Value::Object(state)));
    assert!(matches!(outcome, Err(Error::Refused(refusal))
        if refusal.status == 409 && refusal.message == "Retained hire history cannot be removed"));
    assert_eq!(tree.text(), hired);
}

#[test]
fn the_office_and_the_console_writing_together_lose_no_change() {
    const ROUNDS: usize = 24;
    let tree = Tree::new();
    tree.write("experts.json", EMPTY);
    let root = tree.0.clone();
    let office = thread::spawn(move || {
        for index in 0..ROUNDS {
            let id = format!("office-{index}");
            patiently(|| update(&root, None, NOW, |state| put(state, &id, BODY)));
        }
    });
    let root = tree.0.clone();
    let console = thread::spawn(move || {
        let mut repeated = 0_usize;
        for index in 1..=ROUNDS {
            // Read, change the copy, replace; a state that moved in between is read again.
            while !patiently(|| {
                let read_text = read(&root, None, NOW)?.text();
                let wanted = with_max_active(&read_text, index as f64);
                replace(&root, None, NOW, &read_text, &wanted)
            }) {
                repeated += 1;
                assert!(repeated < 10_000, "the console never caught up");
            }
        }
    });
    office.join().unwrap();
    console.join().unwrap();
    let state = read(&tree.0, None, NOW).unwrap();
    assert_eq!(state.templates().len(), ROUNDS);
    for index in 0..ROUNDS {
        assert!(state.template(&format!("office-{index}")).is_some());
    }
    assert!(compact(state.settings()).contains(&format!(r#""maxActive":{ROUNDS}"#)));
}

#[test]
fn a_custom_mode_follows_the_consoles_verdict_on_the_registry_now_on_disk() {
    let custom = BODY.replace(r#""mode":"claude""#, r#""mode":"ours""#);
    let dropped = BODY.replace(r#""mode":"claude""#, r#""mode":"broken""#);
    let registry = r#"{"clis":{"ours":{"command":"ours"},"broken":{}}}"#;
    let tree = Tree::new();
    tree.write("experts.json", EMPTY);
    tree.write("clis.json", registry);
    let refusal = |body: &str| match update(&tree.0, None, NOW, |state| put(state, "beta", body)) {
        Err(Error::Refused(refusal)) => refusal.message,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        refusal(&custom),
        "defaults.mode: This Office cannot check a custom CLI mode yet"
    );

    // The console judged this very file: `ours` passed its schema and `broken` did not.
    publish_modes(&tree.0, Some(registry.as_bytes()), &["ours".to_owned()]).unwrap();
    update(&tree.0, None, NOW, |state| put(state, "beta", &custom)).unwrap();
    assert_eq!(refusal(&dropped), "defaults.mode: Unknown CLI mode");
    assert!(read(&tree.0, None, NOW).unwrap().template("beta").is_some());

    // A byte-identical file must still be private when the Office uses the verdict.
    let path = tree.0.join("clis.json");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(qualified(&tree.0), None);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(qualified(&tree.0), Some(vec!["ours".to_owned()]));

    // The registry changed since: the old verdict says nothing about the new file.
    let replacement = r#"{"clis":{"ours":{"command":"other"}}}"#;
    tree.write("clis.json", replacement);
    assert!(matches!(
        read(&tree.0, None, NOW),
        Err(Error::UnqualifiedMode)
    ));
    publish_modes(&tree.0, Some(replacement.as_bytes()), &["ours".to_owned()]).unwrap();
    assert!(publish_modes(&tree.0, Some(registry.as_bytes()), &[]).is_err());
    assert!(
        publish_modes(
            &tree.0,
            Some(replacement.as_bytes()),
            &["unknown-cli".to_owned()],
        )
        .is_err()
    );
    assert_eq!(qualified(&tree.0), Some(vec!["ours".to_owned()]));

    // A verdict on "no registry file" holds only while there is none.
    fs::remove_file(tree.0.join("clis.json")).unwrap();
    assert!(matches!(read(&tree.0, None, NOW), Err(Error::Damaged)));
    publish_modes(&tree.0, None, &[]).unwrap();
    assert!(matches!(read(&tree.0, None, NOW), Err(Error::Damaged)));
}

#[test]
fn a_verdict_that_is_not_the_consoles_shape_is_refused_or_ignored() {
    let tree = Tree::new();
    for (registry, custom) in [
        (Some(&b"abc"[..]), vec![]),
        (None, vec!["Not-An-Id".to_owned()]),
        (None, vec![String::new()]),
        (None, vec!["a".repeat(25)]),
    ] {
        assert!(publish_modes(&tree.0, registry, &custom).is_err());
    }
    assert!(!tree.0.join("cli-modes.json").exists());
    let custom = BODY.replace(r#""mode":"claude""#, r#""mode":"ours""#);
    tree.write("experts.json", EMPTY);
    tree.write("clis.json", r#"{"clis":{"ours":{}}}"#);
    tree.write(
        "cli-modes.json",
        r#"{"version":2,"registry":null,"custom":["ours"]}"#,
    );
    let outcome = update(&tree.0, None, NOW, |state| put(state, "beta", &custom));
    assert!(matches!(outcome, Err(Error::Refused(refusal))
        if refusal.message == "defaults.mode: This Office cannot check a custom CLI mode yet"));
}
