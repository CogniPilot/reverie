//! Exercise the same tmux source encoding as the boxed provider. Shorten
//! only the two wall clock windows. No container or real Office is used.
use super::*;
use reverie_contracts::tmux_source;
use std::{io::Write as _, process::Stdio, time::Instant};

fn launch(f: &Fixture, pane: &DockerPane, program: &str, window: u32, hold: u32) {
    let mut commands = pane.exit_evidence();
    let hook = &mut commands[1][3];
    assert!(hook.contains("run-shell -b -d 900 -C"));
    *hook = hook
        .replace("-d 900 ", &format!("-d {hold} "))
        .replace(",120}", &format!(",{window}}}"));
    commands.push(vec![
        "new-session".into(),
        "-d".into(),
        "-s".into(),
        pane.target().into(),
        "-e".into(),
        pane.environment(),
        program.into(),
    ]);
    commands.push(pane.record());
    let text = tmux_source::encode(&commands).unwrap();
    let mut child = f
        .command()
        .args(["source-file", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture() -> (Fixture, DockerPane) {
    let f = Fixture::new();
    assert!(
        f.command()
            .args(["new-session", "-d", "-s", "sentinel", "sleep 90"])
            .status()
            .unwrap()
            .success()
    );
    (f, DockerPane::checked(ID, true, KEY).unwrap())
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn failed(f: &Fixture, pane: &DockerPane, hold: u32) {
    launch(f, pane, "exit 17", 120, hold);
    wait_until(|| {
        f.command()
            .args([
                "display-message",
                "-p",
                "-t",
                pane.target(),
                "#{pane_dead}:#{pane_dead_status}",
            ])
            .stdout(Stdio::piped())
            .output()
            .unwrap()
            .stdout
            == b"1:17\n"
    });
}

#[test]
fn early_exit_is_visible_until_its_timer_and_later_failure_closes_at_once() {
    if !available() {
        return;
    }
    let (f, pane) = fixture();
    let start = Instant::now();
    failed(&f, &pane, 1);
    wait_until(|| !exists(&f, pane.target()));
    assert!(start.elapsed() >= Duration::from_millis(850));
    launch(&f, &pane, "exit 17", 0, 60);
    wait_until(|| !exists(&f, pane.target()));
    launch(&f, &pane, "exit 0", 120, 60);
    wait_until(|| !exists(&f, pane.target()));
    assert!(exists(&f, "sentinel"));
}

#[test]
fn the_timer_cannot_close_a_new_dead_pane_even_with_the_same_launch_key() {
    if !available() {
        return;
    }
    let (f, pane) = fixture();
    failed(&f, &pane, 1);
    assert!(
        f.command()
            .args(["kill-session", "-t", &format!("={}", pane.target())])
            .status()
            .unwrap()
            .success()
    );
    launch(&f, &pane, "exit 17", 120, 60);
    std::thread::sleep(Duration::from_millis(1300));
    assert!(exists(&f, pane.target()));
}

#[test]
fn a_second_provider_does_not_take_over_the_first_providers_exit_policy() {
    if !available() {
        return;
    }
    let (f, first) = fixture();
    let second = DockerPane::checked("aabbccdd-1234-4321-88aa-bbccddeeff00", true, SECOND).unwrap();
    launch(&f, &first, "read finish ; exit 17", 0, 60);
    launch(&f, &second, "sleep 90", 0, 60);
    assert!(
        f.command()
            .args(["send-keys", "-t", first.target(), "Enter"])
            .status()
            .unwrap()
            .success()
    );
    wait_until(|| !exists(&f, first.target()));
    assert!(exists(&f, second.target()));
    assert!(exists(&f, "sentinel"));
}

#[test]
fn one_early_failure_does_not_block_later_deaths_on_the_same_server() {
    if !available() {
        return;
    }
    let (f, first) = fixture();
    let second = DockerPane::checked("aabbccdd-1234-4321-88aa-bbccddeeff00", true, SECOND).unwrap();
    failed(&f, &first, 60);
    launch(&f, &second, "exit 17", 0, 60);
    wait_until(|| !exists(&f, second.target()));
    assert!(exists(&f, first.target()));
    assert!(exists(&f, "sentinel"));
}

#[test]
fn a_recovery_hold_revokes_both_the_timer_and_the_queued_stop() {
    if !available() {
        return;
    }
    let (f, pane) = fixture();
    failed(&f, &pane, 1);
    assert!(
        f.command()
            .args([
                "set-option",
                "-p",
                "-t",
                pane.target(),
                reverie_core::docker_pane::RECOVERY,
                "owner"
            ])
            .status()
            .unwrap()
            .success()
    );
    stop(&f, &pane);
    assert!(exists(&f, pane.target()));
    std::thread::sleep(Duration::from_millis(1300));
    assert!(exists(&f, pane.target()));
}
