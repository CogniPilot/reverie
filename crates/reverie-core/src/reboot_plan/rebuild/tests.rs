use super::*;

fn claim() -> (LiveSessions, SessionVacancy, Rebuild) {
    let mut sessions = LiveSessions::default();
    let vacancy = sessions.claim_vacancy(vec![1]).unwrap();
    (sessions, vacancy, Rebuild::default())
}

fn start(sessions: &mut LiveSessions, vacancy: &SessionVacancy, rebuild: &mut Rebuild) {
    assert_eq!(
        rebuild.next_effect(sessions, vacancy, true, true),
        Some(Effect::Register)
    );
    assert!(
        sessions
            .publish_vacancy(vacancy, Default::default())
            .is_some()
    );
}

#[test]
fn commits_saved_history_before_persist_and_announces_once() {
    let (mut sessions, vacancy, mut rebuild) = claim();
    start(&mut sessions, &vacancy, &mut rebuild);
    for effect in [Effect::Prepare, Effect::Listen, Effect::Start] {
        assert_eq!(
            rebuild.next_effect(&sessions, &vacancy, true, true),
            Some(effect)
        );
        assert!(rebuild.current(&sessions, &vacancy, true, true));
        assert!(!rebuild.current(&sessions, &vacancy, true, false));
    }
    for effect in [
        Effect::RestoreHistory,
        Effect::Persist,
        Effect::InstallHooks,
        Effect::SeedPreamble,
        Effect::Announce,
        Effect::Complete,
    ] {
        assert_eq!(
            rebuild.next_effect(&sessions, &vacancy, true, false),
            Some(effect)
        );
    }
    assert_eq!(rebuild.next_effect(&sessions, &vacancy, true, true), None);
}

#[test]
fn refusal_before_launch_cannot_be_replayed_under_the_same_reservation() {
    let (mut sessions, vacancy, mut rebuild) = claim();
    start(&mut sessions, &vacancy, &mut rebuild);
    assert_eq!(rebuild.next_effect(&sessions, &vacancy, true, false), None);
    assert_eq!(rebuild.next_effect(&sessions, &vacancy, true, true), None);
}

#[test]
fn changed_registration_or_owner_never_gets_saved_history() {
    for replace in [false, true] {
        let (mut sessions, vacancy, mut rebuild) = claim();
        start(&mut sessions, &vacancy, &mut rebuild);
        for effect in [Effect::Prepare, Effect::Listen, Effect::Start] {
            assert_eq!(
                rebuild.next_effect(&sessions, &vacancy, true, true),
                Some(effect)
            );
        }
        if replace {
            assert!(sessions.remove(&[1]).is_some());
            assert!(
                sessions
                    .register(vec![1], false, Default::default())
                    .is_some()
            );
        }
        assert!(!rebuild.current(&sessions, &vacancy, replace, true));
        assert_eq!(
            rebuild.next_effect(&sessions, &vacancy, replace, true),
            None
        );
    }
}

#[test]
fn registration_must_be_published_before_preparation() {
    let (sessions, vacancy, mut rebuild) = claim();
    assert_eq!(
        rebuild.next_effect(&sessions, &vacancy, true, true),
        Some(Effect::Register)
    );
    assert_eq!(rebuild.next_effect(&sessions, &vacancy, true, true), None);
}

#[test]
fn driver_turns_are_exclusive_ordered_and_bound_to_the_original_plan() {
    let (mut sessions, vacancy, mut rebuild) = claim();
    let driver = rebuild.reserve_driver().unwrap();
    assert!(rebuild.reserve_driver().is_none());
    let mut turns = driver.take_turns().unwrap();
    assert!(driver.take_turns().is_none());
    let registration = turns.next().unwrap();
    let preparation = turns.next().unwrap();

    let foreign = Rebuild::default().reserve_driver().unwrap();
    let foreign_registration = foreign.take_turns().unwrap().next().unwrap();
    assert!(!rebuild.authorize(&foreign_registration, &sessions, &vacancy, true, true));
    assert!(!rebuild.authorize(&preparation, &sessions, &vacancy, true, true));
    assert!(!foreign_registration.admitted());
    assert!(!preparation.admitted());
    assert!(rebuild.authorize(&registration, &sessions, &vacancy, true, true));
    assert!(registration.admitted());
    assert!(!rebuild.authorize(&registration, &sessions, &vacancy, true, true));
    assert!(
        sessions
            .publish_vacancy(&vacancy, Default::default())
            .is_some()
    );
    assert!(rebuild.authorize(&preparation, &sessions, &vacancy, true, true));

    let launch = turns.next().unwrap();
    assert!(!rebuild.authorize(&launch, &sessions, &vacancy, true, false));
    assert!(!rebuild.authorize(&launch, &sessions, &vacancy, true, true));
}
