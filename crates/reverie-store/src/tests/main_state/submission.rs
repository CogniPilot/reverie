use super::{NEXT, ORIGINAL, Tree, fs};
use crate::main_state::{MainStatePublication, PublicationKind, SaveDecision, Submission};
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
    assert!(owner.select_stopped(None, true).is_err());
}

#[test]
fn a_transport_cannot_be_reconciled_while_it_can_still_change_the_file() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = writer(&path);
    let proof = owner.select_stopped(None, true).unwrap();
    owner.stage_publication(Some(&proof)).unwrap();
    let ticket = owner
        .submit("{}".into(), PublicationKind::Stopped(proof.clone()))
        .unwrap();
    let transfer = owner.dispatch(&path, &ticket, true).unwrap();
    assert!(owner.reject(Some(&ticket), true).unwrap());
    assert!(owner.select_stopped(Some(&proof), true).is_err());
    assert!(owner.stage_publication(Some(&proof)).is_err());
    transfer.execute(|| true).unwrap();
    assert!(owner.select_stopped(Some(&proof), true).is_ok());
}

#[test]
fn a_refusal_cannot_make_a_foreign_replacement_an_alternate_recovery_revision() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = writer(&path);
    let proof = owner.select_stopped(None, true).unwrap();
    owner.stage_publication(Some(&proof)).unwrap();
    let ticket = owner
        .submit("{}".into(), PublicationKind::Stopped(proof.clone()))
        .unwrap();
    let transfer = owner.dispatch(&path, &ticket, true).unwrap();
    assert!(transfer.execute(|| false).is_err());
    assert!(owner.reject(Some(&ticket), true).unwrap());
    assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
    fs::write(&path, b"{}").unwrap();
    assert!(owner.select_stopped(Some(&proof), true).is_err());
    fs::write(&path, ORIGINAL).unwrap();
    assert!(owner.select_stopped(Some(&proof), true).is_ok());
}

#[test]
fn only_the_latest_stopped_reconciliation_can_reopen_a_held_writer() {
    let tree = Tree::new();
    let path = tree.root.join("state.json");
    fs::write(&path, ORIGINAL).unwrap();
    let mut owner = writer(&path);
    let other = owner.select_stopped(None, true).unwrap();
    let proof = owner.select_stopped(None, true).unwrap();
    owner.stage_publication(Some(&proof)).unwrap();
    let ticket = owner
        .submit("{}".into(), PublicationKind::Stopped(proof.clone()))
        .unwrap();
    owner
        .dispatch(&path, &ticket, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(owner.reject(Some(&ticket), true).unwrap());
    assert!(owner.stage_publication(Some(&other)).is_err());
    assert!(owner.select_stopped(None, true).is_err());
    assert!(owner.select_stopped(Some(&other), true).is_err());
    let next = owner.select_stopped(Some(&proof), true).unwrap();
    assert!(owner.select_stopped(Some(&proof), true).is_err());
    assert!(owner.stage_publication(Some(&proof)).is_err());
    owner.stage_publication(Some(&next)).unwrap();
    assert!(owner.submit("{}".into(), PublicationKind::Checked).is_err());
    let retry = owner
        .submit("{}".into(), PublicationKind::Stopped(next.clone()))
        .unwrap();
    owner
        .dispatch(&path, &retry, true)
        .unwrap()
        .execute(|| true)
        .unwrap();
    assert!(!owner.acknowledge(&retry).unwrap());
    assert!(!owner.held());
    assert!(owner.check_stopped(Some(&next)).is_err());
    assert_eq!(fs::read(path).unwrap(), b"{}");
}
