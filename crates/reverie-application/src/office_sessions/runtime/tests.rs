use super::*;

fn runtime() -> RuntimeOwner {
    RuntimeOwner::new("claude".encode_utf16().collect(), true, None, None)
}

#[test]
fn replaced_or_canceled_laptop_probe_cannot_read_or_publish() {
    let mut runtime = runtime();
    let replaced = runtime.version_probe(true).unwrap();
    let canceled = runtime.version_probe(true).unwrap();
    assert!(!runtime.version_probe_current(&replaced));
    assert!(runtime.version_probe_current(&canceled));
    runtime.cancel_version_probe();
    assert!(!runtime.version_probe_current(&canceled));
    let version: Vec<u16> = "2.1.27".encode_utf16().collect();
    assert!(!runtime.observe_version(version.clone(), Some(&replaced)));
    assert!(!runtime.observe_version(version.clone(), Some(&canceled)));
    let immediate = runtime.version_probe(false).unwrap();
    assert!(runtime.observe_version(version, Some(&immediate)));
}

#[test]
fn display_reads_require_the_original_runtime_and_latest_request() {
    let mut original = runtime();
    let mut other = runtime();
    let replaced = original.begin_display_config();
    let current = original.begin_display_config();
    let foreign = other.begin_display_config();
    assert!(!original.observe_display_config(&replaced, Some("replaced".into())));
    assert!(!original.observe_display_config(&foreign, Some("foreign".into())));
    assert!(original.observe_display_config(&current, Some("current".into())));
    assert!(!original.observe_display_config(&current, Some("replayed".into())));
    assert_eq!(original.display_model(None, None).unwrap().model, "current");
}

#[test]
fn selecting_the_same_mode_cancels_existing_observers_and_keeps_one_runtime() {
    let mut runtime = runtime();
    let shared = runtime.shared();
    let version = runtime.version_probe(true).unwrap();
    let inspection = runtime.launch_inspection(42, 0, 1);
    let display = runtime.begin_display_config();
    runtime.select("claude".encode_utf16().collect(), true);
    assert!(Rc::ptr_eq(&shared, &runtime.shared()));
    assert!(!runtime.version_probe_current(&version));
    assert!(!runtime.launch_inspection_current(&inspection));
    assert!(!runtime.observe_display_config(&display, Some("stale".into())));
}

#[test]
fn a_change_through_the_shared_runtime_also_fences_pending_display_reads() {
    let mut runtime = runtime();
    let read = runtime.begin_display_config();
    let shared = runtime.shared();
    shared
        .borrow_mut()
        .select("shell".encode_utf16().collect(), false);
    assert!(!runtime.observe_display_config(&read, Some("stale".into())));
}
