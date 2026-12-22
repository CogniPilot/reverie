use super::*;

fn units(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[test]
fn reconnect_at_capacity_replaces_only_the_same_tab_and_fences_late_close() {
    let mut registry = Registry::default();
    let session = units("one");
    let first = registry
        .register(session.clone(), Some(units("browser:tab-a")))
        .unwrap();
    for tab in ["browser:tab-b", "other:c", "other:d", "other:e"] {
        let admitted = registry
            .register(session.clone(), Some(units(tab)))
            .unwrap();
        assert_eq!(admitted.replaced, None);
    }
    assert!(
        registry
            .register(session.clone(), Some(units("six")))
            .is_none()
    );

    let fresh = registry
        .register(session.clone(), Some(units("browser:tab-a")))
        .unwrap();
    assert_eq!(fresh.replaced, Some(first.id));
    assert_ne!(first.id, fresh.id);
    registry.unregister(&session, first.id);
    assert_eq!(registry.count(&session), 5);
    assert_eq!(
        registry
            .register(session.clone(), Some(units("browser:tab-a")))
            .unwrap()
            .replaced,
        Some(fresh.id),
    );
}

#[test]
fn anonymous_clients_consume_slots_and_eager_release_is_idempotent() {
    let mut registry = Registry::default();
    let session = units("one");
    let first = registry.register(session.clone(), None).unwrap();
    for _ in 0..4 {
        let admitted = registry
            .register(session.clone(), Some(Vec::new()))
            .unwrap();
        assert_eq!(admitted.replaced, None);
    }
    assert!(registry.register(session.clone(), None).is_none());
    registry.unregister(&session, first.id);
    registry.unregister(&session, first.id);
    assert_eq!(registry.count(&session), 4);
    assert!(registry.register(session.clone(), None).is_some());
}

#[test]
fn budgets_and_cleanup_are_session_scoped() {
    let mut registry = Registry::default();
    let one = units("one");
    let two = units("two");
    let client = units("tab-a");
    let first = registry
        .register(one.clone(), Some(client.clone()))
        .unwrap();
    let second = registry.register(two.clone(), Some(client)).unwrap();
    assert_eq!(second.replaced, None);
    registry.unregister(&one, second.id);
    assert_eq!(registry.count(&one), 1);
    registry.unregister(&one, first.id);
    assert!(!registry.by_session.contains_key(&one));
    assert_eq!(registry.count(&two), 1);
}
