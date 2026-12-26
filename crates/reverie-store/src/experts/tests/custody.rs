//! The file itself: first seeding, damage, refusals and what reaches the disk.
use super::super::{audit, saved_sessions};
use super::*;

const BODY: &str = r#"{"name":"Beta","icon":"B","role":"Test writer","persona":"Writes small, focused tests.","defaults":{"mode":"claude"}}"#;
const EMPTY: &str = r#"{"version":2,"templates":[],"settings":{},"hires":[]}"#;

fn put(state: &mut State, id: &str, body: &str) -> Result<(), Refusal> {
    state
        .put_template(id, Some(&json(body)), NOW, |_| Ok(true))
        .map(|_| ())
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_missing_file_is_seeded_once_as_the_console_seeds_it() {
    let row = recorded("seed").remove(0);
    let tree = Tree::new();
    let seed = tree.0.join("seed");
    fs::create_dir(&seed).unwrap();
    let Some(Value::Object(files)) = row.get("files") else {
        panic!("the recording lists its seed files");
    };
    for (name, text) in files.entries() {
        let Value::String(text) = text else {
            panic!("a seed file is text");
        };
        fs::write(
            seed.join(String::from_utf16_lossy(name)),
            String::from_utf16_lossy(text),
        )
        .unwrap();
    }
    let first = read(&tree.0, Some(&seed), number(&row, "now")).unwrap();
    assert_eq!(Some(tree.text()), text(&row, "file"));
    assert_eq!(mode(&tree.file()), 0o600);
    assert_eq!(first.templates().len(), 4);

    // The seed is read only while there is no file: a deleted template stays deleted.
    update(&tree.0, Some(&seed), NOW, |state| {
        state.remove_template("beta")
    })
    .unwrap();
    let again = read(&tree.0, Some(&seed), NOW).unwrap();
    assert_eq!(again.templates().len(), 3);
    assert!(again.template("beta").is_none());
}

#[test]
fn a_seed_that_gives_no_template_writes_nothing() {
    let row = recorded("seed").remove(0);
    let tree = Tree::new();
    for seed in [None, Some(tree.0.join("absent"))] {
        let state = read(&tree.0, seed.as_deref(), NOW).unwrap();
        assert_eq!(Some(document(&state)), text(&row, "empty"));
        assert!(!tree.file().exists());
    }
    // The first change writes the whole state.
    update(&tree.0, None, NOW, |state| put(state, "beta", BODY)).unwrap();
    assert!(
        tree.text().starts_with(
            "{\n  \"version\": 2,\n  \"templates\": [\n    {\n      \"id\": \"beta\",\n"
        )
    );
    assert!(
        tree.text()
            .ends_with("\n  \"hires\": [],\n  \"hireRequests\": []\n}")
    );
    assert_eq!(mode(&tree.file()), 0o600);
}

#[test]
fn a_damaged_file_is_reported_and_never_overwritten() {
    for damaged in [
        "{ not json",
        "",
        r#"{"version":3,"templates":[],"settings":{},"hires":[]}"#,
    ] {
        let tree = Tree::new();
        let seed = tree.0.join("seed");
        fs::create_dir(&seed).unwrap();
        fs::write(seed.join("beta.json"), BODY).unwrap();
        tree.write("experts.json", damaged);
        assert!(matches!(
            read(&tree.0, Some(&seed), NOW),
            Err(Error::Damaged)
        ));
        let outcome = update(&tree.0, Some(&seed), NOW, |_| -> Result<(), Refusal> {
            panic!("a damaged file reached a change")
        });
        assert!(matches!(outcome, Err(Error::Damaged)));
        assert_eq!(tree.text(), damaged);
    }
}

#[test]
fn a_refused_change_leaves_the_file_as_it_was() {
    let tree = Tree::new();
    // Not as the console would write it: a refused change must not tidy the file either.
    tree.write("experts.json", EMPTY);
    let refused = update(&tree.0, None, NOW, |state| {
        put(state, "beta", BODY)?;
        state.remove_template("nobody")
    });
    assert!(matches!(refused, Err(Error::Refused(refusal)) if refusal.status == 404));
    assert_eq!(tree.text(), EMPTY);

    // A change the console's schema would refuse to write is not written.
    let unwritable = update(&tree.0, None, NOW, |state| {
        state.document.set("extra", Value::Null);
        Ok(())
    });
    assert!(matches!(unwritable, Err(Error::Unwritable)));
    assert_eq!(tree.text(), EMPTY);

    // A stored state that breaks the console's hire rules refuses every write, as it does there.
    let hire = r#"{"id":"h","templateId":"t","sessionId":"s","employeeId":"e","by":"owner","reason":"r","hiredAt":1,"status":"active","startup":{"phase":"legacy"}}"#;
    let twice =
        format!(r#"{{"version":2,"templates":[],"settings":{{}},"hires":[{hire},{hire}]}}"#);
    tree.write("experts.json", &twice);
    assert_eq!(read(&tree.0, None, NOW).unwrap().hires().len(), 2);
    let outcome = update(&tree.0, None, NOW, |state| put(state, "beta", BODY));
    assert!(matches!(outcome, Err(Error::Refused(refusal))
        if refusal.status == 409 && refusal.message == "Duplicate hire operation"));
    assert_eq!(tree.text(), twice);
}

#[test]
fn an_accepted_change_rewrites_the_whole_file_in_the_console_order() {
    let tree = Tree::new();
    let hire = r#"{"startup":{"phase":"legacy"},"status":"active","hiredAt":1765432109876.5,"reason":"r","by":"owner","employeeId":"e","sessionId":"s","templateId":"t","id":"h"}"#;
    tree.write(
        "experts.json",
        &format!(r#"{{"hires":[{hire}],"settings":{{"maxActive":3}},"templates":[],"version":2}}"#),
    );
    update(&tree.0, None, NOW, |state| put(state, "beta", BODY)).unwrap();
    let expected = r#"{
  "version": 2,
  "templates": [
    {
      "id": "beta",
      "name": "Beta",
      "icon": "B",
      "role": "Test writer",
      "persona": "Writes small, focused tests.",
      "expertise": [],
      "kind": "expert",
      "defaults": {
        "mode": "claude"
      },
      "rooms": [],
      "createdAt": 1760529600000,
      "updatedAt": 1760529600000
    }
  ],
  "settings": {
    "hireDelegates": [],
    "hireEmployeeDelegates": [],
    "maxHiresPerDay": 2,
    "maxActive": 3,
    "requireBudgetStopForDelegates": false,
    "budgetStopGraceMinutes": 10
  },
  "hires": [
    {
      "id": "h",
      "templateId": "t",
      "sessionId": "s",
      "employeeId": "e",
      "by": "owner",
      "reason": "r",
      "hiredAt": 1765432109876.5,
      "status": "active",
      "startup": {
        "phase": "legacy"
      }
    }
  ],
  "hireRequests": []
}"#;
    assert_eq!(tree.text(), expected);
    assert_eq!(mode(&tree.file()), 0o600);
    // A second read normalizes the saved template to the schema's order in memory only.
    let state = read(&tree.0, None, NOW).unwrap();
    assert!(compact(state.template("beta").unwrap()).starts_with(r#"{"name":"Beta","#));
    assert_eq!(tree.text(), expected);
}

#[test]
fn a_mode_this_office_cannot_check_is_refused_without_calling_the_file_damaged() {
    let custom = BODY.replace(r#""mode":"claude""#, r#""mode":"ours""#);
    let stored = format!(
        r#"{{"version":2,"templates":[{}],"settings":{{}},"hires":[]}}"#,
        custom.replacen('{', r#"{"id":"beta","createdAt":1,"updatedAt":1,"#, 1)
    );
    // No custom CLI is installed: the console calls the mode unknown, and so does this store.
    let tree = Tree::new();
    tree.write("experts.json", &stored);
    assert!(matches!(read(&tree.0, None, NOW), Err(Error::Damaged)));
    tree.write("experts.json", EMPTY);
    let outcome = update(&tree.0, None, NOW, |state| put(state, "beta", &custom));
    assert!(matches!(outcome, Err(Error::Refused(refusal))
        if refusal.status == 400 && refusal.message == "defaults.mode: Unknown CLI mode"));

    // The owner installed a CLI under that id. Only the console can say whether it is valid.
    tree.write("clis.json", r#"{"clis":{"ours":{"command":"ours"}}}"#);
    let outcome = update(&tree.0, None, NOW, |state| put(state, "beta", &custom));
    assert!(
        matches!(outcome, Err(Error::Refused(refusal)) if refusal.status == 400
        && refusal.message == "defaults.mode: This Office cannot check a custom CLI mode yet")
    );
    assert_eq!(tree.text(), EMPTY);
    tree.write("experts.json", &stored);
    assert!(matches!(
        read(&tree.0, None, NOW),
        Err(Error::UnqualifiedMode)
    ));
    let outcome = update(&tree.0, None, NOW, |state| put(state, "gamma", BODY));
    assert!(matches!(outcome, Err(Error::UnqualifiedMode)));
    assert_eq!(tree.text(), stored);
    // A shipped mode is known whatever the registry file holds.
    tree.write("experts.json", EMPTY);
    tree.write("clis.json", "{ not json");
    update(&tree.0, None, NOW, |state| put(state, "beta", BODY)).unwrap();
    let outcome = update(&tree.0, None, NOW, |state| put(state, "gamma", &custom));
    assert!(matches!(outcome, Err(Error::Refused(refusal))
        if refusal.message == "defaults.mode: This Office cannot check a custom CLI mode yet"));
}

#[test]
fn a_write_that_may_or_may_not_have_landed_is_reported_as_uncertain() {
    let tree = Tree::new();
    tree.write("experts.json", EMPTY);
    faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            if point == Point::DirectorySync {
                Err(StoreError::io(std::io::Error::other("owned fixture fault")))
            } else {
                Ok(())
            }
        }));
    });
    let outcome = update(&tree.0, None, NOW, |state| put(state, "beta", BODY));
    assert!(matches!(outcome, Err(Error::Store(error)) if error.is_uncertain()));
    faults::reset();
    // The next request reads the disk again, whichever way the write went.
    assert_eq!(read(&tree.0, None, NOW).unwrap().templates().len(), 1);
}

#[test]
fn the_audit_line_carries_the_console_fields_in_its_order() {
    let tree = Tree::new();
    let detail = json(r#"{"created":true,"personaSha256":"ab"}"#);
    audit(
        &tree.0,
        1_760_529_600_123,
        "owner",
        "expert_template_set",
        Some("beta"),
        Some(&detail),
    )
    .unwrap();
    audit(
        &tree.0,
        1_760_529_600_124,
        "o\"w\n",
        "expert_template_delete",
        Some("beta"),
        None,
    )
    .unwrap();
    audit(
        &tree.0,
        1_760_529_600_125,
        "owner",
        "expert_hiring_limits",
        None,
        Some(&json(r#"{"maxHiresPerDay":4,"maxActive":8}"#)),
    )
    .unwrap();
    let log = tree.0.join("admin-audit.jsonl");
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        concat!(
            r#"{"ts":1760529600123,"admin":"owner","action":"expert_template_set","target":"beta","detail":{"created":true,"personaSha256":"ab"}}"#,
            "\n",
            r#"{"ts":1760529600124,"admin":"o\"w\n","action":"expert_template_delete","target":"beta"}"#,
            "\n",
            r#"{"ts":1760529600125,"admin":"owner","action":"expert_hiring_limits","detail":{"maxHiresPerDay":4,"maxActive":8}}"#,
            "\n"
        )
    );
    assert_eq!(mode(&log), 0o600);
    let long = Value::String(vec![u16::from(b'x'); 70_000]);
    assert!(audit(&tree.0, 1, "owner", "expert_settings", None, Some(&long)).is_err());
}

#[test]
fn a_session_is_live_when_the_office_has_it_saved() {
    let tree = Tree::new();
    let id = |text: &str| text.encode_utf16().collect::<Vec<_>>();
    assert!(!saved_sessions(&tree.0).unwrap().contains(&id("s1")));
    tree.write("state.json", r#"{"sessions":{"s1":{"id":"s1"}}}"#);
    let saved = saved_sessions(&tree.0).unwrap();
    assert!(saved.contains(&id("s1")));
    assert!(!saved.contains(&id("s2")));
}

#[test]
fn a_named_session_is_one_saved_session_of_the_primary_company() {
    let tree = Tree::new();
    assert!(saved_sessions(&tree.0).unwrap().resolve("s1").is_none());
    tree.write(
        "state.json",
        r#"{"sessions":{
            "session-alpha-1":{"id":"session-alpha-1"},
            "session-alpha-2":{"id":"session-alpha-2","owner":null},
            "session-beta":{"id":"session-beta","owner":"someone"},
            "short":{"id":"short"},
            "broken-session":7
        }}"#,
    );
    let saved = saved_sessions(&tree.0).unwrap();
    let named = |hint: &str| saved.resolve(hint);
    assert_eq!(named("session-alpha-1").as_deref(), Some("session-alpha-1"));
    assert_eq!(
        named(" session-alpha-2 ").as_deref(),
        Some("session-alpha-2")
    );
    // An exact id may be short. A prefix names one session, with eight characters at least.
    assert_eq!(named("short").as_deref(), Some("short"));
    assert!(named("shor").is_none());
    assert!(named("session-alpha").is_none());
    assert!(named("session").is_none());
    // Another owner's session, a record that is no session, nothing, or too much.
    assert!(named("session-beta").is_none());
    assert!(named("session-b").is_none());
    assert!(named("broken-session").is_none());
    assert!(named("").is_none());
    assert!(named(&"s".repeat(101)).is_none());
}
