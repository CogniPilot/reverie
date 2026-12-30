use super::*;
use crate::subagent_sources::SubagentSources;

fn id() -> Id {
    "session".encode_utf16().collect()
}

#[test]
fn ownership_round_trip_cannot_revive_a_snapshot_rebuild_or_delete() {
    let mut live = LiveSessions::default();
    let session = test_session(id());
    session.set_owner(Some(vec![7]));
    let vacancy = live.claim_vacancy(id()).unwrap();
    live.publish_vacancy(&vacancy, Rc::clone(&session)).unwrap();
    let selected = live.capture_registration(id()).unwrap();

    session.set_owner(Some(vec![7]));
    assert!(selected.current());
    assert_eq!(live.snapshot_id(&selected, Some(&[7])), Some(session.id()));
    assert!(live.snapshot_id(&selected, Some(&[8])).is_none());
    assert!(live.snapshot_id(&selected, None).is_none());
    assert!(live.vacancy_published(&vacancy));

    session.set_owner(None);
    session.set_owner(Some(vec![7]));
    assert!(!live.vacancy_published(&vacancy));
    assert!(!selected.current());
    assert!(!live.registration_current(&selected));
    assert!(live.snapshot_id(&selected, Some(&[7])).is_none());
    assert!(live.claim_registered_cleanup(&selected, true).is_none());

    let current = live.capture_registration(id()).unwrap();
    let claim = live.claim_registered_cleanup(&current, true).unwrap();
    session.set_owner(Some(vec![8]));
    session.set_owner(Some(vec![7]));
    assert!(!live.cleanup_current(&claim));
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(live.release_cleanup(&claim));
    assert!(live.capture_registration(id()).is_some());
}

#[test]
fn admission_uses_live_ownership_and_refuses_a_foreign_identity_without_spending_the_slot() {
    let mut live = LiveSessions::default();
    let existing = test_session(vec![1]);
    let incoming = test_session(id());
    existing.set_owner(Some(vec![7]));
    incoming.set_owner(Some(vec![7]));
    live.register(Rc::clone(&existing), false).unwrap();
    let vacancy = live.claim_vacancy(id()).unwrap();
    assert!(
        live.publish_vacancy(&vacancy, Rc::clone(&existing))
            .is_none()
    );
    assert!(
        live.publish_new(&vacancy, Some(1.0), Rc::clone(&existing))
            .unwrap()
            .is_none()
    );
    assert!(live.capacity(Some((&[7], 1.0))).at_user_cap);
    let denied = live.publish_new(&vacancy, Some(1.0), Rc::clone(&incoming));
    assert!(denied.unwrap_err().at_user_cap);
    existing.set_owner(Some(vec![8]));
    assert!(!live.capacity(Some((&[7], 1.0))).at_user_cap);
    assert!(live.capacity(Some((&[8], 1.0))).at_user_cap);
    assert!(
        live.publish_new(&vacancy, Some(1.0), incoming)
            .unwrap()
            .is_some()
    );
    assert!(live.capacity(Some((&[7], 1.0))).at_user_cap);
}

#[test]
fn registered_cleanup_cannot_spend_a_reused_session_id_or_another_registry() {
    let mut original = LiveSessions::default();
    let mut foreign = LiveSessions::default();
    original.register(test_session(id()), false).unwrap();
    foreign.register(test_session(id()), false).unwrap();
    let selected = original.capture_registration(id()).unwrap();

    assert!(foreign.claim_registered_cleanup(&selected, true).is_none());
    assert!(original.remove(&id()).is_some());
    original.register(test_session(id()), false).unwrap();
    assert!(original.claim_registered_cleanup(&selected, true).is_none());
    assert!(!original.cleanup_pending(&id()));

    let current = original.capture_registration(id()).unwrap();
    let deletion = original.claim_registered_cleanup(&current, true).unwrap();
    assert!(original.claim_registered_cleanup(&current, true).is_none());
    assert!(original.publish_cleanup(&deletion).is_some());
    assert!(original.get(&id()).is_none());
}

#[test]
fn two_vacancies_contend_for_the_last_new_session_slot() {
    let mut live = LiveSessions::default();
    let limit = u16::try_from(SessionCapacity::evaluate(0, None).global_limit).unwrap();
    for id in 0..limit - 1 {
        live.register(test_session(vec![id]), false).unwrap();
    }
    let first = live.claim_vacancy(vec![limit]).unwrap();
    let second = live.claim_vacancy(vec![limit + 1]).unwrap();

    assert!(
        live.publish_new(&first, None, test_session(vec![limit]))
            .unwrap()
            .is_some()
    );
    assert!(
        live.publish_new(&second, None, test_session(vec![limit + 1]))
            .unwrap_err()
            .at_global_cap
    );
    assert!(live.vacancy_current(&second));
    live.remove(&[limit]).unwrap();
    assert!(
        live.publish_new(&second, None, test_session(vec![limit + 1]))
            .unwrap()
            .is_some()
    );
}

#[test]
fn owner_limit_is_checked_for_new_sessions_and_adoption_keeps_its_vacancy() {
    let mut live = LiveSessions::default();
    let vacancy = live.claim_vacancy(id()).unwrap();
    let other = test_session(vec![42]);
    let incoming = test_session(id());
    other.set_owner(Some(vec![7]));
    incoming.set_owner(Some(vec![7]));
    live.register(other, false).unwrap();
    let refusal = live
        .publish_new(&vacancy, Some(1.0), Rc::clone(&incoming))
        .unwrap_err();
    assert!(refusal.at_user_cap);
    assert!(!refusal.at_global_cap);
    assert!(live.vacancy_current(&vacancy));
    assert!(live.publish_vacancy(&vacancy, incoming).is_some());
}

#[test]
fn invalid_owner_limits_converge_on_half_the_global_limit() {
    for configured_limit in [f64::NAN, f64::INFINITY, 0.0, -1.0, 1.1] {
        let owner = OwnerCapacity {
            count: 25,
            configured_limit,
        };
        let capacity = SessionCapacity::evaluate(30, Some(owner));
        assert!(capacity.at_user_cap);
        assert_eq!(capacity.user_limit, Some(25.0));
    }
}

#[test]
fn a_replacement_in_the_same_slot_invalidates_the_old_listener_set() {
    let mut live = LiveSessions::default();
    assert!(live.begin_listener_setup(id()).is_none());
    let slot = live.register(test_session(id()), false).unwrap();
    let registration = live.capture_registration(id()).unwrap();
    let (setup, original) = start_listeners(&mut live);
    assert_eq!(live.register(test_session(id()), false), Some(slot));
    assert!(live.registration_current(&registration));
    assert_eq!(live.registered_id(&registration), Some(id().as_slice()));
    assert!(original.current());
    assert!(
        matches!(live.begin_listener_setup(id()), Some(ListenerSetup::Join(current)) if current == setup)
    );

    assert_eq!(live.register(test_session(id()), true), Some(slot));
    assert_eq!(live.registered_id(&registration), None);
    assert!(!original.current());
    let (next, replacement) = start_listeners(&mut live);
    assert_ne!(setup, next);
    assert!(!live.authorize_listener_install(&original));
    live.finish_listener_setup(&original, false);
    assert!(!live.release_listeners(&original));
    assert!(replacement.current());
    assert!(live.release_listeners(&replacement));
    assert!(!replacement.current());
    assert!(live.begin_listener_setup(id()).is_some());
}

fn start_listeners(live: &mut LiveSessions) -> (u32, SessionListeners) {
    let Some(ListenerSetup::Start { id, claim }) = live.begin_listener_setup(id()) else {
        panic!("expected a new listener setup");
    };
    (id, claim)
}

#[test]
fn listener_setup_authorizes_one_install_and_keeps_only_completed_listeners_on_shutdown() {
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let (setup, attached) = start_listeners(&mut live);
    assert!(live.authorize_listener_install(&attached));
    assert!(!live.authorize_listener_install(&attached));
    assert!(
        matches!(live.begin_listener_setup(id()), Some(ListenerSetup::Join(current)) if current == setup)
    );
    live.finish_listener_setup(&attached, true);
    live.finish_listener_setup(&attached, false);
    assert!(live.begin_listener_setup(id()).is_none());

    let other = vec![2];
    live.register(test_session(other.clone()), false).unwrap();
    let Some(ListenerSetup::Start { claim: pending, .. }) =
        live.begin_listener_setup(other.clone())
    else {
        panic!("expected a second listener setup");
    };
    live.stop_listener_setup();
    assert!(!live.listener_setup_open());
    assert!(!pending.current());
    assert!(!live.authorize_listener_install(&pending));
    assert!(live.begin_listener_setup(other).is_none());
    assert!(attached.current());
}

#[test]
fn listener_setup_refused_by_cleanup_can_retry_after_cleanup_releases() {
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let (setup, original) = start_listeners(&mut live);
    let cleanup = live.claim_cleanup(id(), true).unwrap();
    assert!(!live.authorize_listener_install(&original));
    assert!(
        matches!(live.begin_listener_setup(id()), Some(ListenerSetup::Join(current)) if current == setup)
    );
    live.finish_listener_setup(&original, false);
    assert!(!original.current());
    assert!(live.begin_listener_setup(id()).is_none());
    assert!(live.release_cleanup(&cleanup));
    let (next, replacement) = start_listeners(&mut live);
    assert_ne!(setup, next);
    assert!(live.authorize_listener_install(&replacement));
}

#[test]
fn deferred_snapshot_checks_do_not_borrow_the_map_or_retarget_another_registry() {
    let mut live = LiveSessions::default();
    let session = test_session(id());
    live.register(Rc::clone(&session), false).unwrap();
    let original = live.capture_registration(id()).unwrap();
    let mut other = LiveSessions::default();
    other.register(Rc::clone(&session), false).unwrap();
    assert!(original.current());
    assert!(!other.registration_current(&original));
    assert!(other.snapshot_id(&original, None).is_none());
    live.remove(&id()).unwrap();
    live.register(session, false).unwrap();
    assert!(!original.current());
    let next = live.capture_registration(id()).unwrap();
    assert!(next.current());
    drop(live);
    assert!(!next.current());
}

#[test]
fn cleanup_refusal_does_not_revive_an_old_registration_proof() {
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let original = live.capture_registration(id()).unwrap();
    let cleanup = live.claim_cleanup(id(), true).unwrap();
    assert!(live.capture_registration(id()).is_none());
    assert!(!original.current());
    assert!(!live.registration_current(&original));
    assert!(live.release_cleanup(&cleanup));
    assert!(!original.current());
    assert!(!live.registration_current(&original));
    let current = live.capture_registration(id()).unwrap();
    assert!(live.registration_current(&current));
}

#[test]
fn confirmed_cleanup_and_registry_drop_revoke_listener_claims() {
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let (_, original) = start_listeners(&mut live);
    assert!(live.authorize_listener_install(&original));
    live.finish_listener_setup(&original, true);
    let cleanup = live.claim_cleanup(id(), true).unwrap();
    assert!(original.current());
    assert!(live.begin_listener_setup(id()).is_none());
    assert!(live.publish_cleanup(&cleanup).is_some());
    assert!(!original.current());
    assert!(live.release_cleanup(&cleanup));
    live.register(test_session(id()), false).unwrap();
    let (_, next) = start_listeners(&mut live);
    drop(live);
    assert!(!next.current());
}

#[test]
fn replacement_in_the_same_iteration_slot_invalidates_cleanup() {
    let mut live = LiveSessions::default();
    let slot = live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), true).unwrap();
    assert_eq!(live.register(test_session(id()), false), Some(slot));
    assert!(live.cleanup_current(&claim));
    assert_eq!(live.register(test_session(id()), true), Some(slot));
    assert!(!live.cleanup_current(&claim));
    assert!(live.cleanup_pending(&id()));
    assert!(!live.cleanup_killing(&id()));
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(
        live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!("retired the replacement"))
            .unwrap()
            .is_none()
    );
    assert_eq!(live.get(&id()), Some(slot));
    assert!(live.release_cleanup(&claim));
}

#[test]
fn saved_retirement_failure_keeps_the_live_subject_and_success_spends_its_claim() {
    let mut live = LiveSessions::default();
    let slot = live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), true).unwrap();
    assert!(
        live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!(
            "retirement without an admitted turn"
        ))
        .unwrap()
        .is_none()
    );
    assert_eq!(live.begin_removal(&claim, true, false), Some(true));
    let driver = live.reserve_removal_driver(&claim).unwrap();
    for turn in driver.take_turns().unwrap() {
        assert!(live.authorize_removal_turn(&claim, &turn, None));
        if turn.effect() == RemovalEffect::Retire {
            break;
        }
    }
    assert!(
        live.publish_cleanup_snapshot::<(), ()>(&claim, None, |_| panic!("snapshot on retirement"))
            .unwrap()
            .is_none()
    );
    let failed = live.publish_saved_cleanup::<(), _>(&claim, |_, _| Err("refused"));
    assert!(matches!(failed, Err("refused")));
    assert!(live.cleanup_current(&claim));
    assert!(!live.cleanup_published(&claim));
    assert_eq!(live.get(&id()), Some(slot));

    let (publication, marker) = live
        .publish_saved_cleanup(&claim, |subject, _| Ok::<_, ()>(subject == id()))
        .unwrap()
        .unwrap();
    assert!(marker);
    assert_eq!(publication.removed_slot, Some(slot));
    assert_eq!(live.get(&id()), None);
    assert!(live.cleanup_published(&claim));
    assert!(
        live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!("retired twice"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cleanup_publishes_once_and_a_new_registration_revokes_its_notification() {
    let mut live = LiveSessions::default();
    let slot = live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), false).unwrap();
    assert!(!live.cleanup_published(&claim));
    assert!(
        live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!("retired on detach"))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        live.publish_cleanup(&claim).unwrap().removed_slot,
        Some(slot)
    );
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(live.cleanup_current(&claim));
    assert!(live.cleanup_published(&claim));
    live.register(test_session(id()), false).unwrap();
    live.remove(&id()).unwrap();
    assert!(!live.cleanup_current(&claim));
    assert!(!live.cleanup_published(&claim));
    assert!(live.release_cleanup(&claim));
}

#[test]
fn absent_live_subject_and_foreign_claims_have_distinct_authority() {
    let mut live = LiveSessions::default();
    let mut foreign = LiveSessions::default();
    let first = live.claim_cleanup(id(), true).unwrap();
    let other = foreign.claim_cleanup(id(), true).unwrap();
    assert!(!live.cleanup_current(&other));
    assert!(!live.release_cleanup(&other));
    assert!(live.publish_cleanup(&other).is_none());
    assert!(live.claim_cleanup(id(), false).is_none());
    assert_eq!(live.publish_cleanup(&first).unwrap().removed_slot, None);
    assert!(live.release_cleanup(&first));
    let second = live.claim_cleanup(id(), true).unwrap();
    live.register(test_session(id()), false).unwrap();
    assert!(!live.cleanup_current(&second));
    assert!(!live.release_cleanup(&first));
}

#[test]
fn a_transient_registration_withdraws_the_original_vacancy() {
    let mut live = LiveSessions::default();
    let vacancy = live.claim_vacancy(id()).unwrap();
    assert!(live.claim_vacancy(id()).is_none());
    let transient = live.register(test_session(id()), false).unwrap();
    assert!(live.claim_vacancy(id()).is_none());
    assert_eq!(live.remove(&id()), Some(transient));
    let next = live.claim_vacancy(id()).unwrap();
    assert!(!live.vacancy_current(&vacancy));
    assert!(live.publish_vacancy(&vacancy, test_session(id())).is_none());
    assert!(!live.release_vacancy(&vacancy));

    let mut foreign = LiveSessions::default();
    assert!(foreign.publish_vacancy(&next, test_session(id())).is_none());
    assert!(live.vacancy_current(&next));
    assert!(live.publish_vacancy(&next, test_session(id())).unwrap() > transient);
    assert!(live.publish_vacancy(&next, test_session(id())).is_none());
    assert!(live.vacancy_published(&next));
    assert!(live.release_vacancy(&next));
    assert!(live.get(&id()).is_some());
}

#[test]
fn replacing_a_published_restore_revokes_its_authority_without_moving_the_slot() {
    let mut live = LiveSessions::default();
    let vacancy = live.claim_vacancy(id()).unwrap();
    let slot = live.publish_vacancy(&vacancy, test_session(id())).unwrap();
    assert_eq!(live.register(test_session(id()), false), Some(slot));
    assert!(live.vacancy_published(&vacancy));
    assert_eq!(live.register(test_session(id()), true), Some(slot));
    assert_eq!(live.register(test_session(id()), true), Some(slot));
    assert!(!live.vacancy_published(&vacancy));
    assert!(!live.release_vacancy(&vacancy));
}

#[test]
fn cleanup_and_clear_withdraw_claims_on_absent_sessions() {
    let mut live = LiveSessions::default();
    let vacancy = live.claim_vacancy(id()).unwrap();
    let cleanup = live.claim_cleanup(id(), false).unwrap();
    assert!(live.publish_vacancy(&vacancy, test_session(id())).is_none());
    assert!(live.claim_vacancy(id()).is_none());
    assert!(live.release_cleanup(&cleanup));
    let next = live.claim_vacancy(id()).unwrap();
    live.clear();
    assert!(!live.release_vacancy(&next));
    assert!(live.claim_vacancy(id()).is_some());
}
#[test]
fn claimed_cleanup_orders_intent_and_requires_publication_before_announcing() {
    use RemovalEffect::*;
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), true).unwrap();
    let driver = live.reserve_cleanup_lifecycle(&claim).unwrap();
    assert!(live.reserve_cleanup_lifecycle(&claim).is_none());
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [
            PrepareCleanup,
            ClearRunningIntent,
            RemoveWithLayout,
            AnnounceRemoval
        ]
    );
    assert!(!live.authorize_cleanup_turn(&claim, &turns[1]));
    assert!(live.authorize_cleanup_turn(&claim, &turns[0]));
    assert!(live.begin_removal(&claim, false, false).is_none());
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(live.authorize_cleanup_turn(&claim, &turns[1]));
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(live.authorize_cleanup_turn(&claim, &turns[2]));
    assert!(live.publish_cleanup(&claim).is_some());
    assert!(live.authorize_cleanup_turn(&claim, &turns[3]));
    assert!(!live.authorize_cleanup_turn(&claim, &turns[3]));
}

#[test]
fn claimed_detach_skips_intent_and_cannot_announce_an_unpublished_removal() {
    use RemovalEffect::*;
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), false).unwrap();
    let driver = live.reserve_cleanup_lifecycle(&claim).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [PrepareCleanup, RemoveWithLayout, AnnounceRemoval]
    );
    assert!(live.authorize_cleanup_turn(&claim, &turns[0]));
    assert!(live.authorize_cleanup_turn(&claim, &turns[1]));
    assert!(!live.authorize_cleanup_turn(&claim, &turns[2]));
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(live.release_cleanup(&claim));
    assert!(live.get(&id()).is_some());
}

#[test]
fn a_missing_or_restarted_watcher_revokes_removal_before_publication() {
    use RemovalEffect::*;
    for invalid_at in [
        StopSubagents,
        StopSession,
        DetachObservers,
        RemoveSessionFiles,
        Retire,
    ] {
        let mut live = LiveSessions::default();
        let mut sources = SubagentSources::default();
        let slot = live.register(test_session(id()), false).unwrap();
        let claim = live.claim_cleanup(id(), true).unwrap();
        live.begin_removal(&claim, false, false).unwrap();
        let driver = live.reserve_removal_driver(&claim).unwrap();
        let mut turns = driver.take_turns().unwrap();
        let invalid = turns
            .find(|turn| {
                if turn.effect() == invalid_at {
                    return true;
                }
                assert!(live.authorize_removal_turn(&claim, turn, Some(&sources)));
                false
            })
            .unwrap();
        sources.clear();
        let watcher = (invalid_at != StopSubagents).then_some(&sources);
        assert!(!live.authorize_removal_turn(&claim, &invalid, watcher));
        assert!(!live.authorize_removal_turn(&claim, &invalid, Some(&sources)));
        assert!(
            live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!("stale watcher"))
                .unwrap()
                .is_none()
        );
        assert!(live.release_cleanup(&claim));
        assert_eq!(live.get(&id()), Some(slot));
    }
}

#[test]
fn ordered_retirement_requires_the_original_stop_and_saved_publication() {
    use RemovalEffect::*;
    let sources = SubagentSources::default();
    let mut live = LiveSessions::default();
    let slot = live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), true).unwrap();
    assert_eq!(live.begin_removal(&claim, false, false), Some(true));
    assert_eq!(live.begin_removal(&claim, false, false), None);
    assert!(live.publish_cleanup(&claim).is_none());
    let driver = live.reserve_removal_driver(&claim).unwrap();
    let mut turns = driver.take_turns().unwrap();
    assert!(live.reserve_removal_driver(&claim).is_none());
    for expected in [
        StopSubagents,
        StopSession,
        DetachObservers,
        RemoveSessionFiles,
    ] {
        let turn = turns.next().unwrap();
        assert_eq!(turn.effect(), expected);
        assert!(live.authorize_removal_turn(&claim, &turn, Some(&sources)));
        if expected == RemoveSessionFiles {
            let files = live.select_session_files(&claim, None).unwrap();
            assert_eq!(
                files.session_id(),
                String::from_utf16(&id()).ok().as_deref()
            );
            assert!(live.select_session_files(&claim, None).is_none());
            let scope = live.take_file_retirement(&claim, &files).unwrap();
            assert!(scope.closing_workspace().is_none());
            assert!(!scope.needs_workspace(&id()));
            assert!(live.take_file_retirement(&claim, &files).is_none());
        }
        assert!(live.select_session_files(&claim, None).is_none());
        assert!(
            live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!("retired early"))
                .unwrap()
                .is_none()
        );
    }
    let retire = turns.next().unwrap();
    assert_eq!(retire.effect(), Retire);
    assert!(live.authorize_removal_turn(&claim, &retire, Some(&sources)));
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(
        live.publish_saved_cleanup::<(), _>(&claim, |_, _| Err("storage refused"))
            .is_err()
    );
    assert_eq!(live.get(&id()), Some(slot));
    let resolve = turns.next().unwrap();
    assert_eq!(resolve.effect(), ResolveWaits);
    assert!(!live.authorize_removal_turn(&claim, &resolve, Some(&sources)));
    assert!(!live.authorize_removal_turn(&claim, &retire, Some(&sources)));
    assert!(
        live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!("retired after refusal"))
            .unwrap()
            .is_none()
    );
}

fn enter_file_turn(live: &mut LiveSessions, claim: &SessionCleanup) {
    let sources = SubagentSources::default();
    live.begin_removal(claim, false, false).unwrap();
    let driver = live.reserve_removal_driver(claim).unwrap();
    for turn in driver.take_turns().unwrap() {
        assert!(live.authorize_removal_turn(claim, &turn, Some(&sources)));
        if turn.effect() == RemovalEffect::RemoveSessionFiles {
            return;
        }
    }
    panic!("missing file-removal turn");
}

#[test]
fn file_cleanup_cannot_cross_registries_or_outlive_the_original_claim() {
    fn reach_file_turn(live: &mut LiveSessions) -> SessionCleanup {
        live.register(test_session(id()), false).unwrap();
        let claim = live.claim_cleanup(id(), true).unwrap();
        enter_file_turn(live, &claim);
        claim
    }

    let mut live = LiveSessions::default();
    let mut other = LiveSessions::default();
    let foreign = reach_file_turn(&mut other);
    let unrelated = other.select_session_files(&foreign, None).unwrap();
    let claim = reach_file_turn(&mut live);
    assert!(live.select_session_files(&foreign, None).is_none());
    let files = live.select_session_files(&claim, None).unwrap();
    assert!(live.take_file_retirement(&claim, &unrelated).is_none());
    assert!(live.take_file_retirement(&foreign, &files).is_none());
    assert!(live.release_cleanup(&claim));
    let next = live.claim_cleanup(id(), true).unwrap();
    assert!(live.take_file_retirement(&claim, &files).is_none());
    assert!(live.select_session_files(&next, None).is_none());
    enter_file_turn(&mut live, &next);
    let fresh = live.select_session_files(&next, None).unwrap();
    assert!(live.take_file_retirement(&next, &files).is_none());
    assert!(live.take_file_retirement(&next, &fresh).is_some());
}

#[test]
fn guarded_removal_stops_first_and_a_replacement_revokes_completion() {
    use RemovalEffect::*;
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), true).unwrap();
    assert_eq!(live.begin_removal(&claim, true, true), Some(false));
    let driver = live.reserve_removal_driver(&claim).unwrap();
    let mut turns = driver.take_turns().unwrap();
    for expected in [StopGuarded, DetachObservers, Retire] {
        let turn = turns.next().unwrap();
        assert_eq!(turn.effect(), expected);
        assert!(live.authorize_removal_turn(&claim, &turn, None));
        assert!(live.select_session_files(&claim, None).is_none());
    }
    assert!(
        live.publish_saved_cleanup(&claim, |_, _| Ok::<_, ()>(()))
            .unwrap()
            .is_some()
    );
    let resolve = turns.next().unwrap();
    assert_eq!(resolve.effect(), ResolveWaits);
    let new = live.register(test_session(id()), false).unwrap();
    assert!(!live.authorize_removal_turn(&claim, &resolve, None));
    assert!(!live.authorize_removal_turn(&claim, &turns.next().unwrap(), None));
    assert_eq!(live.get(&id()), Some(new));
}

#[test]
fn detach_releases_observers_and_waiters_with_no_saved_retirement() {
    use RemovalEffect::*;
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), false).unwrap();
    assert_eq!(live.begin_removal(&claim, false, false), Some(false));
    let driver = live.reserve_removal_driver(&claim).unwrap();
    let mut turns = driver.take_turns().unwrap();
    let foreign = live.claim_cleanup(vec![2], false).unwrap();
    assert_eq!(live.begin_removal(&foreign, false, false), Some(false));
    assert!(live.reserve_removal_driver(&foreign).is_some());
    for expected in [StopSession, DetachObservers, RemoveSlot] {
        let turn = turns.next().unwrap();
        assert_eq!(turn.effect(), expected);
        assert!(!live.authorize_removal_turn(&foreign, &turn, None));
        assert!(live.authorize_removal_turn(&claim, &turn, None));
    }
    assert!(live.publish_cleanup(&claim).is_some());
    for expected in [ResolveWaits, Complete] {
        let turn = turns.next().unwrap();
        assert_eq!(turn.effect(), expected);
        assert!(live.authorize_removal_turn(&claim, &turn, None));
        assert!(!live.authorize_removal_turn(&claim, &turn, None));
    }
    assert!(turns.next().is_none());
}

#[test]
fn partial_cleanup_admits_only_the_selected_publication_after_stop() {
    use RemovalEffect::*;
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), true).unwrap();
    let driver = live.reserve_partial_cleanup_driver(&claim, true).unwrap();
    let mut turns = driver.take_turns().unwrap();
    assert!(live.reserve_partial_cleanup_driver(&claim, false).is_none());
    for effect in [StopGuarded, SaveSnapshot] {
        assert!(live.publish_cleanup(&claim).is_none());
        assert!(
            live.publish_cleanup_snapshot::<(), ()>(&claim, None, |_| panic!("saved too early"))
                .unwrap()
                .is_none()
        );
        let turn = turns.next().unwrap();
        assert_eq!(turn.effect(), effect);
        assert!(live.authorize_removal_turn(&claim, &turn, None));
    }
    assert!(live.publish_cleanup(&claim).is_none());
    assert!(
        live.publish_saved_cleanup::<(), ()>(&claim, |_, _| panic!("retired a rollback snapshot"))
            .unwrap()
            .is_none()
    );
    assert!(
        live.publish_cleanup_snapshot::<(), ()>(&claim, Some(&[8]), |_| panic!("wrong owner"))
            .unwrap()
            .is_none()
    );
    assert!(
        live.publish_cleanup_snapshot(&claim, None, |_| Ok::<_, ()>(()))
            .unwrap()
            .is_some()
    );
    let complete = turns.next().unwrap();
    assert_eq!(complete.effect(), Complete);
    assert!(live.authorize_removal_turn(&claim, &complete, None));
    assert!(turns.next().is_none());
}

#[test]
fn replacement_during_partial_cleanup_revokes_the_original_removal() {
    use RemovalEffect::*;
    let mut live = LiveSessions::default();
    live.register(test_session(id()), false).unwrap();
    let claim = live.claim_cleanup(id(), true).unwrap();
    let driver = live.reserve_partial_cleanup_driver(&claim, false).unwrap();
    let mut turns = driver.take_turns().unwrap();
    let stop = turns.next().unwrap();
    assert_eq!(stop.effect(), StopGuarded);
    assert!(live.authorize_removal_turn(&claim, &stop, None));

    let replacement = live.register(test_session(id()), true).unwrap();
    let remove = turns.next().unwrap();
    assert_eq!(remove.effect(), RemoveSlot);
    assert!(!live.authorize_removal_turn(&claim, &remove, None));
    assert!(live.publish_cleanup(&claim).is_none());
    assert_eq!(live.get(&id()), Some(replacement));
}
