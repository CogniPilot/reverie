use super::*;
use std::future::ready;

fn pane() -> PaneSubject {
    PaneSubject {
        session: InputObject::default(),
        mux: InputObject::default(),
        pane: None,
        registration: None,
        name: "reverie-synthetic".into(),
        pid: Some(42),
    }
}

#[tokio::test(start_paused = true)]
async fn one_monitor_releases_only_leases_from_its_original_pane() {
    let watches = PaneWatches::default();
    let first = pane();
    let second = PaneSubject {
        session: first.session.clone(),
        mux: first.mux.clone(),
        pane: first.pane.clone(),
        registration: first.registration.clone(),
        name: first.name.clone(),
        pid: first.pid,
    };
    let (expired, first_monitor) = watches.attach(first, 1);
    let (_live, shared) = watches.attach(second, 2);
    let (_replacement, replacement_monitor) = watches.attach(pane(), 3);
    assert!(shared.is_none());
    assert!(replacement_monitor.is_some());
    assert_eq!(watches.count(), 2);

    drop(expired);
    let end = first_monitor
        .unwrap()
        .run(|| ready(PaneObservation::Exited))
        .await
        .unwrap();
    assert_eq!(end.ids, [2]);
    assert!(end.exited);
    assert_eq!(watches.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn dropping_the_last_lease_cancels_the_probe() {
    let watches = PaneWatches::default();
    let (lease, monitor) = watches.attach(pane(), 1);
    drop(lease);
    let end = monitor
        .unwrap()
        .run(|| -> std::future::Ready<PaneObservation> {
            panic!("the retired pane must not be probed");
        })
        .await;
    assert!(end.is_none());
    assert_eq!(watches.count(), 0);
}
