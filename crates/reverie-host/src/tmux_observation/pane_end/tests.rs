use super::*;
use crate::tmux_observation::{active_pane_pid, available, tests::Fixture};

/// A session whose pane is a shell with two children of its own.
fn session(fixture: &Fixture, name: &str) {
    let program = "sleep 600 & sleep 600 & wait";
    let started = fixture
        .command()
        .args(["new-session", "-d", "-s", name, "bash", "-c", program])
        .status()
        .unwrap();
    assert!(started.success());
}

async fn tree(socket: &str, name: &str) -> (i32, Vec<(i32, u64)>) {
    let pane = active_pane_pid(socket, name).await.unwrap();
    for _ in 0..200 {
        let found = children().get(&pane).cloned().unwrap_or_default();
        if found.len() == 2 {
            let mut processes = vec![(pane, read_stat(pane).unwrap().start_time)];
            processes.extend(
                found
                    .iter()
                    .map(|pid| (*pid, read_stat(*pid).unwrap().start_time)),
            );
            return (pane, processes);
        }
        tokio::time::sleep(POLL).await;
    }
    panic!("the pane's children did not start");
}

#[tokio::test]
async fn ends_the_pane_its_descendants_and_the_session() {
    if !available().await {
        return;
    }
    let fixture = Fixture::new();
    let socket = &fixture.0;
    session(&fixture, "reverie-e1");
    session(&fixture, "reverie-e2");
    let (_, ended) = tree(socket, "reverie-e1").await;
    let (_, kept) = tree(socket, "reverie-e2").await;

    assert_eq!(end_pane(socket, "reverie-e1", None).await, PaneEnd::Ended);
    assert!(ended.iter().all(|(pid, start)| !running(*pid, *start)));
    let left = tmux_panes::liveness(liveness(socket).await.as_deref(), "reverie-e1");
    assert_eq!(left, Liveness::Missing);
    // The other session and its processes are untouched.
    assert!(kept.iter().all(|(pid, start)| running(*pid, *start)));
}

#[tokio::test]
async fn an_end_bound_to_one_pane_touches_nothing_else() {
    if !available().await {
        return;
    }
    let fixture = Fixture::new();
    let socket = &fixture.0;
    session(&fixture, "reverie-f1");
    let (pane, processes) = tree(socket, "reverie-f1").await;

    let other = pane + 1;
    assert_eq!(
        end_pane(socket, "reverie-f1", Some(other)).await,
        PaneEnd::Unverified
    );
    assert!(processes.iter().all(|(pid, start)| running(*pid, *start)));
    assert_eq!(
        end_pane(socket, "reverie-f1", Some(pane)).await,
        PaneEnd::Ended
    );
    assert!(processes.iter().all(|(pid, start)| !running(*pid, *start)));
}

#[tokio::test]
async fn refuses_a_name_that_is_not_an_office_session() {
    let fixture = Fixture::new();
    for name in ["", "other", "reverie-a1:0", "reverie-a1; kill-server"] {
        assert_eq!(
            end_pane(&fixture.0, name, None).await,
            PaneEnd::Refused,
            "{name}"
        );
    }
}

#[tokio::test]
async fn reads_a_pane_tree_and_which_of_it_outlives_an_end() {
    if !available().await {
        return;
    }
    let fixture = Fixture::new();
    let socket = &fixture.0;
    session(&fixture, "reverie-c1");
    let (pane, processes) = tree(socket, "reverie-c1").await;

    let mut read = process_tree(pane).await;
    read.sort_unstable();
    let mut expected = processes.clone();
    expected.sort_unstable();
    assert_eq!(read, expected);
    assert_eq!(still_running(&processes), processes);
    // A start time of another process never matches.
    assert!(still_running(&[(pane, processes[0].1 + 1)]).is_empty());

    assert_eq!(end_pane(socket, "reverie-c1", None).await, PaneEnd::Ended);
    assert!(still_running(&processes).is_empty());
    assert!(process_tree(pane).await.is_empty());
}
#[tokio::test]
async fn reusing_a_tmux_name_cannot_reuse_its_drop_authority() {
    if !available().await {
        return;
    }
    let fixture = Fixture::new();
    let name = "reverie-abc123";
    let keep = "reverie-5a5a5a";
    for name in [keep, name] {
        assert!(
            fixture
                .command()
                .args(["new-session", "-d", "-s", name, "exec sleep 30"])
                .status()
                .unwrap()
                .success()
        );
    }
    let old = session_identity(&fixture.0, name).await.unwrap();
    assert!(
        fixture
            .command()
            .args(["kill-session", "-t", &format!("={name}")])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        fixture
            .command()
            .args(["new-session", "-d", "-s", name, "exec sleep 30"])
            .status()
            .unwrap()
            .success()
    );
    let replacement = active_pane_pid(&fixture.0, name).await.unwrap();
    assert!(!kill_selected_session(&fixture.0, name, &old, &|| true).await);
    assert_eq!(active_pane_pid(&fixture.0, name).await, Some(replacement));
    assert_eq!(
        detach_session_if(&fixture.0, name, &|| true).await,
        PaneEnd::Ended
    );
    assert!(active_pane_pid(&fixture.0, keep).await.is_some());
}
