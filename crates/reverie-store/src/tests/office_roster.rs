use super::Tree;
use crate::owner_account::{
    login,
    office_identity::{administration, roster, signin},
    password,
};
use reverie_contracts::js_json::{self, Value};
use serde_json::json;
use std::{fs, os::unix::fs::symlink, time::Duration};

const WAIT: Duration = Duration::from_secs(1);
const GUEST: &str = "11111111-1111-4111-8111-111111111111";

#[test]
fn office_roster_keeps_legacy_text_and_validates_access_from_the_current_record() {
    let tree = Tree::new();
    let path = tree.root.join("office-people.json");
    let raw = br#"{"version":1,"people":[{"id":"11111111-1111-4111-8111-111111111111","name":"Guest\ud800","role":"limited","rooms":["project"],"readAt":{"old\udfff":123}}]}"#;
    fs::write(&path, raw).unwrap();
    let advance = |room, at| roster::Change::Advance {
        scope: GUEST.to_owned(),
        cursor: serde_json::from_value(json!({"roomId":room,"at":at})).unwrap(),
        now: 500.,
    };
    assert_eq!(
        roster::write(&tree.root, WAIT, advance("hidden", 200), |_| panic!(
            "out of scope"
        ))
        .unwrap(),
        roster::Receipt::Refused
    );
    assert_eq!(fs::read(&path).unwrap(), raw);
    assert_eq!(
        roster::write(&tree.root, WAIT, advance("project", 900), |_| Ok(true)).unwrap(),
        roster::Receipt::Cursor(500.)
    );
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains(r#""Guest\ud800""#) && saved.contains(r#""old\udfff":123"#));
    assert_eq!(
        roster::write(&tree.root, WAIT, advance("project", 200), |_| panic!(
            "no write"
        ))
        .unwrap(),
        roster::Receipt::Cursor(500.)
    );
    let edit = || roster::Change::Edit {
        scope: GUEST.to_owned(),
        patch: serde_json::from_value(json!({"name":"  Fixture Guest  ","rooms":["next"]}))
            .unwrap(),
    };
    assert_eq!(
        roster::write(&tree.root, WAIT, edit(), |_| Ok(false)).unwrap(),
        roster::Receipt::Refused
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    assert_eq!(
        roster::write(&tree.root, WAIT, edit(), |_| Ok(true)).unwrap(),
        roster::Receipt::Saved
    );
    let edited = fs::read_to_string(&path).unwrap();
    assert!(edited.contains(r#""name":"Fixture Guest""#) && edited.contains(r#""old\udfff":123"#));
    assert_eq!(
        roster::write(&tree.root, WAIT, advance("project", 500), |_| panic!(
            "old grant"
        ))
        .unwrap(),
        roster::Receipt::Refused
    );
}

#[test]
fn office_roster_invitation_and_reset_share_installed_password_records() {
    let tree = Tree::new();
    fs::write(tree.root.join("owner-auth.policy"), b"enforce\n").unwrap();
    let request = || {
        serde_json::from_value(json!({
        "username":"Fixture-Guest","profile":{"name":"Fixture Guest","role":"limited","rooms":[]}
    })).unwrap()
    };
    let administration::Invitation::Created {
        id,
        username,
        one_time_password,
        ..
    } = administration::invite(&tree.root, WAIT, request(), 100, || true).unwrap()
    else {
        panic!("invitation was not published");
    };
    assert_eq!(username, "fixture-guest");
    let old = signin::select(&tree.root, &username).unwrap().unwrap();
    assert_eq!(old.scope, id);
    assert!(old.must_change);
    assert_password(&old, &username, &one_time_password);
    assert!(matches!(
        administration::invite(&tree.root, WAIT, request(), 200, || panic!(
            "duplicate username"
        ))
        .unwrap(),
        administration::Invitation::UsernameTaken
    ));
    assert!(matches!(
        administration::reset(&tree.root, WAIT, &id, 300, || false).unwrap(),
        administration::Reset::Changed
    ));
    assert_password(&old, &username, &one_time_password);
    let administration::Reset::Updated {
        one_time_password: next,
    } = administration::reset(&tree.root, WAIT, &id, 400, || true).unwrap()
    else {
        panic!("password reset was not published");
    };
    let new = signin::current(&tree.root, id.clone()).unwrap().unwrap();
    assert_ne!(next, one_time_password);
    assert!(new.revision != old.revision);
    assert_password(&new, &username, &next);
    let stored = fs::read_to_string(tree.root.join("office-people.json")).unwrap();
    let Ok(Value::Object(roster)) = js_json::parse(&stored, 8) else {
        panic!("published roster was unreadable");
    };
    assert!(matches!(roster.get("people"), Some(Value::Array(people)) if people.len() == 1));
    assert!(!stored.contains(&next));
}

fn assert_password(account: &signin::Candidate, username: &str, text: &str) {
    let request = login::Request::new(
        account.revision.clone(),
        username.to_owned(),
        None,
        "src:loopback".to_owned(),
        500,
    );
    let receipt = login::authenticate(&account.path, WAIT, &request, |record| {
        password::verify_installed(text.as_bytes(), record)
    })
    .unwrap();
    assert!(matches!(
        receipt,
        login::Receipt::Verified {
            restricted: true,
            remembered: false
        }
    ));
}

#[test]
fn office_roster_invitation_refuses_a_linked_people_directory() {
    let tree = Tree::new();
    let other = Tree::new();
    fs::write(tree.root.join("owner-auth.policy"), b"enforce\n").unwrap();
    symlink(&other.root, tree.root.join("people")).unwrap();
    let input = serde_json::from_value(json!({
        "username":"fixture-guest","profile":{"name":"Fixture Guest","role":"limited","rooms":[]}
    }))
    .unwrap();
    assert!(administration::invite(&tree.root, WAIT, input, 100, || true).is_err());
    assert!(!tree.root.join("office-people.json").exists());
    assert!(fs::read_dir(&other.root).unwrap().next().is_none());
}
