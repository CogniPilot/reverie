use super::*;
use crate::tmux_observation::{available, tests::Fixture};
use std::time::Duration;
use tokio::time::{sleep, timeout};

#[test]
fn accepts_only_positive_integral_geometry() {
    assert_eq!(
        parse_dimensions("200 50"),
        Some(Dimensions {
            cols: 200,
            rows: 50
        })
    );
    for value in [
        "",
        "200",
        "0 50",
        "200 -1",
        "200 50 extra",
        "200.5 50",
        "200 0",
    ] {
        assert_eq!(parse_dimensions(value), None, "{value}");
    }
}

#[tokio::test]
async fn observes_and_prepares_only_the_exact_live_window() {
    if !available().await {
        return;
    }
    let fixture = Fixture::new();
    let socket = &fixture.0;
    let name = "reverie-1234";
    assert_eq!(startup_pane(socket, name).await, MuxStartupPane::Missing);
    assert!(
        fixture
            .command()
            .args([
                "new-session",
                "-d",
                "-s",
                name,
                "-x",
                "113",
                "-y",
                "37",
                "cat"
            ])
            .status()
            .unwrap()
            .success()
    );

    let pid = active_pane_pid(socket, name).await.unwrap();
    assert!(pid > 0);
    assert!(local_session_exists(socket, name).await);
    assert!(!active_pane_dead(socket, name).await);
    assert_eq!(startup_pane(socket, name).await, MuxStartupPane::Live);
    assert_eq!(
        startup_pane(socket, "reverie-123").await,
        MuxStartupPane::Missing
    );
    for wrong in ["reverie-123", "reverie-1234:0", "reverie-1234; list-panes"] {
        assert!(!local_session_exists(socket, wrong).await);
        assert!(active_pane_pid(socket, wrong).await.is_none());
        assert!(prepare_viewer_window(socket, wrong).await.is_none());
    }
    assert_eq!(
        prepare_viewer_window(socket, name).await,
        Some(Dimensions {
            cols: 113,
            rows: 37
        })
    );
    let target = format!("={name}:");
    let args = ["show-window-options", "-v", "-t", &target, "window-size"];
    assert_eq!(read(socket, &args).await.as_deref(), Some("manual"));
}

#[tokio::test]
async fn dead_pane_is_distinguished_from_an_unavailable_one() {
    if !available().await {
        return;
    }
    let fixture = Fixture::new();
    let name = "reverie-4567";
    let socket = &fixture.0;
    assert_cmd(&fixture, &["new-session", "-d", "-s", name, "cat"]);
    assert_cmd(
        &fixture,
        &["set-option", "-t", name, "remain-on-exit", "on"],
    );
    assert_cmd(&fixture, &["respawn-pane", "-k", "-t", name, "false"]);
    timeout(Duration::from_secs(3), async {
        while !active_pane_dead(socket, name).await {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(local_session_exists(socket, name).await);
    assert_eq!(startup_pane(socket, name).await, MuxStartupPane::Dead);
    assert!(!active_pane_dead(socket, "reverie-456").await);
    assert_eq!(
        startup_pane("unreadable socket name", name).await,
        MuxStartupPane::Unknown
    );
}

fn assert_cmd(fixture: &Fixture, args: &[&str]) {
    assert!(fixture.command().args(args).status().unwrap().success());
}
