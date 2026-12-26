use super::*;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn employee(id: &str, owner: Option<&str>, reports_to: Option<&str>) -> Employee {
    Employee {
        id: text(id),
        owner: owner.map(text),
        reports_to: reports_to.map(text),
    }
}

fn settings(
    owner: Option<&str>,
    coordinator: Option<&str>,
    selected: Option<&str>,
    automatic: Option<bool>,
) -> Settings {
    Settings {
        owner: owner.map(text),
        coordinator: coordinator.map(text),
        selected: selected.map(text),
        automatic,
    }
}

#[test]
fn valid_roots_are_owner_scoped_and_explicit_selection_can_choose_a_report() {
    let employees = [
        employee("root", None, None),
        employee("report", None, None),
        employee("foreign", Some("two"), Some("root")),
        employee("second", Some("two"), Some("owner")),
        employee("another", Some("two"), Some("owner")),
    ];
    let config = [settings(None, Some("root"), Some("report"), None)];
    let plan = selection(&employees, &config);
    assert_eq!(plan.roots, [0, 3, 4]);
    assert_eq!(plan.blocked, [2]);
    assert_eq!(plan.automatic, [1]);
    let config = [
        settings(None, Some("root"), Some("second"), None),
        settings(Some("two"), None, Some("second"), Some(false)),
    ];
    assert!(selection(&employees, &config).automatic.is_empty());
}

#[test]
fn missing_cyclic_and_ambiguous_parents_cannot_create_an_automatic_root() {
    let employees = [
        employee("root", None, Some("owner")),
        employee("a", None, Some("b")),
        employee("b", None, Some("a")),
        employee("descendant", None, Some("a")),
        employee("missing", None, Some("unknown")),
        employee("duplicate", None, Some("owner")),
        employee("duplicate", Some("other"), Some("owner")),
    ];
    let plan = selection(&employees, &[]);
    assert_eq!(plan.roots, [0]);
    assert_eq!(plan.blocked, [1, 2, 3, 4, 5, 6]);
    assert_eq!(plan.automatic, [0]);
    let config = [settings(None, None, Some("duplicate"), None)];
    assert!(selection(&employees, &config).automatic.is_empty());
}

#[test]
fn durable_budget_preserves_attempt_order_and_the_exact_expiry_boundary() {
    let now = 1_000_000.0;
    let boundary = now - RETRY_WINDOW_MS;
    let history = [boundary + 3.0, boundary, boundary + 2.0];
    assert_eq!(
        attempt(&history, now, true, None),
        Some(vec![boundary + 3.0, boundary + 2.0, now])
    );
    assert!(attempt(&[now, now, now], now, false, None).is_none());
    assert!(attempt(&[], now, true, Some(false)).is_none());
    assert_eq!(attempt(&[], now, false, Some(false)), Some(vec![now]));
    assert!(attempt(&[], f64::NAN, true, None).is_none());
}
