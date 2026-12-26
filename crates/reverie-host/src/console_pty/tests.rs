use super::*;
use std::{
    io::{BufRead, BufReader},
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, Stdio},
};

struct Fixture(Child);

impl Fixture {
    fn capture(&self) -> Arc<ConsolePty> {
        Arc::new(ConsolePty::capture(i32::try_from(self.0.id()).unwrap()).unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn distinguishes_an_exit_from_node_reaping_the_child() {
    let mut fixture = Fixture(Command::new("sleep").arg("5").spawn().unwrap());
    let pty = fixture.capture();
    let stop = pty.begin_stop().unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while pty.current() {
            pty.wait_for_exit().await;
        }
    })
    .await
    .unwrap();
    assert!(!pty.reaped(), "the transport has not joined its child yet");
    assert_eq!(fixture.0.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert!(pty.reaped());
    assert!(!stop.force());
    assert!(pty.begin_stop().is_none());
}

#[tokio::test]
async fn escalation_waits_for_term_and_ends_the_original_group() {
    let mut fixture = Fixture(
        Command::new("sh")
            .args(["-c", "trap '' TERM; printf 'ready\\n'; exec sleep 5"])
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut ready = String::new();
    BufReader::new(fixture.0.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready, "ready\n");

    let pty = fixture.capture();
    let early = pty.begin_stop().unwrap();
    // Exercise the deadline without depending on test thread scheduling.
    let early = PtyStop {
        deadline: Instant::now() + Duration::from_secs(60),
        ..early
    };
    assert!(!early.force());
    assert!(pty.current());
    let force = pty.begin_stop().unwrap();
    pty.wait_for_exit().await;
    assert!(force.group);
    assert!(force.force());
    assert_eq!(fixture.0.wait().unwrap().signal(), Some(libc::SIGKILL));
    assert!(pty.reaped());
}
