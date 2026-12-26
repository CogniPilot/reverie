use super::{
    fixture::{BASE, FIRST, SECOND, Scratch, Script, Wire},
    *,
};
use crate::ReadError;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

const DONE: &str = r#"{"success":true,"data":{"next":"done"}}"#;
const KEY: &str = "https://office.example:443";

fn target(scratch: &Scratch) -> Target {
    Target {
        base: BASE.to_owned(),
        key: store::key(BASE).unwrap(),
        store: Store::at(scratch.0.join("office-sessions")),
    }
}

fn sign_in(target: &Target, wire: &mut Wire) -> Outcome {
    let mut console = Script::piped(&["owner", "password"]);
    login(target, &mut console, &mut |request| wire.send(request))
}

#[test]
fn a_piped_session_takes_precedence_and_only_the_host_reads_a_saved_one() {
    let unread = || -> Result<Option<String>> { panic!("the saved session was read") };
    assert_eq!(select(true, true, unread), Ok(None));
    assert_eq!(select(false, false, unread), Ok(None));
    assert_eq!(select(true, false, unread), Ok(None));
    let saved = || Ok(Some(FIRST.to_owned()));
    assert_eq!(select(false, true, saved), Ok(Some(FIRST.to_owned())));
    assert_eq!(select(false, true, || Ok(None)), Ok(None));
    assert!(select(false, true, || Err(EXPIRED)).is_err());
}

#[test]
fn login_keeps_the_session_and_logout_ends_and_deletes_it() {
    let scratch = Scratch::create();
    let target = target(&scratch);
    assert_eq!(target.key, KEY);
    let mut wire = Wire::default().reply(DONE, &[FIRST]);

    let (data, text) = sign_in(&target, &mut wire).unwrap();

    let path = target.store.path(KEY);
    assert_eq!(data, json!({"signedIn":true,"server":KEY}));
    assert!(text.starts_with("Signed in to https://office.example:443."));
    assert!(text.ends_with(&path.display().to_string()));
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(target.store.load(KEY), Ok(Some(FIRST.to_owned())));

    let mut wire = Wire::default().reply(r#"{"success":true}"#, &[]);
    let (data, text) = logout(&target, &mut |request| wire.send(request)).unwrap();
    assert_eq!(data, json!({"signedOut":true,"server":KEY}));
    assert_eq!(text, "Signed out of https://office.example:443");
    assert!(wire.sent[0].url.ends_with("/api/owner/logout"));
    assert_eq!(wire.sent[0].cookie.as_deref(), Some(FIRST));
    assert!(!path.exists());

    let mut idle = Wire::default();
    let (_, text) = logout(&target, &mut |request| idle.send(request)).unwrap();
    assert_eq!(text, "No saved session for https://office.example:443");
    assert!(idle.sent.is_empty());
}

#[test]
fn a_refused_sign_in_keeps_nothing_and_an_unusable_store_asks_nothing() {
    let scratch = Scratch::create();
    let target = target(&scratch);
    let mut wire = Wire::default().refuse(ReadError::Api(401, "Wrong credentials".into()));
    let refusal = sign_in(&target, &mut wire).unwrap_err();
    assert_eq!(refusal.message, "Wrong credentials");
    assert_eq!(target.store.load(KEY), Ok(None));

    fs::write(scratch.0.join("blocked"), "").unwrap();
    let blocked = Target {
        store: Store::at(scratch.0.join("blocked/office-sessions")),
        ..self::target(&scratch)
    };
    let mut console = Script::piped(&["owner", "password"]);
    let mut wire = Wire::default();
    let refusal = login(&blocked, &mut console, &mut |request| wire.send(request)).unwrap_err();
    assert_eq!((refusal.code, refusal.status), ("session_store", 4));
    assert!(console.asked.is_empty() && wire.sent.is_empty());
}

#[test]
fn logout_always_deletes_the_file_and_reports_an_unconfirmed_sign_out() {
    let scratch = Scratch::create();
    let target = target(&scratch);
    let path = target.store.path(KEY);

    sign_in(&target, &mut Wire::default().reply(DONE, &[FIRST])).unwrap();
    let mut down = Wire::default().refuse(ReadError::Unavailable);
    let refusal = logout(&target, &mut |request| down.send(request)).unwrap_err();
    assert!(refusal.message.starts_with(
        "The saved session was deleted, but the Office did not confirm the sign-out."
    ));
    assert_eq!(refusal.status, 4);
    assert!(!path.exists());

    sign_in(&target, &mut Wire::default().reply(DONE, &[FIRST])).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let mut unused = Wire::default();
    let (_, text) = logout(&target, &mut |request| unused.send(request)).unwrap();
    assert!(text.starts_with("Deleted the unreadable saved session"));
    assert!(unused.sent.is_empty() && !path.exists());
}

#[test]
fn signing_in_again_replaces_the_file_and_ends_the_earlier_session() {
    let scratch = Scratch::create();
    let target = target(&scratch);
    sign_in(&target, &mut Wire::default().reply(DONE, &[FIRST])).unwrap();

    let mut wire = Wire::default().reply(DONE, &[SECOND]).reply("{}", &[]);
    sign_in(&target, &mut wire).unwrap();

    assert_eq!(target.store.load(KEY), Ok(Some(SECOND.to_owned())));
    assert!(wire.sent[1].url.ends_with("/api/owner/logout"));
    assert_eq!(wire.sent[1].cookie.as_deref(), Some(FIRST));

    // The Office may return the same session, which must stay usable.
    let mut same = Wire::default().reply(DONE, &[SECOND]);
    sign_in(&target, &mut same).unwrap();
    assert_eq!(same.sent.len(), 1);
}
