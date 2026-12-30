use super::*;

mod sweep;

fn caller() -> SessionCaller {
    SessionCaller {
        username: vec![1],
        multi_user: true,
        admin: false,
    }
}

fn request() -> ModelRequest {
    ModelRequest {
        caller: caller(),
        session: vec![10],
        endpoint: vec![20],
        model: vec![30],
    }
}

fn peer(id: u16, model: u16) -> ModelUse {
    ModelUse {
        session: vec![id],
        owner: Some(vec![1]),
        endpoint: vec![20],
        model: vec![model],
    }
}

fn running(model: u16, ready: bool) -> RunningModel {
    RunningModel {
        model: vec![model],
        ready,
    }
}

fn probe() -> ModelProbe {
    let ModelCheck::Inspect(probe) = request().check(None, false, false, false) else {
        panic!("Unknown context cannot raise a size warning")
    };
    probe
}

fn load() -> ModelLoad {
    let review = probe().review(&caller(), Some(&[running(40, true)]), &[]);
    let ModelReview::Ready(Some(load)) = review else {
        panic!("Expected a load")
    };
    load
}

#[test]
fn context_and_displacement_answers_only_cover_their_own_warning() {
    let small = Some(39_999.0);
    assert!(matches!(
        request().check(small, false, false, true),
        ModelCheck::Warn { minimum: 40_000 }
    ));
    let ModelCheck::Inspect(inspection) = request().check(small, false, true, false) else {
        panic!("Confirmed context")
    };
    let running = [running(40, true)];
    let peers = [peer(11, 40)];
    assert!(matches!(
        inspection.review(&caller(), Some(&running), &peers),
        ModelReview::Confirm { .. }
    ));
    for (legacy, both) in [(true, false), (false, true)] {
        let ModelCheck::Inspect(inspection) = request().check(small, legacy, both, both) else {
            panic!("Both confirmed")
        };
        let ModelReview::Ready(Some(load)) = inspection.review(&caller(), Some(&running), &peers)
        else {
            panic!("Confirmed displacement")
        };
        assert_eq!(load.claim(&caller(), &peer(10, 30), &peers), Some(vec![30]));
    }
    assert!(matches!(
        request().check(Some(40_000.0), false, false, false),
        ModelCheck::Inspect(_)
    ));
}

#[test]
fn hidden_occupants_block_loads_without_disclosing_names() {
    let mut hidden = peer(11, 40);
    hidden.owner = Some(vec![2]);
    let mut unrelated = peer(13, 40);
    unrelated.endpoint = vec![21];
    let mut peers = vec![peer(10, 40), hidden, unrelated];
    let running = [running(50, false), running(40, true)];
    let ModelReview::Confirm { displaced, visible } =
        probe().review(&caller(), Some(&running), &peers)
    else {
        panic!("Hidden session must block the load")
    };
    assert_eq!(displaced, [40]);
    assert!(visible.is_empty());
    peers.push(peer(14, 40));
    let ModelReview::Confirm { visible, .. } = probe().review(&caller(), Some(&running), &peers)
    else {
        panic!("Another user is still using this model")
    };
    assert_eq!(visible, [3]);
}

#[test]
fn ready_or_unmanaged_endpoints_do_not_issue_loads() {
    let ready = [running(30, true)];
    for status in [None, Some(ready.as_slice())] {
        assert!(matches!(
            probe().review(&caller(), status, &[]),
            ModelReview::Ready(None)
        ));
    }
    for status in [vec![], vec![running(30, false)]] {
        assert!(matches!(
            probe().review(&caller(), Some(&status), &[]),
            ModelReview::Ready(Some(_))
        ));
    }
}

#[test]
fn load_rechecks_the_original_target_and_new_occupants() {
    let selected = peer(10, 30);
    let new_user = peer(12, 40);
    assert!(load().claim(&caller(), &selected, &[new_user]).is_none());
    assert!(load().claim(&caller(), &peer(10, 35), &[]).is_none());
    assert!(load().claim(&caller(), &peer(11, 30), &[]).is_none());
    let mut other_host = peer(10, 30);
    other_host.endpoint = vec![21];
    assert!(load().claim(&caller(), &other_host, &[]).is_none());
    let mut changed_owner = peer(10, 30);
    changed_owner.owner = None;
    assert!(load().claim(&caller(), &changed_owner, &[]).is_none());
    assert_eq!(load().claim(&caller(), &selected, &[]), Some(vec![30]));
}

#[test]
fn even_a_privileged_caller_cannot_finish_another_callers_lookup_or_load() {
    let admin = SessionCaller {
        admin: true,
        ..caller()
    };
    assert!(matches!(
        probe().review(&admin, None, &[]),
        ModelReview::Changed
    ));
    assert!(load().claim(&admin, &peer(10, 30), &[]).is_none());
}
