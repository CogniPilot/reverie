use super::{Mode, Next, TokenMaintenance};

#[test]
fn an_old_cooldown_does_not_release_a_replacement_attempt() {
    let mut maintenance = TokenMaintenance::new(Some(1000.0), Some(1000.0));
    assert!(maintenance.configure(Mode::Compact, true, None, None));
    assert!(maintenance.configure(Mode::Clear, true, None, None));
    let compact = maintenance.admit(1500.0).expect("compact attempt");
    assert!(compact.mode == Mode::Compact);
    assert!(matches!(
        maintenance.next(compact.generation, true),
        Some(Next::Retry(_))
    ));
    assert!(matches!(
        maintenance.next(compact.generation, false),
        Some(Next::Write(_))
    ));
    assert!(maintenance.is_writing(compact.generation));
    assert!(maintenance.cooldown(compact.generation).is_some());
    assert!(!maintenance.is_writing(compact.generation));
    assert!(maintenance.admit(1500.0).is_none());

    maintenance.cancel();
    assert!(maintenance.configure(Mode::Compact, false, None, None));
    let clear = maintenance.admit(1500.0).expect("replacement attempt");
    assert!(clear.mode == Mode::Clear);
    maintenance.abandon(compact.generation);
    assert!(!maintenance.is_cooling(compact.generation));
    assert!(!maintenance.finish(compact.generation));
    assert!(maintenance.running(Mode::Clear));
    assert!(matches!(
        maintenance.next(clear.generation, false),
        Some(Next::Write(_))
    ));
    assert!(maintenance.is_writing(clear.generation));
    assert!(!maintenance.is_writing(compact.generation));
    assert!(maintenance.cooldown(clear.generation).is_some());
    assert!(maintenance.is_cooling(clear.generation));
    assert!(maintenance.finish(clear.generation));
    assert!(!maintenance.running(Mode::Clear));
}
