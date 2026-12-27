use super::*;
use crate::live_sessions::test_session;

struct Attempt {
    plan: Rebuild,
    turns: std::vec::IntoIter<Turn<Effect>>,
}

impl Attempt {
    fn next_effect(&mut self, sessions: &LiveSessions, owner: bool, offer: bool) -> Option<Effect> {
        let turn = self.turns.next()?;
        if !self.plan.authorize(&turn, sessions, owner, offer) {
            return None;
        }
        assert!(turn.acknowledge(true));
        Some(turn.effect())
    }
}

fn claim() -> (LiveSessions, Attempt) {
    let mut sessions = LiveSessions::default();
    let mut plan = Rebuild::new(sessions.claim_vacancy(vec![1]).unwrap());
    let driver = plan.reserve_driver().unwrap();
    let turns = driver.take_turns().unwrap().collect::<Vec<_>>().into_iter();
    (sessions, Attempt { plan, turns })
}

fn start(sessions: &mut LiveSessions, attempt: &mut Attempt) {
    assert_eq!(
        attempt.next_effect(sessions, true, true),
        Some(Effect::Register)
    );
    assert!(
        sessions
            .publish_vacancy(attempt.plan.vacancy(), test_session(vec![1]))
            .is_some()
    );
}

fn launching() -> (LiveSessions, Attempt, Turn<Effect>) {
    let (mut sessions, mut attempt) = claim();
    start(&mut sessions, &mut attempt);
    for effect in [Effect::Prepare, Effect::Listen] {
        assert_eq!(attempt.next_effect(&sessions, true, true), Some(effect));
    }
    let launch = attempt.turns.next().unwrap();
    assert_eq!(launch.effect(), Effect::Start);
    assert!(!launch.acknowledge(true));
    assert!(attempt.plan.authorize(&launch, &sessions, true, true));
    (sessions, attempt, launch)
}

#[test]
fn commits_saved_history_before_persist_and_announces_once() {
    let (mut sessions, mut rebuild) = claim();
    start(&mut sessions, &mut rebuild);
    for effect in [Effect::Prepare, Effect::Listen, Effect::Start] {
        assert_eq!(rebuild.next_effect(&sessions, true, true), Some(effect));
        assert!(rebuild.plan.current(&sessions, true, true));
        assert!(!rebuild.plan.current(&sessions, true, false));
    }
    for effect in [
        Effect::RestoreHistory,
        Effect::Persist,
        Effect::InstallHooks,
        Effect::SeedPreamble,
        Effect::Announce,
        Effect::Complete,
    ] {
        assert_eq!(rebuild.next_effect(&sessions, true, false), Some(effect));
    }
    assert_eq!(rebuild.next_effect(&sessions, true, true), None);
}

#[test]
fn refusal_before_launch_cannot_be_replayed_under_the_same_reservation() {
    let (mut sessions, mut rebuild) = claim();
    start(&mut sessions, &mut rebuild);
    assert_eq!(rebuild.next_effect(&sessions, true, false), None);
    assert_eq!(rebuild.next_effect(&sessions, true, true), None);
}

#[test]
fn changed_registration_or_owner_never_gets_saved_history() {
    for replace in [false, true] {
        let (mut sessions, mut rebuild) = claim();
        start(&mut sessions, &mut rebuild);
        for effect in [Effect::Prepare, Effect::Listen, Effect::Start] {
            assert_eq!(rebuild.next_effect(&sessions, true, true), Some(effect));
        }
        if replace {
            assert!(sessions.remove(&[1]).is_some());
            assert!(sessions.register(test_session(vec![1]), false).is_some());
        }
        assert!(!rebuild.plan.current(&sessions, replace, true));
        assert_eq!(rebuild.next_effect(&sessions, replace, true), None);
    }
}

#[test]
fn registration_must_be_published_before_preparation() {
    let (sessions, mut rebuild) = claim();
    assert_eq!(
        rebuild.next_effect(&sessions, true, true),
        Some(Effect::Register)
    );
    assert_eq!(rebuild.next_effect(&sessions, true, true), None);
}

#[test]
fn driver_turns_are_exclusive_ordered_and_bound_to_the_original_plan() {
    let mut sessions = LiveSessions::default();
    let mut rebuild = Rebuild::new(sessions.claim_vacancy(vec![1]).unwrap());
    let driver = rebuild.reserve_driver().unwrap();
    assert!(rebuild.reserve_driver().is_none());
    let mut turns = driver.take_turns().unwrap();
    assert!(driver.take_turns().is_none());
    let registration = turns.next().unwrap();
    let preparation = turns.next().unwrap();

    let foreign = Rebuild::new(sessions.claim_vacancy(vec![2]).unwrap())
        .reserve_driver()
        .unwrap();
    let foreign_registration = foreign.take_turns().unwrap().next().unwrap();
    assert!(!rebuild.authorize(&foreign_registration, &sessions, true, true));
    assert!(!rebuild.authorize(&preparation, &sessions, true, true));
    assert!(!foreign_registration.admitted());
    assert!(!preparation.admitted());
    assert!(rebuild.authorize(&registration, &sessions, true, true));
    assert!(registration.admitted());
    assert!(registration.acknowledge(true));
    assert!(!rebuild.authorize(&registration, &sessions, true, true));
    assert!(
        sessions
            .publish_vacancy(rebuild.vacancy(), test_session(vec![1]))
            .is_some()
    );
    assert!(rebuild.authorize(&preparation, &sessions, true, true));

    assert!(preparation.acknowledge(true));
    let listener = turns.next().unwrap();
    assert!(rebuild.authorize(&listener, &sessions, true, true));
    assert!(listener.acknowledge(true));
    let launch = turns.next().unwrap();
    assert_eq!(launch.effect(), Effect::Start);
    assert!(!rebuild.authorize(&launch, &sessions, true, false));
    assert!(!rebuild.authorize(&launch, &sessions, true, true));
}

#[test]
fn a_refusal_is_distinct_from_a_lost_launch_reply() {
    for (reply, expected) in [
        (None, Settlement::Unconfirmed),
        (Some(false), Settlement::Discard),
        (Some(true), Settlement::Unconfirmed),
    ] {
        let (sessions, mut attempt, launch) = launching();
        if let Some(completed) = reply {
            assert!(launch.acknowledge(completed));
            assert!(!launch.acknowledge(!completed));
        }
        if reply != Some(true) {
            assert_eq!(attempt.next_effect(&sessions, true, true), None);
        }
        assert_eq!(
            attempt.plan.settle(&sessions, Some(true), false),
            Some(expected)
        );
        assert!(attempt.plan.settle(&sessions, Some(true), false).is_none());
        assert_eq!(attempt.next_effect(&sessions, true, true), None);
    }
}

#[test]
fn only_saved_history_survives_an_interrupted_announcement_as_restored() {
    for reply in [None, Some(false), Some(true)] {
        let (sessions, mut attempt, launch) = launching();
        assert!(launch.acknowledge(true));
        assert_eq!(
            attempt.next_effect(&sessions, true, true),
            Some(Effect::RestoreHistory)
        );
        let save = attempt.turns.next().unwrap();
        assert_eq!(save.effect(), Effect::Persist);
        assert!(attempt.plan.authorize(&save, &sessions, true, false));
        if let Some(saved) = reply {
            assert!(save.acknowledge(saved));
        }
        let result = if reply == Some(true) {
            Settlement::Restored
        } else {
            Settlement::Unconfirmed
        };
        assert_eq!(
            attempt.plan.settle(&sessions, Some(true), false),
            Some(result)
        );
        assert_eq!(attempt.next_effect(&sessions, true, true), None);
    }
}

#[test]
fn only_a_confirmed_owner_stop_can_discard_a_launched_registration() {
    for (owner, held, original, expected) in [
        (None, false, true, Settlement::Unconfirmed),
        (Some(false), false, true, Settlement::Discard),
        (Some(false), false, false, Settlement::Unconfirmed),
        (Some(true), true, true, Settlement::RetainHeld),
        (Some(true), true, false, Settlement::Unconfirmed),
    ] {
        let (mut sessions, mut attempt, launch) = launching();
        assert!(launch.acknowledge(true));
        if !original {
            sessions.remove(&[1]).unwrap();
            sessions.register(test_session(vec![1]), false).unwrap();
        }
        assert_eq!(attempt.plan.settle(&sessions, owner, held), Some(expected));
    }
}

#[test]
fn retry_requires_the_completed_discard_in_the_original_office() {
    for (confirmed, removed, same_office, expected) in [
        (true, true, true, Settlement::Retry),
        (true, false, true, Settlement::Unconfirmed),
        (false, true, true, Settlement::Unconfirmed),
        (true, true, false, Settlement::Unconfirmed),
    ] {
        let (mut sessions, mut attempt, launch) = launching();
        assert!(launch.acknowledge(false));
        assert!(attempt.plan.finish_discard(&sessions, true).is_none());
        assert_eq!(
            attempt.plan.settle(&sessions, Some(true), false),
            Some(Settlement::Discard)
        );
        if removed {
            sessions.remove(&[1]).unwrap();
        }
        if !same_office {
            sessions = LiveSessions::default();
        }
        assert_eq!(
            attempt.plan.finish_discard(&sessions, confirmed),
            Some(expected)
        );
        assert!(attempt.plan.finish_discard(&sessions, true).is_none());
    }
}
