use super::*;
use tokio::time::timeout;

fn fixture(script: &str) -> DirectPty {
    let cwd = env::current_dir().unwrap();
    let shell = env::var_os("SHELL").unwrap_or_else(|| "sh".into());
    DirectPty::spawn(DirectPtyLaunch {
        binary: shell,
        args: vec!["-c".into(), script.into()],
        cwd,
        environment: vec![
            ("PATH".into(), env::var_os("PATH").unwrap()),
            ("NATIVE_TEST_VALUE".into(), "kept".into()),
        ],
        size: TerminalSize::try_new(80, 24).unwrap(),
    })
    .unwrap()
}

async fn read_until(pty: &DirectPty, output: &mut Vec<u8>, marker: &[u8]) {
    let mut chunk = [0; 1024];
    while !output.windows(marker.len()).any(|part| part == marker) {
        let read = pty.read(&mut chunk).await.unwrap();
        assert!(
            read != 0,
            "early PTY exit: {}",
            String::from_utf8_lossy(output)
        );
        output.extend(&chunk[..read]);
    }
}

#[tokio::test]
async fn launches_a_controlling_terminal_and_drains_the_original_exit_status() {
    let pty = fixture(
        r#"
        test -t 0 && test -t 1 && test -t 2 && test -r /dev/tty || exit 92
        printf 'ready:%s:%s\n' "$NATIVE_TEST_VALUE" "$TERM"
        IFS= read -r first
        IFS= read -r second
        printf 'read:%s:%s:%s\n' "$first" "$second" "$(stty size)"
        exit 23
    "#,
    );
    let stop = pty.stop_authority().unwrap();
    assert!(stop.current());
    timeout(Duration::from_secs(4), async {
        let mut output = Vec::new();
        read_until(&pty, &mut output, b"ready:kept:xterm-256color\r\n").await;
        pty.resize(TerminalSize::try_new(91, 29).unwrap()).unwrap();
        pty.write(b"one\r".to_vec()).unwrap();
        pty.write(b"two\r".to_vec()).unwrap();
        read_until(&pty, &mut output, b"read:one:two:29 91\r\n").await;
        assert_eq!(pty.read(&mut [0; 1]).await.unwrap(), 0);
        assert_eq!(pty.exit_code().await.unwrap(), 23);
        assert!(stop.reaped());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stopping_one_direct_terminal_joins_only_its_original_child() {
    let first = fixture("exec sleep 30");
    let second = fixture("exec sleep 30");
    let authority = first.stop_authority().unwrap();
    let other = second.stop_authority().unwrap();
    let stop = authority.begin_stop().unwrap();
    authority.wait_for_exit().await;
    stop.force();
    assert_eq!(
        timeout(Duration::from_secs(3), first.exit_code())
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert!(authority.reaped());
    assert!(other.current());
    drop(second);
    timeout(Duration::from_secs(3), async {
        while !other.reaped() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
