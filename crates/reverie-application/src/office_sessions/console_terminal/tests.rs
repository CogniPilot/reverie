//! Exercise the application terminal without a Node runtime or live Office.
use super::*;
use std::{
    ffi::OsString,
    future::{Future, ready},
    sync::Mutex,
    time::Duration,
};

const CHILD_MARKER: &str = "REVERIE_NATIVE_TERMINAL_TEST_CHILD";
const FIXTURE: &str = "office_sessions::console_terminal::tests::original_terminal_fixture";
const MESSAGE: &str = "native terminal receipt 🧵";

#[test]
fn original_terminal_fixture() {
    if std::env::var_os(CHILD_MARKER).as_deref() == Some(std::ffi::OsStr::new("1")) {
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).unwrap();
        assert_eq!(input, "finish\n");
        println!("{MESSAGE}");
    }
}

struct Events {
    settle: bool,
    output: Mutex<String>,
    exit: Mutex<Option<TerminalExit>>,
}

impl Events {
    fn new(settle: bool) -> Self {
        Self {
            settle,
            output: Mutex::default(),
            exit: Mutex::default(),
        }
    }
}

impl TerminalEvents for Events {
    type Error = &'static str;

    fn output(&self, text: String) -> impl Future<Output = Result<(), Self::Error>> + Send {
        self.output.lock().unwrap().push_str(&text);
        ready(Ok(()))
    }

    fn exit(
        &self,
        event: TerminalExit,
        publication: ExitPublication,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        *self.exit.lock().unwrap() = Some(event);
        if self.settle {
            publication.settle(true);
        }
        ready(Ok(()))
    }
}

struct Current;

impl Admission for Current {
    type Error = &'static str;

    fn step<T: Send + 'static>(
        &self,
        effect: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = Result<T, Self::Error>> + Send {
        ready(Ok(effect()))
    }
}

fn launch() -> DirectPtyLaunch {
    let mut environment = vec![(OsString::from(CHILD_MARKER), OsString::from("1"))];
    if let Some(libraries) = std::env::var_os("LD_LIBRARY_PATH") {
        environment.push((OsString::from("LD_LIBRARY_PATH"), libraries));
    }
    DirectPtyLaunch {
        binary: std::env::current_exe().unwrap().into_os_string(),
        args: ["--exact", FIXTURE, "--nocapture", "--color", "never"]
            .into_iter()
            .map(OsString::from)
            .collect(),
        cwd: std::env::temp_dir(),
        environment,
        size: TerminalSize::try_new(120, 40).unwrap(),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn native_output_and_the_receiving_turn_confirm_the_same_original_child() {
    let terminal = DirectTerminal::spawn(launch()).unwrap();
    let stop = terminal.stop_authority().unwrap();
    let original = stop.direct_exit().unwrap();
    assert!(original.matches(&stop));
    assert!(!original.confirmed());
    terminal.write(b"finish\n".to_vec()).unwrap();
    let events = Events::new(true);
    tokio::time::timeout(Duration::from_secs(10), terminal.observe(&events, false))
        .await
        .unwrap()
        .unwrap();
    assert!(events.output.lock().unwrap().contains(MESSAGE));
    let event = events.exit.lock().unwrap().take().unwrap();
    assert_eq!(event.exit_code, 0);
    assert!(event.output_error.is_none());
    assert!(original.confirmed());
    assert!(stop.exit_confirmed());
    assert!(stop.stop(&Current, true).await.unwrap());
    assert!(matches!(
        terminal.observe(&events, false).await,
        Err(ObserveError::AlreadyObserved)
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn a_transport_return_without_exit_settlement_cannot_confirm_native_cleanup() {
    let terminal = DirectTerminal::spawn(launch()).unwrap();
    let stop = terminal.stop_authority().unwrap();
    let original = stop.direct_exit().unwrap();
    terminal.write(b"finish\n".to_vec()).unwrap();
    let events = Events::new(false);
    let observed = tokio::time::timeout(Duration::from_secs(10), terminal.observe(&events, false))
        .await
        .unwrap();
    assert!(matches!(observed, Err(ObserveError::ExitUnconfirmed)));
    assert!(events.output.lock().unwrap().contains(MESSAGE));
    assert!(!original.confirmed());
    assert!(!stop.exit_confirmed());
    assert!(matches!(
        stop.stop(&Current, true).await,
        Err(StopError::ExitUnconfirmed)
    ));
}
