use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

const ENTRY: &str = env!("CARGO_BIN_EXE_reverie-worker-client-entry");
const SESSION: &str = "33333333-3333-4333-8333-333333333333";
const GENERATION: &str = "current-controlled-generation";
const TOKEN: &str = "fixture.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "hook-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path.join("credential"))
            .unwrap();
        writeln!(file, "{TOKEN}").unwrap();
        Self(path)
    }

    fn command(&self, listener: &TcpListener, event: &str) -> Command {
        self.request(listener, &["hook-event", "--event", event])
    }

    fn request(&self, listener: &TcpListener, args: &[&str]) -> Command {
        let mut command = Command::new(ENTRY);
        command
            .env_clear()
            .env(
                "REVERIE_API_URL",
                format!("http://{}", listener.local_addr().unwrap()),
            )
            .env("REVERIE_SESSION_ID", SESSION)
            .env("REVERIE_HOOK_GENERATION", GENERATION)
            .env("REVERIE_WORKER_IDENTITY_FILE", self.0.join("credential"))
            .env("REVERIE_PASSWORD", "never-a-worker-fallback")
            .arg("worker-callback")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn callback(mut command: Command, data: &[u8]) -> Output {
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Err(error) = input.write_all(data) {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn serve(listener: &TcpListener, reply: Option<&str>) -> (Vec<String>, String) {
    let deadline = Instant::now() + Duration::from_secs(6);
    listener.set_nonblocking(true).unwrap();
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("callback fixture did not accept a request: {error}"),
        }
    };
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut stream = BufReader::new(&mut socket);
    let headers: Vec<_> = (&mut stream)
        .lines()
        .map(Result::unwrap)
        .take_while(|line| !line.is_empty())
        .collect();
    let length = headers
        .iter()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length: ")?
                .parse()
                .ok()
        })
        .unwrap();
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    if let Some(reply) = reply {
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
    }
    (headers, String::from_utf8(body).unwrap())
}

fn assert_no_request(listener: &TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn native_entry_reports_once_and_returns_no_context_for_an_ordinary_report() {
    let fixture = Fixture::new();
    for reply in [
        Some(r#"{"success":true,"data":"untrusted response text"}"#),
        None,
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let command = fixture.command(&listener, "stop");
        let (output, (headers, body)) = thread::scope(|scope| {
            let serving = scope.spawn(|| serve(&listener, reply));
            let output = callback(
                command,
                br#"{"sessionId":"not-the-worker","session_id":"original","escaped":"\ud800"}"#,
            );
            (output, serving.join().unwrap())
        });
        assert_eq!(output.status.success(), reply.is_some());
        assert!(output.stdout.is_empty());
        assert_eq!(headers[0], "POST /api/hook-event HTTP/1.1");
        let headers: Vec<_> = headers
            .iter()
            .map(|line| line.to_ascii_lowercase())
            .collect();
        assert!(headers.contains(&format!("x-reverie-parent-session: {SESSION}")));
        assert!(headers.contains(&format!("x-reverie-worker-identity: {TOKEN}")));
        assert!(headers.contains(&format!("x-reverie-hook-generation: {GENERATION}")));
        assert!(
            !headers
                .iter()
                .any(|line| line.starts_with("authorization:"))
        );
        assert!(body.contains(r#""escaped":"\ud800""#));
        let normalized = body.replace(r#"\ud800"#, "preserved");
        assert_eq!(
            serde_json::from_str::<Value>(&normalized).unwrap(),
            json!({
                "event": "stop", "sessionId": SESSION,
                "data": {"sessionId": "not-the-worker", "session_id": "original", "escaped": "preserved"}
            })
        );
        assert_no_request(&listener);
    }
}

#[test]
fn native_entry_rejects_invalid_inputs_before_dispatch() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let oversized = vec![b'x'; 65_537];
    for body in [b"{".as_slice(), b"[]", b"\xff", &oversized] {
        assert!(
            !callback(fixture.command(&listener, "stop"), body)
                .status
                .success()
        );
    }
    assert!(
        !callback(fixture.command(&listener, "arbitrary"), b"{}")
            .status
            .success()
    );

    let mut generation = fixture.command(&listener, "stop");
    generation.env_remove("REVERIE_HOOK_GENERATION");
    assert!(!callback(generation, b"{}").status.success());
    let mut credential = fixture.command(&listener, "stop");
    credential.env_remove("REVERIE_WORKER_IDENTITY_FILE");
    assert!(!callback(credential, b"{}").status.success());

    fs::set_permissions(fixture.0.join("credential"), Permissions::from_mode(0o644)).unwrap();
    assert!(
        !callback(fixture.command(&listener, "stop"), b"{}")
            .status
            .success()
    );
    assert_no_request(&listener);
}

#[test]
fn native_status_callback_filters_input_and_prints_only_a_valid_footer() {
    let fixture = Fixture::new();
    for (reply, expected) in [
        (
            Some(r#"{"success":true,"data":"synthetic status"}"#),
            Some("synthetic status\n"),
        ),
        (Some(r#"{"success":true,"data":"bad\u001b"}"#), None),
        (None, None),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut command = fixture.request(&listener, &["status-telemetry"]);
        command.env_remove("REVERIE_HOOK_GENERATION");
        let (output, (headers, body)) = thread::scope(|scope| {
            let serving = scope.spawn(|| serve(&listener, reply));
            let output = callback(command, br#"{"cost":{"total_cost_usd":null,"unused":4},"transcript_path":"private","sessionId":"wrong"}"#);
            (output, serving.join().unwrap())
        });
        assert_eq!(output.status.success(), expected.is_some());
        assert_eq!(output.stdout, expected.unwrap_or_default().as_bytes());
        assert_eq!(headers[0], "POST /api/status-telemetry HTTP/1.1");
        assert!(!headers.iter().any(|header| {
            header
                .to_ascii_lowercase()
                .starts_with("x-reverie-hook-generation:")
        }));
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({ "sessionId": SESSION, "data": {"cost": {"total_cost_usd": null}} })
        );
        assert_no_request(&listener);
    }
}

#[test]
fn native_status_callback_refuses_invalid_input_and_generation_before_dispatch() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let oversized = vec![b'x'; 65_537];
    for body in [
        b"[".as_slice(),
        br#"{"cost":{"total_cost_usd":"bad"}}"#,
        &oversized,
    ] {
        assert!(
            !callback(fixture.request(&listener, &["status-telemetry"]), body)
                .status
                .success()
        );
    }
    let mut generation = fixture.request(&listener, &["status-telemetry"]);
    generation.env("REVERIE_HOOK_GENERATION", "invalid generation");
    assert!(!callback(generation, b"{}").status.success());
    assert_no_request(&listener);
}
