use super::*;

#[test]
fn deferred_quick_start_only_admits_its_own_ordered_turns() {
    let mut flights = LaunchFlights::default();
    let first = flights.claim(None, None, 0.0).unwrap();
    let second = flights.claim(None, None, 0.0).unwrap();
    let driver = flights
        .reserve_quick_start(&first, true, true, 1.0)
        .unwrap();
    let other = flights
        .reserve_quick_start(&second, false, true, 1.0)
        .unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [
            LaunchEffect::ClaimIntent,
            LaunchEffect::DeferLaunch,
            LaunchEffect::Publish,
        ]
    );
    assert_eq!(
        other.take_turns().unwrap().nth(1).unwrap().effect(),
        LaunchEffect::StartShell
    );
    assert!(flights.reserve_session_creation(&first, 1.0).is_none());
    assert!(!flights.begin_stop(&first, 1.0));
    assert!(!flights.authorize_launch_turn(&first, &turns[1], true, 1.0));
    assert!(!flights.authorize_launch_turn(&second, &turns[0], true, 1.0));
    for turn in &turns {
        assert!(flights.authorize_launch_turn(&first, turn, true, 1.0));
        assert!(!flights.authorize_launch_turn(&first, turn, true, 1.0));
    }
    assert!(driver.take_turns().is_none());
}

#[test]
fn revoked_quick_start_cannot_replay_launch_or_publish() {
    let mut flights = LaunchFlights::default();
    let claim = flights.claim(None, None, 0.0).unwrap();
    let driver = flights
        .reserve_quick_start(&claim, false, false, 1.0)
        .unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(turns[1].effect(), LaunchEffect::StartInteractive);
    assert!(flights.authorize_launch_turn(&claim, &turns[0], true, 1.0));
    assert!(!flights.authorize_launch_turn(&claim, &turns[1], false, 1.0));
    assert!(!flights.authorize_launch_turn(&claim, &turns[1], true, 1.0));
    assert!(!flights.authorize_launch_turn(&claim, &turns[2], true, 1.0));
    assert!(
        flights
            .reserve_quick_start(&claim, false, false, 1.0)
            .is_none()
    );
}

#[test]
fn creation_cannot_prepare_listeners_before_registration_or_publish_after_revocation() {
    use LaunchEffect::*;
    let mut flights = LaunchFlights::default();
    let claim = flights.claim(None, None, 0.0).unwrap();
    let driver = flights.reserve_session_creation(&claim, 1.0).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [ClaimIntent, RegisterSession, PrepareListeners, Publish]
    );
    assert!(
        flights
            .reserve_quick_start(&claim, false, true, 1.0)
            .is_none()
    );
    assert!(!flights.authorize_launch_turn(&claim, &turns[2], true, 1.0));
    assert!(flights.authorize_launch_turn(&claim, &turns[0], true, 1.0));
    assert!(flights.authorize_launch_turn(&claim, &turns[1], true, 1.0));
    assert!(!flights.authorize_launch_turn(&claim, &turns[3], true, 1.0));
    assert!(flights.authorize_launch_turn(&claim, &turns[2], true, 1.0));
    assert!(!flights.authorize_launch_turn(&claim, &turns[3], false, 1.0));
    assert!(!flights.authorize_launch_turn(&claim, &turns[3], true, 1.0));
}
