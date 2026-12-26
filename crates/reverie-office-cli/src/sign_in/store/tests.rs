use super::*;
use crate::sign_in::fixture::{FIRST, SECOND, Scratch};
use std::os::unix::fs::symlink;

const OFFICE: &str = "https://office.example:443";

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn store(scratch: &Scratch) -> Store {
    Store::at(scratch.0.join("state/reverie/office-sessions"))
}

#[test]
fn sessions_are_keyed_by_the_origin_a_browser_would_use() {
    for base in [
        "https://office.example",
        "https://Office.Example:443",
        "https://office.example/company",
    ] {
        assert_eq!(key(base).unwrap(), OFFICE, "{base}");
    }
    assert_eq!(
        key("http://127.0.0.1:3000").unwrap(),
        "http://127.0.0.1:3000"
    );
    assert_eq!(key("http://localhost").unwrap(), "http://localhost:80");
    assert_eq!(key("http://[::1]:8080/x").unwrap(), "http://[::1]:8080");
    assert_ne!(key("https://office.example:8443").unwrap(), OFFICE);
    assert_ne!(key("https://other.example").unwrap(), OFFICE);
    assert!(key("office.example").is_err());

    let scratch = Scratch::create();
    let path = store(&scratch).path(OFFICE);
    assert_eq!(
        path.file_name().unwrap(),
        "https%3A%2F%2Foffice.example%3A443"
    );
    assert_eq!(path.parent(), Some(store(&scratch).directory.as_path()));
}

#[test]
fn the_state_directory_follows_xdg_and_ignores_a_relative_setting() {
    let directory = |state: Option<&str>, home: Option<&str>| {
        Store::under(state.map(OsString::from), home.map(OsString::from))
            .map(|store| store.directory)
    };
    assert_eq!(
        directory(Some("/state"), Some("/home/casey")),
        Some("/state/reverie/office-sessions".into())
    );
    for state in [None, Some(""), Some("relative/state")] {
        assert_eq!(
            directory(state, Some("/home/casey")),
            Some("/home/casey/.local/state/reverie/office-sessions".into())
        );
    }
    assert_eq!(directory(None, None), None);
    assert_eq!(directory(Some("state"), Some("home")), None);
}

#[test]
fn a_saved_session_is_private_replaceable_and_separate_for_each_origin() {
    let scratch = Scratch::create();
    let store = store(&scratch);
    assert_eq!(store.load(OFFICE), Ok(None));
    assert_eq!(store.forget(OFFICE), Ok(false));

    store.save(OFFICE, FIRST).unwrap();

    let path = store.path(OFFICE);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&store.directory), 0o700);
    assert_eq!(mode(store.directory.parent().unwrap()), 0o700);
    assert_eq!(fs::read_to_string(&path).unwrap(), format!("{FIRST}\n"));
    assert_eq!(store.load(OFFICE), Ok(Some(FIRST.to_owned())));
    assert_eq!(store.load("https://office.example:8443"), Ok(None));

    store.save("http://127.0.0.1:3000", SECOND).unwrap();
    store.save(OFFICE, SECOND).unwrap();
    assert_eq!(store.load(OFFICE), Ok(Some(SECOND.to_owned())));
    assert_eq!(mode(&path), 0o600);
    assert_eq!(fs::read_dir(&store.directory).unwrap().count(), 2);

    assert_eq!(store.forget(OFFICE), Ok(true));
    assert_eq!(store.load(OFFICE), Ok(None));
    assert_eq!(
        store.load("http://127.0.0.1:3000"),
        Ok(Some(SECOND.to_owned()))
    );
}

#[test]
fn saving_makes_a_loose_directory_private_and_refuses_one_it_cannot_own() {
    let scratch = Scratch::create();
    let store = store(&scratch);
    fs::create_dir_all(&store.directory).unwrap();
    chmod(&store.directory, 0o755);
    store.save(OFFICE, FIRST).unwrap();
    assert_eq!(mode(&store.directory), 0o700);
    assert_eq!(store.load(OFFICE), Ok(Some(FIRST.to_owned())));

    let elsewhere = scratch.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let linked = Store::at(scratch.0.join("linked"));
    symlink(&elsewhere, &linked.directory).unwrap();
    assert!(linked.save(OFFICE, FIRST).is_err());
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

    let blocked = Store::at(scratch.0.join("file/office-sessions"));
    fs::write(scratch.0.join("file"), "").unwrap();
    assert!(blocked.prepare().is_err());
}

#[test]
fn a_session_file_that_is_not_private_is_refused_and_can_still_be_deleted() {
    let scratch = Scratch::create();
    let store = store(&scratch);
    store.save(OFFICE, FIRST).unwrap();
    let path = store.path(OFFICE);

    for loose in [0o640, 0o604, 0o700] {
        chmod(&path, loose);
        assert!(store.load(OFFICE).is_err(), "{loose:o}");
    }
    chmod(&path, 0o600);
    chmod(&store.directory, 0o750);
    assert!(store.load(OFFICE).is_err());
    chmod(&store.directory, 0o700);
    assert_eq!(store.load(OFFICE), Ok(Some(FIRST.to_owned())));

    let twin = store.directory.join("twin");
    fs::hard_link(&path, &twin).unwrap();
    assert!(store.load(OFFICE).is_err());
    fs::remove_file(&twin).unwrap();

    for damaged in [
        "",
        "reverie_owner=short\n",
        &format!("{FIRST}\nX-Header: 1\n"),
    ] {
        fs::write(&path, damaged).unwrap();
        assert!(store.load(OFFICE).is_err(), "{damaged:?}");
    }

    fs::remove_file(&path).unwrap();
    let target = scratch.0.join("target");
    fs::write(&target, format!("{FIRST}\n")).unwrap();
    chmod(&target, 0o600);
    symlink(&target, &path).unwrap();
    assert!(store.load(OFFICE).is_err());
    assert_eq!(store.forget(OFFICE), Ok(true));
    assert!(target.exists());
}
