use super::*;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn request(session: &str) -> Request {
    Request {
        session: units(session),
        owner: Some(units("owner")),
        timeout_ms: 600,
        started_ms: 100,
        aborted: false,
    }
}

#[test]
fn a_pane_exit_only_settles_the_observed_wait() {
    let mut waits = Registry::new(Limits {
        total: 2,
        owner: 2,
        session: 2,
    });
    let register = |waits: &mut Registry| match waits
        .signal(request("session"), vec![Signal::Exit], None, true)
        .unwrap()
    {
        Admission::Pending(id) => id,
        Admission::Ready(_) => panic!("awaiting the pane exit"),
    };
    let original = register(&mut waits);
    let newer = register(&mut waits);
    let exited = waits.end_pane_wait(original, true, 120).unwrap();
    assert_eq!(
        exited.result.outcome,
        Outcome::Observed(Evidence::Signal(Signal::Exit))
    );
    assert!(waits.end_pane_wait(original, true, 121).is_none());
    assert_eq!(waits.total_count(), 1);
    let retired = waits.end_pane_wait(newer, false, 122).unwrap();
    assert_eq!(retired.result.outcome, Outcome::Ended);
}

#[test]
fn output_of_a_different_recording_cannot_complete_the_current_wait() {
    let mut waits = Registry::new(Limits {
        total: 3,
        owner: 3,
        session: 3,
    });
    let session = units("session");
    let Admission::Pending(id) = waits
        .output_scoped(request("session"), units("READY"), false, &[], Some(2))
        .unwrap()
    else {
        panic!("live wait completed before output");
    };
    assert!(
        waits
            .notify_output(&session, &units("READY"), 110)
            .is_empty()
    );
    assert!(
        waits
            .notify_recorded_output(&session, 1, &units("READY"), 120)
            .is_empty()
    );
    assert!(
        waits
            .notify_recorded_output(&session, 2, &units("REA"), 130)
            .is_empty()
    );
    assert!(
        waits
            .notify_recorded_output(&session, 1, &units("DY"), 140)
            .is_empty()
    );
    let completions = waits.notify_recorded_output(&session, 2, &units("DY"), 150);
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].id, id);
    assert_eq!(waits.total_count(), 0);
}

#[test]
fn a_fresh_wait_belongs_to_the_next_observed_signal_and_releases_capacity_once() {
    let mut waits = Registry::new(Limits {
        total: 3,
        owner: 2,
        session: 1,
    });
    let session = units("first");
    let Admission::Pending(id) = waits
        .signal(
            request("first"),
            vec![Signal::Idle],
            Some(Signal::Idle),
            true,
        )
        .unwrap()
    else {
        panic!("the idle state before dispatch cannot satisfy a fresh wait");
    };
    assert_eq!(waits.count(&session, Kind::Signal), 1);
    assert!(matches!(
        waits.output(request("first"), units("found"), false, &units("found")),
        Err(Capacity::Session(1)),
    ));
    assert!(
        waits
            .notify_signal(&units("another"), Signal::Idle, 120)
            .is_empty()
    );
    assert!(
        waits
            .notify_signal(&session, Signal::Working, 130)
            .is_empty()
    );
    let completed = waits.notify_signal(&session, Signal::Idle, 150);
    assert_eq!(completed[0].id, id);
    assert_eq!(
        completed[0].result.outcome,
        Outcome::Observed(Evidence::Signal(Signal::Idle))
    );
    assert_eq!(completed[0].result.waited_ms, 50);
    assert!(waits.timeout(id, 700).is_none());
    assert_eq!(waits.owner_count(&units("owner")), 0);
    assert_eq!(waits.total_count(), 0);
}

#[test]
fn a_hook_fence_ends_only_hook_waits_on_its_original_attachment() {
    let mut waits = Registry::new(Limits {
        total: 4,
        owner: 4,
        session: 4,
    });
    let session = units("first");
    let Admission::Pending(original) = waits
        .signal_scoped(request("first"), vec![Signal::Stop], None, true, Some(1))
        .unwrap()
    else {
        panic!("expected the original hook wait");
    };
    waits
        .signal_scoped(request("first"), vec![Signal::Stop], None, true, Some(2))
        .unwrap();
    waits
        .signal_scoped(request("first"), vec![Signal::Working], None, true, Some(1))
        .unwrap();
    waits
        .signal(request("first"), vec![Signal::Stop], None, true)
        .unwrap();

    let ended = waits.end_hook_waits(&session, 1, 150);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].id, original);
    assert_eq!(ended[0].result.outcome, Outcome::Ended);
    assert_eq!(waits.notify_signal(&session, Signal::Working, 160).len(), 1);
    assert_eq!(
        waits
            .notify_hook(&session, HookSignal::Stop, Some(2), 170)
            .len(),
        2
    );
    assert_eq!(waits.total_count(), 0);
}

#[test]
fn a_hook_report_settles_only_its_attachment_and_compatibility_waits() {
    let mut waits = Registry::new(Limits {
        total: 4,
        owner: 4,
        session: 4,
    });
    let session = units("first");
    let admit = |waits: &mut Registry, attachment| {
        let Admission::Pending(id) = waits
            .signal_scoped(request("first"), vec![Signal::Stop], None, true, attachment)
            .unwrap()
        else {
            panic!("expected an armed hook wait");
        };
        id
    };
    let first = admit(&mut waits, Some(1));
    let second = admit(&mut waits, Some(2));
    let direct = admit(&mut waits, None);
    let settled = |reports: Vec<Completed>| {
        reports
            .into_iter()
            .map(|report| report.id)
            .collect::<Vec<_>>()
    };

    assert_eq!(
        settled(waits.notify_signal(&session, Signal::Stop, 150)),
        vec![direct]
    );
    let compatibility = admit(&mut waits, None);
    assert_eq!(
        settled(waits.notify_hook(&session, HookSignal::Stop, Some(1), 160)),
        vec![first, compatibility]
    );
    assert_eq!(
        settled(waits.notify_hook(&session, HookSignal::Stop, Some(2), 170)),
        vec![second]
    );
    assert_eq!(waits.total_count(), 0);
}

#[test]
fn output_preserves_utf16_and_rechecks_bytes_after_a_split_escape() {
    let mut waits = Registry::new(Limits {
        total: 2,
        owner: 2,
        session: 2,
    });
    let needle = vec![0xd800, u16::from(b'x')];
    waits
        .output(request("first"), needle.clone(), true, &[])
        .unwrap();
    let session = units("first");
    assert!(
        waits
            .notify_output(&session, &[0xd800, 27, u16::from(b'[')], 110)
            .is_empty()
    );
    let result = waits
        .notify_output(&session, &units("31mX"), 115)
        .remove(0)
        .result;
    assert_eq!(
        result.outcome,
        Outcome::Observed(Evidence::Output(vec![0xd800, u16::from(b'X')]))
    );
    assert!(!result.immediate);
    assert_eq!(waits.total_count(), 0);
}

#[test]
fn stops_resolve_both_kinds_and_reject_new_registrations_without_charging_them() {
    let mut waits = Registry::new(Limits {
        total: 3,
        owner: 2,
        session: 2,
    });
    waits
        .signal(request("first"), vec![Signal::Exit], None, true)
        .unwrap();
    waits
        .output(request("first"), units("ready"), false, &[])
        .unwrap();
    assert!(matches!(
        waits.output(request("second"), units("ready"), false, &[]),
        Err(Capacity::Owner(2)),
    ));
    let completions = waits.stop(200);
    assert_eq!(completions.len(), 2);
    assert!(
        completions
            .iter()
            .all(|entry| entry.result.outcome == Outcome::Ended)
    );
    assert!(matches!(
        waits.signal(
            request("first"),
            vec![Signal::Idle],
            Some(Signal::Idle),
            false
        ),
        Ok(Admission::Ready(Completion {
            outcome: Outcome::Ended,
            ..
        })),
    ));
    assert_eq!(waits.owner_count(&units("owner")), 0);
    assert!(waits.stop(250).is_empty());
}
