use super::{Tree, inject, injected};
use crate::{
    faults::{self, Point},
    mux_metadata::{SavedMuxSessions, publish},
    private_fs::CloseRole,
};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

const INITIAL: &[u8] = br#"[{"sessionId":"a","muxName":"reverie-a","pid":10}]"#;
const UPDATED: &[u8] = br#"[{"sessionId":"a","muxName":"reverie-a","pid":11}]"#;

#[test]
fn publishes_legacy_observations_as_private_valid_snapshots() {
    let tree = Tree::new();
    let file = tree.root.join("mux-sessions.json");
    fs::write(&file, INITIAL).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(publish(&tree.root, b"[null]", || true).is_err());
    assert_eq!(fs::read(&file).unwrap(), INITIAL);
    publish(&tree.root, UPDATED, || true).unwrap();
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let saved = SavedMuxSessions::read(&tree.root).unwrap();
    assert_eq!(saved.pane_binding("a").unwrap().pid, 11);
}

#[test]
fn revoked_repair_keeps_the_original_observation_after_staging() {
    use std::cell::Cell;
    let tree = Tree::new();
    publish(&tree.root, INITIAL, || true).unwrap();
    let calls = Cell::new(0);
    let problem = publish(&tree.root, UPDATED, || {
        calls.set(calls.get() + 1);
        calls.get() == 1
    })
    .unwrap_err();
    assert_eq!(calls.get(), 2);
    assert_eq!(problem.code(), "STORE_CHANGED");
    assert!(!problem.is_uncertain());
    assert_eq!(
        fs::read(tree.root.join("mux-sessions.json")).unwrap(),
        INITIAL
    );
    assert!(temporaries(&tree).is_empty());
}

#[test]
fn another_writer_cannot_replace_a_staged_observation() {
    use std::cell::Cell;
    let tree = Tree::new();
    publish(&tree.root, INITIAL, || true).unwrap();
    let staged = Cell::new(false);
    publish(&tree.root, UPDATED, || {
        if staged.replace(true) {
            let competing = publish(&tree.root, INITIAL, || true).unwrap_err();
            assert_eq!(competing.code(), "STORE_LOCK_BUSY");
            assert!(!competing.is_uncertain());
        }
        true
    })
    .unwrap();
    assert_eq!(
        fs::read(tree.root.join("mux-sessions.json")).unwrap(),
        UPDATED
    );
}

#[test]
fn reports_io_failures_at_the_native_publication_boundaries() {
    for (point, bytes, uncertain) in [
        (Point::FileSync, INITIAL, false),
        (Point::DirectorySync, UPDATED, true),
        (Point::AfterRename, UPDATED, true),
        (Point::BeforeRename, INITIAL, true),
    ] {
        let tree = Tree::new();
        publish(&tree.root, INITIAL, || true).unwrap();
        inject(move |actual, _| {
            if actual == point {
                Err(injected())
            } else {
                Ok(())
            }
        });
        let error = publish(&tree.root, UPDATED, || true).unwrap_err();
        faults::reset();
        assert_eq!(error.is_uncertain(), uncertain, "{point:?}");
        assert_eq!(
            fs::read(tree.root.join("mux-sessions.json")).unwrap(),
            bytes,
            "{point:?}"
        );
        assert!(temporaries(&tree).is_empty());
    }
}

#[test]
fn consumed_close_and_write_failures_preserve_publication_evidence() {
    assert_descriptor_boundary(Some(CloseRole::Temporary), false, INITIAL);
    assert_descriptor_boundary(Some(CloseRole::Store), false, UPDATED);
    assert_descriptor_boundary(None, true, INITIAL);
}

fn assert_descriptor_boundary(close: Option<CloseRole>, fail_write: bool, expected: &[u8]) {
    let tree = Tree::new();
    publish(&tree.root, INITIAL, || true).unwrap();
    faults::STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.close = close;
        state.fail_write = fail_write;
    });
    let problem = publish(&tree.root, UPDATED, || true).unwrap_err();
    assert!(faults::STATE.with(|state| state.borrow().close.is_none()));
    faults::reset();
    assert_eq!(problem.has_unconfirmed_close(), close.is_some());
    assert_eq!(problem.is_uncertain(), expected == UPDATED);
    assert_eq!(
        fs::read(tree.root.join("mux-sessions.json")).unwrap(),
        expected
    );
}

fn temporaries(tree: &Tree) -> Vec<fs::DirEntry> {
    fs::read_dir(&tree.root)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".mux-sessions-")
        })
        .collect()
}

#[test]
fn restore_keeps_order_utf16_and_original_bytes() {
    let tree = Tree::new();
    let file = tree.root.join("mux-sessions.json");
    let original = r#"[
      {"sessionId":"restored-a","muxName":"reverie-a","discovered":true},
      {"sessionId":"z","muxName":"reverie-z","name":"lone \ud800"},
      {"sessionId":"a","muxName":"reverie-a","tmuxSocket":"obsolete","docker":{"continuation":true}},
      {"sessionId":"duplicate","muxName":"reverie-a"},
      {"sessionId":"restored-b","muxName":"reverie-b","discovered":true}
    ]"#;
    fs::write(&file, original).unwrap();
    let restored = SavedMuxSessions::read(&tree.root).unwrap();
    assert_eq!(restored.duplicate_count(), 2);
    assert_eq!(
        restored.into_json(),
        concat!(
            r#"[{"sessionId":"z","muxName":"reverie-z","name":"lone \ud800"},"#,
            r#"{"sessionId":"a","muxName":"reverie-a","docker":{"continuation":true}},"#,
            r#"{"sessionId":"restored-b","muxName":"reverie-b","discovered":true}]"#
        )
    );
    assert_eq!(fs::read_to_string(file).unwrap(), original);
}

#[test]
fn missing_metadata_is_empty_and_invalid_or_redirected_metadata_is_refused() {
    let tree = Tree::new();
    let file = tree.root.join("mux-sessions.json");
    assert_eq!(
        SavedMuxSessions::read(&tree.root).unwrap().into_json(),
        "[]"
    );
    fs::write(&file, "[null]").unwrap();
    assert!(SavedMuxSessions::read(&tree.root).is_err());
    fs::write(&file, r#"[{"sessionId":"a","pid":"not numeric"}]"#).unwrap();
    assert!(SavedMuxSessions::read(&tree.root).is_err());
    fs::write(&file, "[]").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o622)).unwrap();
    assert!(SavedMuxSessions::read(&tree.root).is_err());
    fs::remove_file(&file).unwrap();
    let other = tree.root.join("other.json");
    fs::write(&other, "[]").unwrap();
    symlink(&other, &file).unwrap();
    assert!(SavedMuxSessions::read(&tree.root).is_err());
    assert!(publish(&tree.root, INITIAL, || true).is_err());
    assert_eq!(fs::read(&other).unwrap(), b"[]");
}

#[test]
fn a_saved_read_binding_requires_unambiguous_published_metadata() {
    let tree = Tree::new();
    let file = tree.root.join("mux-sessions.json");
    fs::write(
        &file,
        r#"[
          {"sessionId":"restored-a","muxName":"reverie-a","pid":4,"discovered":true},
          {"sessionId":"real-a","muxName":"reverie-a","pid":5,"owner":"owner"},
          {"sessionId":"conflict-a","muxName":"reverie-b","pid":6},
          {"sessionId":"conflict-b","muxName":"reverie-b","pid":7},
          {"sessionId":"id-collision","muxName":"reverie-c","pid":8},
          {"sessionId":"id-collision","muxName":"reverie-d","pid":9},
          {"sessionId":"lost","muxName":"reverie-e","pid":0},
          {"sessionId":"discovered","muxName":"reverie-f","pid":10,"discovered":true}
        ]"#,
    )
    .unwrap();
    let saved = SavedMuxSessions::read(&tree.root).unwrap();
    let pane = saved.pane_binding("real-a").unwrap();
    assert_eq!(pane.pid, 5);
    assert_eq!(pane.mux_name, "reverie-a");
    for id in [
        "restored-a",
        "conflict-a",
        "conflict-b",
        "id-collision",
        "lost",
        "discovered",
    ] {
        assert!(saved.pane_binding(id).is_none(), "{id}");
    }
}
