use super::*;

const SID: &str = "12345678-0000-0000-0000-123456789abc";

fn employee() -> Employee {
    Employee {
        id: vec![11],
        owner: Some(vec![12]),
        session_id: SID.to_owned(),
        generation: 1.0,
        desired_running: true,
        on_vacation: false,
        binding_migration: false,
        docker_binding: false,
    }
}

fn attempt() -> Attachment {
    plan(&Plan::default(), vec![SID.to_owned()], vec![employee()])
        .unwrap()
        .pop()
        .unwrap()
}

#[test]
fn inventory_must_be_complete_unique_and_canonical() {
    for invalid in [
        vec![SID.to_owned(), "-".repeat(36)],
        vec![SID.to_owned(), SID.to_uppercase()],
        vec![SID.to_owned(), SID.to_owned()],
        vec![SID.to_owned(); MAX_LAPTOPS + 1],
    ] {
        assert!(plan(&Plan::default(), invalid, vec![employee()]).is_err());
    }
    assert!(
        plan(&Plan::default(), Vec::new(), vec![employee()])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn duplicate_bindings_are_ambiguous_even_when_only_one_is_eligible() {
    let mut other = employee();
    other.desired_running = false;
    other.id = vec![20];
    let list = plan(
        &Plan::default(),
        vec![SID.to_owned()],
        vec![employee(), other],
    )
    .unwrap();
    assert!(list.is_empty());
}

#[test]
fn revoked_attempts_cannot_recover_by_reusing_the_previous_identity() {
    let changes: &[fn(&mut Employee)] = &[
        |e| e.id = vec![4],
        |e| e.owner = None,
        |e| e.session_id.clear(),
        |e| e.generation += 1.0,
        |e| e.desired_running = false,
        |e| e.on_vacation = true,
        |e| e.binding_migration = true,
        |e| e.docker_binding = true,
    ];
    for change in changes {
        let mut original = attempt();
        let mut row = employee();
        change(&mut row);
        assert!(!original.current(Some(row)));
        assert!(!original.current(Some(employee())));
        assert!(!original.connected(&mut Plan::default(), Some(employee())));
    }
    assert!(!attempt().connected(&mut Plan::default(), None));
    assert!(attempt().connected(&mut Plan::default(), Some(employee())));
}
