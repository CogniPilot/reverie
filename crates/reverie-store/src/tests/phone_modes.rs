use super::{Point, StoreError, Tree, faults, fs};
use crate::phone_modes::{Mode, PhoneModes, Status, effective};
use reverie_core::chat_delivery::AlertMode;

const NOW: f64 = 1_000_000.;
const LEASES: &str = "employee-alert-modes.json";
const PREFERENCES: &str = "employee-alert-preferences.json";

fn modes(tree: &Tree) -> PhoneModes {
    let mut modes = PhoneModes::new(Some(tree.root.clone()));
    modes.reload(NOW).unwrap();
    modes
}

fn prepare(tree: &Tree) -> PhoneModes {
    let mut modes = modes(tree);
    modes.prefer("a", Mode::Vibrate, NOW).unwrap();
    modes.set("a", Mode::Ring, 1000., NOW).unwrap();
    modes
}

fn refuse_rename(at: usize) {
    let mut renames = 0;
    faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(move |point, _| {
            if point != Point::BeforeRename {
                return Ok(());
            }
            renames += 1;
            if renames == at {
                return Err(StoreError::io(std::io::Error::other(
                    "fixture refuses rename",
                )));
            }
            Ok(())
        }));
    });
}

#[test]
fn refusal_before_preference_publication_leaves_both_documents_alone() {
    let tree = Tree::new();
    let mut writer = prepare(&tree);
    let bytes = [LEASES, PREFERENCES].map(|name| fs::read(tree.root.join(name)).unwrap());
    refuse_rename(1);
    let result = writer.prefer("a", Mode::Silent, NOW);
    faults::reset();
    assert!(result.is_err());
    assert_eq!(
        [LEASES, PREFERENCES].map(|name| fs::read(tree.root.join(name)).unwrap()),
        bytes
    );
    assert!(matches!(
        modes(&tree).status("a", NOW, Mode::Vibrate),
        Status::Lease {
            mode: Mode::Ring,
            then: Mode::Vibrate,
            ..
        }
    ));
}

#[test]
fn cleanup_failure_keeps_superseded_lease_inert_for_both_readers() {
    let tree = Tree::new();
    let mut writer = prepare(&tree);
    let original = fs::read(tree.root.join(LEASES)).unwrap();
    refuse_rename(2);
    let committed = writer.prefer("a", Mode::Silent, NOW);
    faults::reset();
    committed.unwrap();
    assert_eq!(fs::read(tree.root.join(LEASES)).unwrap(), original);
    assert!(matches!(
        writer.status("a", NOW, Mode::Vibrate),
        Status::Preference { mode: Mode::Silent }
    ));
    assert!(matches!(
        effective(&tree.root, "a", NOW as i64).unwrap(),
        AlertMode::Silent
    ));
    writer.prefer("a", Mode::Vibrate, NOW).unwrap();
    assert!(matches!(
        modes(&tree).status("a", NOW, Mode::Ring),
        Status::Preference {
            mode: Mode::Vibrate
        }
    ));
}

#[test]
fn writes_merge_the_current_files_across_two_handles() {
    let tree = Tree::new();
    let mut first = modes(&tree);
    let mut second = modes(&tree);
    first.prefer("a", Mode::Silent, NOW).unwrap();
    second.set("b", Mode::Ring, 1000., NOW).unwrap();
    first.set("a", Mode::Ring, 1000., NOW).unwrap();
    second.prefer("b", Mode::Vibrate, NOW).unwrap();
    let current = modes(&tree);
    assert!(matches!(
        current.status("a", NOW, Mode::Vibrate),
        Status::Lease {
            mode: Mode::Ring,
            then: Mode::Silent,
            ..
        }
    ));
    assert!(matches!(
        current.status("b", NOW, Mode::Ring),
        Status::Preference {
            mode: Mode::Vibrate
        }
    ));
}

#[test]
fn a_changed_worker_binding_cannot_publish_a_lease() {
    let tree = Tree::new();
    let _writer = prepare(&tree);
    let original = fs::read(tree.root.join(LEASES)).unwrap();
    assert!(
        crate::phone_modes::set_employee_lease(&tree.root, "a", Mode::Silent, 1000., NOW, || false)
            .is_err()
    );
    assert_eq!(fs::read(tree.root.join(LEASES)).unwrap(), original);
}

#[test]
fn the_owner_rings_until_choosing_and_its_choice_for_an_employee_lasts() {
    use crate::phone_modes::{
        OWNER_KEY, owner_status, read_status, set_employee_preference, set_owner_lease,
    };
    let tree = Tree::new();
    assert!(matches!(
        owner_status(&tree.root, NOW).unwrap(),
        Status::Default { mode: Mode::Ring }
    ));
    let own = set_owner_lease(&tree.root, Mode::Silent, NOW, || true).unwrap();
    assert!(matches!(
        own,
        Status::Lease { mode: Mode::Silent, then: Mode::Ring, until } if until == NOW + 8. * 3_600_000.
    ));
    assert!(matches!(
        owner_status(&tree.root, NOW + 8. * 3_600_000. + 1.).unwrap(),
        Status::Default { mode: Mode::Ring }
    ));
    let chosen = set_employee_preference(&tree.root, "emp-1", Mode::Ring, NOW, || true).unwrap();
    assert!(matches!(chosen, Status::Preference { mode: Mode::Ring }));
    assert!(matches!(
        read_status(&tree.root, "emp-1", NOW + 1e9).unwrap(),
        Status::Preference { mode: Mode::Ring }
    ));
    assert!(
        set_employee_preference(&tree.root, "emp-1", Mode::Silent, NOW + 1., || false).is_err()
    );
    assert!(modes(&tree).status(OWNER_KEY, NOW, Mode::Ring).mode() == Mode::Silent);
}
