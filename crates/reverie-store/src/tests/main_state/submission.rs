use super::{NEXT, ORIGINAL, Tree, fs};
use crate::main_state::{
    LaunchWrite, MainStatePublication, PublicationKind, SaveDecision, Submission,
};
use reverie_contracts::provider_launch::LaunchScope;
use reverie_core::provider_launch::{Denial, Publication};
use std::path::Path;

fn writer(path: &Path) -> MainStatePublication {
    let mut owner = MainStatePublication::new(path.into());
    owner.open("{}").unwrap();
    owner
}

fn checked(owner: &mut MainStatePublication) -> Submission {
    owner.stage_publication(None).unwrap();
    owner.submit("{}".into(), PublicationKind::Checked).unwrap()
}

const ATTEMPT: &str = "919f0a33-c600-4e98-94d6-1757aedbd535";
const BASE: &str = r#"{"sessions":{},"extra":"kept"}"#;
const SNAPSHOT: &str = r#"{"id":"a","mode":"shell","owner":"owner"}"#;
const SESSION: &[u16] = &[0x61]; // "a"

fn scope() -> LaunchScope {
    LaunchScope::from_json(
        r#"{"sessionId":"a","mode":"shell","owner":"owner","workingDir":"/work","transport":"local-pty"}"#,
    ).unwrap()
}

fn launch(owner: &MainStatePublication) -> (Publication, LaunchWrite) {
    let scope = scope();
    let mut operation = Publication::standalone_shell();
    operation.prepare([42; 32]).unwrap();
    let admitted = operation.admit_writer(true, true).unwrap();
    let write = owner.bind_launch(admitted, &scope, ATTEMPT).unwrap();
    (operation, write)
}

#[test]
fn an_unused_launch_restores_only_the_durable_predecessor_after_an_intervening_save() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let prior = scope().intent("919f0a33-c600-4e98-94d6-1757aedbd536", &[11; 32]);
    let original = reverie_contracts::provider_launch::state_edit::project(
        BASE,
        SESSION,
        None,
        reverie_contracts::provider_launch::state_edit::Change::Launch {
            intent: &prior,
            snapshot: SNAPSHOT,
        },
    )
    .unwrap();
    let mut owner = writer(&path);
    let (_, forged) = launch(&owner);
    owner.stage_publication(None).unwrap();
    assert!(
        owner
            .submit_launch(forged, &original, SESSION, Some(&prior), SNAPSHOT)
            .is_err()
    );
    assert!(owner.decline_checked(0.).is_none());
    assert!(!path.exists());
    let initial = owner
        .submit(original.clone(), PublicationKind::Ordinary)
        .unwrap();
    owner
        .dispatch(&path, &initial, false)
        .unwrap()
        .execute(|| true)
        .unwrap();
    owner.acknowledge(&initial).unwrap();
    let (mut operation, write) = launch(&owner);
    owner.stage_publication(None).unwrap();
    let (ticket, json) = owner
        .submit_launch(write, &original, SESSION, Some(&prior), SNAPSHOT)
        .unwrap();
    owner
        .dispatch(&path, &ticket, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    owner.acknowledge(&ticket).unwrap();
    operation.acknowledge(true).unwrap();

    let newer = json.replace("kept", "updated");
    let unrelated = owner
        .submit(newer.clone(), PublicationKind::Ordinary)
        .unwrap();
    owner
        .dispatch(&path, &unrelated, false)
        .unwrap()
        .execute(|| true)
        .unwrap();
    owner.acknowledge(&unrelated).unwrap();
    owner.stage_publication(None).unwrap();
    assert!(
        owner
            .submit_unused(&mut operation, &newer, SESSION, None)
            .is_err()
    );
    let (remove, _) = owner
        .submit_unused(&mut operation, &newer, SESSION, Some(&prior))
        .unwrap();
    assert!(operation.claim(true).is_err());
    assert!(!remove.acknowledged());
    owner
        .dispatch(&path, &remove, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(operation.acknowledged_unused());
    owner.acknowledge(&remove).unwrap();
    assert!(remove.acknowledged());
    assert!(!operation.acknowledged_unused());
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        original.replace("kept", "updated")
    );
}

#[test]
fn launch_completion_belongs_to_its_writer_and_survives_no_replay() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let mut owner = writer(&path);
    let mut other = writer(&path);
    let (mut operation, write) = launch(&owner);
    let (mut duplicate, stale) = launch(&owner);
    let (mut foreign, alien) = launch(&owner);
    let id = [u16::from(b'a')];
    other.stage_publication(None).unwrap();
    assert!(
        other
            .submit_launch(alien, BASE, &id, None, SNAPSHOT)
            .is_err()
    );
    owner.stage_publication(None).unwrap();
    let (ticket, json) = owner
        .submit_launch(write, BASE, &id, None, SNAPSHOT)
        .unwrap();
    assert!(!operation.acknowledged_unused());
    assert!(!path.exists());
    owner
        .dispatch(&path, &ticket, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(json.contains(ATTEMPT));
    assert!(json.contains(r#""extra":"kept""#));
    assert_eq!(fs::read_to_string(&path).unwrap(), json);
    assert!(other.acknowledge(&ticket).is_err());
    owner.acknowledge(&ticket).unwrap();
    assert!(owner.acknowledge(&ticket).is_err());
    owner.stage_publication(None).unwrap();
    assert!(
        owner
            .submit_launch(stale, BASE, &id, None, SNAPSHOT)
            .is_err()
    );
    for refused in [&mut foreign, &mut duplicate] {
        assert_eq!(refused.acknowledge(true), Err(Denial::WriterProof));
        assert_eq!(
            refused.reserve_unused().unwrap_err(),
            Denial::UnusedRetirement
        );
    }
    operation.acknowledge(true).unwrap();
    operation.claim(true).unwrap();
    assert!(operation.claim(true).is_err());
}

#[test]
fn a_lost_reply_or_a_refused_transfer_cannot_grant_a_provider_launch() {
    for committed in [true, false] {
        let tree = Tree::new();
        let path = tree.root.join("state.json");
        let mut owner = writer(&path);
        let (mut operation, write) = launch(&owner);
        owner.stage_publication(None).unwrap();
        let (ticket, _) = owner
            .submit_launch(write, BASE, SESSION, None, SNAPSHOT)
            .unwrap();
        let transfer = owner.dispatch(&path, &ticket, true).unwrap();
        assert_eq!(transfer.execute(|| committed).is_ok(), committed);
        assert_eq!(path.exists(), committed);
        assert_eq!(owner.reject(Some(&ticket), false).unwrap(), committed);
        assert!(owner.acknowledge(&ticket).is_err());
        assert_eq!(operation.acknowledge(true), Err(Denial::WriterProof));
        assert!(operation.claim(true).is_err());
        assert!(!operation.acknowledged_unused());
    }
}

#[test]
fn a_different_session_cannot_receive_the_admitted_intent() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let mut owner = writer(&path);
    let (mut operation, write) = launch(&owner);
    owner.stage_publication(None).unwrap();
    let other = r#"{"id":"b","mode":"shell","owner":"owner"}"#;
    assert!(
        owner
            .submit_launch(write, BASE, &[u16::from(b'b')], None, other)
            .is_err()
    );
    assert!(!path.exists());
    assert_eq!(operation.acknowledge(true), Err(Denial::WriterProof));
}

#[test]
fn a_ticket_can_transfer_once_to_the_selected_writer_mode_and_path() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    let mut first = writer(&path);
    let mut second = writer(&path);
    let ticket = checked(&mut first);
    let other = checked(&mut second);
    assert!(first.acknowledge(&ticket).is_err());
    assert!(first.dispatch(&path, &other, true).is_err());
    assert!(first.dispatch(&path, &ticket, false).is_err());
    assert!(
        first
            .dispatch(&tree.root.join("other"), &ticket, true)
            .is_err()
    );
    assert!(first.reject(Some(&other), true).is_err());
    assert!(first.reject(None, true).is_err());
    assert!(first.stage_publication(None).is_err());
    let work = first.dispatch(&path, &ticket, true).unwrap();
    assert!(first.dispatch(&path, &ticket, true).is_err());
    assert!(first.acknowledge(&ticket).is_err());
    assert!(!path.exists());
    work.execute(|| true).unwrap();
    assert!(second.acknowledge(&ticket).is_err());
    assert!(!first.confirm_boxed(&ticket).unwrap());
    assert!(!first.acknowledge(&ticket).unwrap());
    let next = checked(&mut first);
    assert!(first.acknowledge(&ticket).is_err());
    assert!(first.dispatch(&path, &ticket, true).is_err());
    first
        .dispatch(&path, &next, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(!first.acknowledge(&next).unwrap());
    assert_eq!(fs::read(path).unwrap(), b"{}");
}

#[test]
fn later_completion_cannot_lift_a_hold_or_enable_a_second_save() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    fs::write(tree.root.join("state.json.bak"), NEXT).unwrap();
    let mut owner = writer(&path);
    let ticket = owner
        .submit("{}".into(), PublicationKind::Ordinary)
        .unwrap();
    let transfer = owner.dispatch(&path, &ticket, false).unwrap();
    assert!(owner.restore_backup("{}", &Default::default()).is_err());
    assert!(owner.reject(Some(&ticket), false).unwrap());
    std::thread::spawn(move || transfer.execute(|| false))
        .join()
        .unwrap()
        .unwrap();
    assert!(owner.acknowledge(&ticket).is_err());
    assert!(owner.held());
    assert!(owner.request_save(0.).is_none());
    assert!(matches!(owner.take_save(20., false), SaveDecision::Idle));
    assert!(owner.stage_publication(None).is_err());
    assert!(
        owner
            .submit("{}".into(), PublicationKind::Ordinary)
            .is_err()
    );
    assert!(owner.restore_backup("{}", &Default::default()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"{}");
}

#[test]
fn a_rejected_guard_cannot_be_acknowledged_even_if_disk_bytes_match() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, b"{}").unwrap();
    let mut owner = writer(&path);
    owner.stage_publication(None).unwrap();
    let ticket = owner
        .submit("{}".into(), PublicationKind::BoxedAdoption)
        .unwrap();
    let transfer = owner.dispatch(&path, &ticket, true).unwrap();
    assert!(transfer.execute(|| false).is_err());
    assert!(!owner.confirm_boxed(&ticket).unwrap());
    assert!(owner.acknowledge(&ticket).is_err());
    assert!(!owner.reject(Some(&ticket), false).unwrap());
    assert!(owner.decline_checked(100.).is_none());
    let retry = checked(&mut owner);
    owner
        .dispatch(&path, &retry, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(owner.reject(Some(&retry), false).unwrap());
    assert!(owner.select_stopped_launch(SESSION, None, None).is_err());
}

#[test]
fn a_transport_cannot_be_reconciled_while_it_can_still_change_the_file() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = writer(&path);
    let proof = owner.select_stopped_launch(SESSION, None, None).unwrap();
    owner.stage_publication(Some(&proof)).unwrap();
    let (ticket, _) = owner.submit_stopped(&proof, BASE, SNAPSHOT, None).unwrap();
    let transfer = owner.dispatch(&path, &ticket, true).unwrap();
    assert!(owner.reject(Some(&ticket), true).unwrap());
    assert!(
        owner
            .select_stopped_launch(SESSION, None, Some(&proof))
            .is_err()
    );
    assert!(owner.stage_publication(Some(&proof)).is_err());
    transfer.execute(|| true).unwrap();
    assert!(
        owner
            .select_stopped_launch(SESSION, None, Some(&proof))
            .is_ok()
    );
}

#[test]
fn a_refusal_cannot_make_a_foreign_replacement_an_alternate_recovery_revision() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = writer(&path);
    let proof = owner.select_stopped_launch(SESSION, None, None).unwrap();
    owner.stage_publication(Some(&proof)).unwrap();
    let (ticket, attempted) = owner.submit_stopped(&proof, BASE, SNAPSHOT, None).unwrap();
    let transfer = owner.dispatch(&path, &ticket, true).unwrap();
    assert!(transfer.execute(|| false).is_err());
    assert!(owner.reject(Some(&ticket), true).unwrap());
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
    fs::write(&path, attempted).unwrap();
    assert!(
        owner
            .select_stopped_launch(SESSION, None, Some(&proof))
            .is_err()
    );
    fs::write(&path, ORIGINAL).unwrap();
    assert!(
        owner
            .select_stopped_launch(SESSION, None, Some(&proof))
            .is_ok()
    );
}

#[test]
fn only_the_latest_stopped_reconciliation_can_reopen_a_held_writer() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = writer(&path);
    let other = owner.select_stopped_launch(SESSION, None, None).unwrap();
    let proof = owner.select_stopped_launch(SESSION, None, None).unwrap();
    owner.stage_publication(Some(&proof)).unwrap();
    let (ticket, attempted) = owner.submit_stopped(&proof, BASE, SNAPSHOT, None).unwrap();
    owner
        .dispatch(&path, &ticket, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(owner.reject(Some(&ticket), true).unwrap());
    assert!(owner.stage_publication(Some(&other)).is_err());
    assert!(owner.select_stopped_launch(SESSION, None, None).is_err());
    assert!(
        owner
            .select_stopped_launch(SESSION, None, Some(&other))
            .is_err()
    );
    let next = owner
        .select_stopped_launch(SESSION, None, Some(&proof))
        .unwrap();
    assert!(
        owner
            .select_stopped_launch(SESSION, None, Some(&proof))
            .is_err()
    );
    assert!(owner.stage_publication(Some(&proof)).is_err());
    owner.stage_publication(Some(&next)).unwrap();
    assert!(owner.submit("{}".into(), PublicationKind::Checked).is_err());
    let (retry, _) = owner.submit_stopped(&next, BASE, SNAPSHOT, None).unwrap();
    owner
        .dispatch(&path, &retry, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(!owner.acknowledge(&retry).unwrap());
    assert!(!owner.held());
    assert!(owner.check_stopped(Some(&next)).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), attempted);
}
