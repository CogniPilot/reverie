use super::*;
use crate::tmux_observation::{self, tests::Fixture};
use std::time::Duration;
use tokio::time::{sleep, timeout};

const NAME: &str = "reverie-abcd1234";
const MARKER: &str = "native-attachment-probe";

async fn wait_for_client(socket: &str, pid: u32, tty: &str) {
    let expected = format!("{pid}|{tty}|");
    while !tmux_observation::clients(socket)
        .await
        .is_some_and(|clients| clients.lines().any(|line| line.starts_with(&expected)))
    {
        sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn the_owned_tty_attaches_writes_resizes_and_leaves_the_pane_running() {
    let fixture = Fixture::new();
    assert!(
        fixture
            .command()
            .args(["new-session", "-d", "-s", NAME, "stty -echo; exec cat"])
            .status()
            .unwrap()
            .success()
    );
    let pane = tmux_observation::active_pane_pid(&fixture.0, NAME)
        .await
        .unwrap();
    let name = MuxName::parse(NAME).unwrap();
    let dimensions = TerminalSize::try_new(80, 24).unwrap();
    let attached =
        AttachedTerminal::attach(&fixture.0, &name, Path::new("/"), dimensions, false).unwrap();
    let pid = attached.pid().unwrap();
    let tty = attached.tty().to_str().unwrap().to_owned();
    let (terminal, mut client) = attached.into_parts();

    timeout(Duration::from_secs(5), async {
        wait_for_client(&fixture.0, pid, &tty).await;
        assert!(terminal.confirms_client(pid, Path::new(&tty)).is_ok());
        assert!(
            terminal
                .confirms_client(std::process::id(), Path::new(&tty))
                .is_err()
        );
        let desired = TerminalSize::try_new(92, 27).unwrap();
        assert_eq!(terminal.resize(desired).unwrap(), desired);
        let mut input = format!("{MARKER}\r").into_bytes();
        while !input.is_empty() {
            let written = terminal.write(&input).await.unwrap();
            assert!(written != 0);
            input.drain(..written);
        }
        let mut output = Vec::new();
        let mut bytes = [0; 1024];
        while !output
            .windows(MARKER.len())
            .any(|part| part == MARKER.as_bytes())
        {
            let count = terminal.read(&mut bytes).await.unwrap();
            assert!(count != 0, "the attach client exited before echo");
            output.extend_from_slice(&bytes[..count]);
            assert!(output.len() < 64 * 1024);
        }
    })
    .await
    .unwrap();

    assert!(tmux_observation::detach_client(&fixture.0, &tty).await);
    assert!(
        timeout(Duration::from_secs(3), client.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert_eq!(
        tmux_observation::active_pane_pid(&fixture.0, NAME).await,
        Some(pane)
    );
}

#[tokio::test]
async fn repeated_attachments_keep_existing_settings_and_add_one_history_entry() {
    let fixture = Fixture::new();
    assert!(
        fixture
            .command()
            .args([
                "new-session",
                "-d",
                "-s",
                NAME,
                "sleep 90",
                ";",
                "set-option",
                "-as",
                "terminal-overrides",
                ",screen*:Tc"
            ])
            .status()
            .unwrap()
            .success()
    );
    let overrides = || {
        let out = fixture
            .command()
            .args(["show-options", "-s", "terminal-overrides"])
            .stdout(Stdio::piped())
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let before = overrides();
    let size = TerminalSize::try_new(80, 24).unwrap();
    let attach = |name| {
        AttachedTerminal::attach(
            &fixture.0,
            &MuxName::parse(name).unwrap(),
            Path::new("/"),
            size,
            false,
        )
        .unwrap()
    };
    let (_reader, mut missing) = attach("reverie-abcd123").into_parts();
    assert!(
        !timeout(Duration::from_secs(3), missing.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert_eq!(overrides(), before);
    for _ in 0..2 {
        let client = attach(NAME);
        let tty = client.tty().to_str().unwrap().to_owned();
        timeout(
            Duration::from_secs(5),
            wait_for_client(&fixture.0, client.pid().unwrap(), &tty),
        )
        .await
        .unwrap();
        let (_terminal, mut client) = client.into_parts();
        let active = overrides();
        assert!(active.starts_with(&before));
        assert_eq!(active.matches(" xterm-256color:indn@\n").count(), 1);
        assert!(tmux_observation::detach_client(&fixture.0, &tty).await);
        assert!(
            timeout(Duration::from_secs(3), client.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

#[tokio::test]
async fn an_attachment_cannot_start_a_server() {
    let fixture = Fixture::new();
    let name = MuxName::parse(NAME).unwrap();
    let size = TerminalSize::try_new(80, 24).unwrap();
    let (_, mut client) = AttachedTerminal::attach(&fixture.0, &name, Path::new("/"), size, false)
        .unwrap()
        .into_parts();
    assert!(
        !timeout(Duration::from_secs(3), client.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert!(tmux_observation::server_pid(&fixture.0).await.is_none());
}
