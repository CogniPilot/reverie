use super::*;
use crate::tmux_observation::tests::Fixture;
use std::process::Command;

mod evidence;

const ID: &str = "aabbccdd-1234-4321-88aa-aabbccddeeff";
const KEY: &str = "aaff1122aaff1122aaff1122aaff1122";
const SECOND: &str = "ccff1122ccff1122ccff1122ccff1122";

fn pane(key: &str) -> DockerPane {
    DockerPane::checked(ID, false, key).unwrap()
}

fn available() -> bool {
    Command::new("tmux").arg("-V").output().is_ok()
}

fn create(f: &Fixture, pane: &DockerPane) {
    assert!(
        f.command()
            .args([
                "new-session",
                "-d",
                "-s",
                pane.target(),
                "-e",
                &pane.environment(),
                "sleep 90",
                ";"
            ])
            .args(pane.record())
            .status()
            .unwrap()
            .success()
    );
}

fn exists(f: &Fixture, target: &str) -> bool {
    f.command()
        .args(["has-session", "-t", &format!("={target}")])
        .status()
        .unwrap()
        .success()
}

fn stop(f: &Fixture, pane: &DockerPane) {
    let _ = f.command().args(pane.stop()).status().unwrap();
}

#[test]
fn an_absent_original_does_not_target_a_prefix_sibling() {
    if !available() {
        return;
    }
    let f = Fixture::new();
    let selected = pane(KEY);
    let sibling = format!("{}-other", selected.target());
    assert!(
        f.command()
            .args(["new-session", "-d", "-s", &sibling, "sleep 90"])
            .status()
            .unwrap()
            .success()
    );
    stop(&f, &selected);
    assert!(exists(&f, &sibling));
    create(&f, &selected);
    stop(&f, &selected);
    assert!(!exists(&f, selected.target()));
    stop(&f, &selected);
    assert!(exists(&f, &sibling));
}

#[test]
fn a_late_or_duplicate_end_cannot_kill_a_new_registration() {
    if !available() {
        return;
    }
    let f = Fixture::new();
    let original = pane(KEY);
    let replacement = pane(SECOND);
    create(&f, &original);
    stop(&f, &original);
    assert!(!exists(&f, original.target()));
    create(&f, &replacement);
    stop(&f, &original);
    assert!(exists(&f, replacement.target()));
    stop(&f, &replacement);
    assert!(!exists(&f, replacement.target()));
}

#[test]
fn no_ownership_from_a_viewer_an_existing_session_or_a_second_pane() {
    if !available() {
        return;
    }
    let f = Fixture::new();
    let selected = pane(KEY);
    assert!(
        f.command()
            .args([
                "new-session",
                "-d",
                "-s",
                selected.target(),
                "sleep 90",
                ";"
            ])
            .args(selected.record())
            .status()
            .unwrap()
            .success()
    );
    stop(&f, &selected);
    assert!(exists(&f, selected.target()));
    let f = Fixture::new();
    create(&f, &selected);
    assert!(
        f.command()
            .args(["split-window", "-d", "-t", selected.target(), "sleep 90"])
            .status()
            .unwrap()
            .success()
    );
    stop(&f, &selected);
    assert!(exists(&f, selected.target()));
}

#[test]
fn reattaching_after_an_inner_respawn_cannot_refresh_the_original_receipt() {
    if !available() {
        return;
    }
    let f = Fixture::new();
    let selected = pane(KEY);
    create(&f, &selected);
    assert!(
        f.command()
            .args([
                "respawn-pane",
                "-k",
                "-t",
                selected.target(),
                "sleep 90",
                ";"
            ])
            .args(selected.record())
            .status()
            .unwrap()
            .success()
    );
    stop(&f, &selected);
    assert!(exists(&f, selected.target()));
}

#[test]
fn a_shared_window_cannot_be_retired_by_the_original_registration() {
    if !available() {
        return;
    }
    let f = Fixture::new();
    let original = pane(KEY);
    create(&f, &original);
    assert!(
        f.command()
            .args([
                "new-session",
                "-d",
                "-s",
                "observer",
                "-t",
                original.target()
            ])
            .status()
            .unwrap()
            .success()
    );
    stop(&f, &original);
    assert!(exists(&f, original.target()));
    assert!(exists(&f, "observer"));
}

#[test]
fn boxed_placement_uses_the_original_id_socket_and_engine() {
    let container = "a".repeat(64);
    let mut placement = Placement {
        engine: Engine::Docker,
        container: &container,
        context: None,
        daemon_host: Some("unix:///run/reverie-engine/docker.sock"),
        employee: Some(Namespace::Session),
    };
    let end = placement.registered_end(ID, KEY).unwrap();
    assert!(end.local);
    assert_eq!(end.arguments[0], "exec");
    let prefix = 1 + 2 * ENVIRONMENT.len();
    for (pair, value) in end.arguments[1..prefix].chunks_exact(2).zip(ENVIRONMENT) {
        assert_eq!(pair, ["--env", *value]);
    }
    assert_eq!(
        end.arguments[prefix..prefix + 4],
        [container.as_str(), TMUX, "-u", "-L"]
    );
    assert_eq!(end.arguments[prefix + 4], format!("reverie-docker-{ID}"));
    assert!(end.arguments.contains(&format!("=reverie-dkr-{ID}:")));
    placement.employee = Some(Namespace::Shared);
    assert_eq!(
        placement.registered_end(ID, KEY).unwrap().arguments[prefix + 4],
        "reverie-docker"
    );
    placement.daemon_host = None;
    assert!(placement.registered_end(ID, KEY).is_none());
    placement.employee = None;
    placement.engine = Engine::Podman;
    placement.container = "held-container";
    placement.context = Some("other");
    let end = placement.registered_end(ID, KEY).unwrap();
    assert!(!end.local);
    assert_eq!(end.engine, Engine::Podman);
    assert_eq!(
        end.arguments[..7],
        [
            "--context",
            "other",
            "exec",
            "held-container",
            "tmux",
            "-L",
            "reverie-docker"
        ]
    );
    placement.container = "--unrelated";
    assert!(placement.registered_end(ID, KEY).is_none());
}
