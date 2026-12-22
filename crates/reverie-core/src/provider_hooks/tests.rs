use super::*;

fn dispatch(authority: &Authority, generation: &str) -> Dispatch {
    Dispatch::new(
        authority,
        Configuration::Prepared,
        false,
        Generation::parse(generation.into()),
    )
}

#[test]
fn only_a_settled_current_start_can_signal_completion() {
    let mut authority = Authority::default();
    let mut original = dispatch(&authority, "original");
    assert_eq!(
        authority.admit(true, Capability::Always, Some("original")),
        Admission::Refused
    );
    assert!(matches!(
        original.begin(&mut authority),
        Begin::Dispatched { fenced: true }
    ));
    assert!(original.prepare(&mut authority));
    let preparing = authority.admit(true, Capability::Always, Some("original"));
    assert_eq!(preparing, Admission::Preparing);
    assert_eq!(preparing.signal("stop", true), None);
    assert!(original.settle(&mut authority, true, true).succeeded);
    let current = authority.admit(true, Capability::Always, Some("original"));
    assert_eq!(current.signal("stop", true), Some(Signal::Stop));
    assert_eq!(
        current.signal("permission_prompt", true),
        Some(Signal::Blocked)
    );
    assert_eq!(current.signal("stop", false), None);
    assert_eq!(
        authority.admit(false, Capability::Always, Some("original")),
        Admission::Refused
    );
}

#[test]
fn a_stale_dispatch_cannot_revoke_a_successor_or_adopt_another_session() {
    let mut authority = Authority::default();
    let mut old = dispatch(&authority, "old");
    let mut never_dispatched = dispatch(&authority, "never-dispatched");
    assert!(matches!(
        old.begin(&mut authority),
        Begin::Dispatched { .. }
    ));
    assert!(old.prepare(&mut authority));
    let mut next = dispatch(&authority, "next");
    assert!(matches!(
        next.begin(&mut authority),
        Begin::Dispatched { .. }
    ));
    assert!(!old.prepare(&mut authority));
    assert!(!old.adopt(&authority));
    assert!(next.adopt(&authority));
    assert!(!next.adopt(&authority));
    assert!(next.prepare(&mut authority));
    assert!(next.settle(&mut authority, true, true).succeeded);
    assert!(!old.settle(&mut authority, false, false).fenced);
    let stale = never_dispatched.settle(&mut authority, true, false);
    assert!(!stale.succeeded && !stale.fenced);
    assert_eq!(
        authority.admit(true, Capability::Always, Some("old")),
        Admission::Refused
    );
    assert_eq!(
        authority.admit(true, Capability::Always, Some("next")),
        Admission::Current
    );
    let mut another = Authority::default();
    assert!(!next.current(&another));
    assert!(!next.settle(&mut another, true, true).succeeded);
}

#[test]
fn viewer_activation_and_report_retries_do_not_prove_a_new_start() {
    let mut authority = Authority::default();
    authority.restore_attachment();
    let mut viewer = Dispatch::new(
        &authority,
        Configuration::Prepared,
        true,
        Generation::parse("unused".into()),
    );
    assert!(viewer.generation().is_none());
    assert!(matches!(
        viewer.begin(&mut authority),
        Begin::Dispatched { fenced: false }
    ));
    assert!(viewer.prepare(&mut authority));
    assert!(viewer.settle(&mut authority, true, true).succeeded);
    assert!(viewer.attempted(false, false));
    assert!(!viewer.attempted(false, true));
    let attachment = authority.admit(true, Capability::Always, None);
    assert_eq!(attachment, Admission::LegacyAttachment);
    assert_eq!(attachment.signal("stop", true), None);

    let mut reports = SupervisedReports::default();
    assert!(reports.admit("first".into(), 7.0, 10.0));
    assert!(!reports.admit("first".into(), 7.0, 20.0));
    assert!(reports.admit("other".into(), 1.0, 20.0));
    assert!(reports.admit("first".into(), 1.0, 60_010.0));
}
