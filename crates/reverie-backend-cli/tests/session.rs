use serde_json::{Value, json};
#[path = "support/hands.rs"]
mod hands;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const PROGRAM: &str = env!("CARGO_BIN_EXE_reverie-backend");

struct Fixture(PathBuf);
impl Fixture {
    fn create() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "reverie-backend-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn command(&self, url: &str) -> Command {
        let mut cmd = Command::new(PROGRAM);
        cmd.current_dir(&self.0)
            .env("REVERIE_API_URL", url)
            .env("CONSOLE_API", url)
            .env("REVERIE_SESSION_ID", "session-123")
            .env("REVERIE_USERNAME", "tester")
            .env("REVERIE_PASSWORD", "fixture")
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1")
            .env_remove("REVERIE_INSTANCE_CONFIG");
        cmd
    }

    fn run(
        &self,
        status: &str,
        response: Value,
        configure: impl FnOnce(&mut Command),
    ) -> (Output, String) {
        let (output, mut requests) =
            self.run_sequence(vec![(status.to_owned(), response)], configure);
        (output, requests.pop().unwrap())
    }

    fn run_sequence(
        &self,
        replies: Vec<(String, Value)>,
        configure: impl FnOnce(&mut Command),
    ) -> (Output, Vec<String>) {
        self.run_sequence_with_input(replies, configure, None)
    }

    fn run_sequence_with_input(
        &self,
        replies: Vec<(String, Value)>,
        configure: impl FnOnce(&mut Command),
        input: Option<&str>,
    ) -> (Output, Vec<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/office///", listener.local_addr().unwrap());
        let count = replies.len();
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            for (status, response) in replies {
                let body = response.to_string();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nLocation: http://127.0.0.1:1/\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let (stream, _) = listener.accept().unwrap();
                send.send(serve(stream, &head, &body)).unwrap();
            }
        });
        let mut cmd = self.command(&url);
        configure(&mut cmd);
        let output = if let Some(input) = input {
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        } else {
            cmd.output().unwrap()
        };
        let requests = (0..count)
            .map(|_| {
                receive
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap_or_else(|error| {
                        panic!(
                            "API exchange did not finish: {error}; stdout: {}; stderr: {}",
                            String::from_utf8_lossy(&output.stdout),
                            String::from_utf8_lossy(&output.stderr)
                        )
                    })
            })
            .collect();
        (output, requests)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn serve(mut stream: TcpStream, head: &str, body: &str) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut request = String::new();
    loop {
        let start = request.len();
        let length = reader.read_line(&mut request).unwrap();
        if length == 0 || &request[start..] == "\r\n" {
            break;
        }
    }
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    request
}

fn assert_refused(output: &Output, reason: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(reason),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Build sandboxes can expose an ancestor owned by a uid outside the namespace.
fn ancestry_admits_no_other_writer(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let me = fs::metadata(path).unwrap().uid();
    path.ancestors().skip(1).all(|directory| {
        fs::symlink_metadata(directory).is_ok_and(|info| {
            let sticky_root = info.uid() == 0 && info.mode() & 0o1000 != 0;
            info.is_dir()
                && (info.uid() == 0 || info.uid() == me)
                && (info.mode() & 0o022 == 0 || sticky_root)
        })
    })
}

fn continuity_replies(sessions: Value, members: Value, binding: &str) -> Vec<(String, Value)> {
    [
        sessions,
        json!({"success": true, "data": {"rooms": [
            {"id": "room", "name": "Design", "members": members}
        ]}}),
        json!({"data": {"employees": [{"id": "employee", "sessionId": binding}]}}),
    ]
    .into_iter()
    .map(|value| ("200 OK".into(), value))
    .collect()
}

#[test]
fn continuity_acceptance_keeps_existing_snapshots_and_checks_bindings() {
    let fixture = Fixture::create();
    let sessions = json!([
        {"id": "session", "pinned": true, "pid": 42, "name": "Alex", "mode": "opencode",
         "openCodeConfig": {"continueSession": "thread"}},
        {"id": "stopped", "pinned": true, "name": "Blair"}
    ]);
    let members = json!([{"sessionId": "session", "role": null}]);
    let before = continuity_replies(sessions.clone(), members.clone(), "session");
    let (output, requests) = fixture.run_sequence(before, |cmd| {
        cmd.args(["--persistent-ids", "before"]);
    });
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for (request, route) in requests.iter().zip(["sessions", "chatrooms", "company"]) {
        assert!(request.starts_with(&format!("GET /office/api/v1/{route} ")));
        assert!(
            !request
                .to_ascii_lowercase()
                .contains("x-reverie-parent-session")
        );
        assert!(request.contains("Authorization: Basic "));
    }
    let path = fixture.0.join("persistent-ids-snapshot.json");
    let legacy = json!({
        "sessions": {
            "session": {"name": "Alex", "mode": "opencode", "pinned": true, "alive": true, "thread": "thread"},
            "stopped": {"name": "Blair", "mode": null, "pinned": true, "alive": false, "thread": null}
        },
        "rooms": {"room": {"name": "Design", "members": {"session": null}}},
        "employees": {"employee": "session"}
    });
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
        legacy
    );
    // The previous snapshot writer serialized these same nullable fields.
    fs::write(&path, legacy.to_string()).unwrap();
    let after = continuity_replies(json!({"data": {"sessions": sessions}}), members, "session");
    let (output, _) = fixture.run_sequence(after, |cmd| {
        cmd.args(["--persistent-ids", "after"]);
    });
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("RESULT: PASS"));

    let changed = continuity_replies(
        json!([
            {"id": "session", "pinned": true, "pid": 42, "name": "Alex", "mode": "opencode",
             "openCodeConfig": {"continueSession": "replacement"}},
            {"id": "duplicate", "pid": 43, "name": "Alex"},
            {"id": "stopped", "pid": 44, "name": "Blair"}
        ]),
        json!([]),
        "duplicate",
    );
    let (output, _) = fixture.run_sequence(changed, |cmd| {
        cmd.args(["--persistent-ids", "after"]);
    });
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("FAIL room Design keeps Alex"));
    assert!(stdout.contains("RESULT: 5 FAIL(S)"), "{stdout}");
}

#[test]
fn reads_the_envelope_and_preserves_models_for_all_harnesses() {
    for (mode, fields, argv) in [
        (
            "opencode",
            json!({"openCodeConfig":{"model":"vendor/local"}}),
            vec!["opencode", "--agent", "chat", "--model", "vendor/local"],
        ),
        (
            "codex",
            json!({"codexConfig":{"model":"vendor/local"}}),
            vec!["codex", "--model", "vendor/local"],
        ),
        (
            "claude",
            json!({"model":"vendor/local"}),
            vec!["claude", "--model", "vendor/local"],
        ),
    ] {
        let fixture = Fixture::create();
        let mut session = fields;
        session["mode"] = json!(mode);
        session["id"] = json!("session-123-unique");
        let (output, request) = fixture.run(
            "200 OK",
            json!({"success":true,"data":{"sessions":[{"id":"unrelated"},session]}}),
            |cmd| {
                cmd.args([mode, "--describe"]);
            },
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            json!({"mode":mode,"model":"vendor/local","argv":argv})
        );
        assert!(
            request
                .lines()
                .any(|line| line == "Authorization: Basic dGVzdGVyOmZpeHR1cmU=")
        );
        let request = request.to_ascii_lowercase();
        assert!(request.starts_with("get /office/api/v1/sessions http/"));
        assert!(request.contains("x-reverie-parent-session: session-123\r\n"));
    }
}

#[test]
fn refuses_ambiguous_stale_or_incomplete_selection() {
    let fixture = Fixture::create();
    for (response, reason) in [
        (
            json!([{"id":"session-123-1"},{"id":"session-123-2"}]),
            "cannot uniquely resolve",
        ),
        (
            json!([{"id":"other","mode":"codex"}]),
            "cannot uniquely resolve",
        ),
        (
            json!([{"id":"session-123","mode":"opencode"}]),
            "does not match",
        ),
        (
            json!([{"id":"session-123","mode":"codex","codexConfig":{"model":" "}}]),
            "select a model explicitly",
        ),
        (
            json!({"success":false,"error":"private diagnostic"}),
            "rejected the session lookup",
        ),
    ] {
        let (output, _) = fixture.run("200 OK", response, |cmd| {
            cmd.args(["codex", "--describe"]);
        });
        assert_refused(&output, reason);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private diagnostic"));
    }
}

#[test]
fn rejects_bad_origins_redirects_and_header_injection() {
    let fixture = Fixture::create();
    let output = fixture
        .command("https://user:pass@127.0.0.1")
        .args(["codex", "--describe"])
        .output()
        .unwrap();
    assert_refused(&output, "without embedded credentials");
    let output = fixture
        .command("http://127.0.0.1:1")
        .env("REVERIE_SESSION_ID", "session\nAuthorization: injected")
        .args(["codex", "--describe"])
        .output()
        .unwrap();
    assert_refused(&output, "invalid Reverie session identity");
    let (output, _) = fixture.run("302 Found", json!([]), |cmd| {
        cmd.args(["codex", "--describe"]);
    });
    assert_refused(&output, "redirected to a different origin");
}

#[test]
fn follows_same_origin_redirects_and_preserves_usage_errors() {
    let fixture = Fixture::create();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let head = "HTTP/1.1 301 Moved Permanently\r\nLocation: /office/current\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        serve(stream, head, "");
        let (stream, _) = listener.accept().unwrap();
        let body = r#"[{"id":"session-123","mode":"opencode"}]"#;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        send.send(serve(stream, &head, body)).unwrap();
    });
    let output = fixture
        .command(&url)
        .args(["codex", "--describe"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_refused(&output, "does not match");
    let request = receive.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(request.starts_with("GET /office/current HTTP/"));
    assert!(request.contains("X-Reverie-Parent-Session: session-123\r\n"));
    let output = fixture
        .command(&url)
        .env_remove("REVERIE_SESSION_ID")
        .args(["codex", "--describe"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_refused(&output, "API URL and session identity are required");
}

#[test]
fn office_plans_uses_the_scoped_read_and_preserves_account_json() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::create();
    let identity = fixture.0.join("office-identity");
    let token = format!("fixture.{}", "a".repeat(64));
    fs::write(&identity, &token).unwrap();
    fs::set_permissions(&identity, fs::Permissions::from_mode(0o600)).unwrap();
    let trusted = ancestry_admits_no_other_writer(&identity);
    let name = "Codex & Co";
    let args = ["--office", "plans", "show", name, "--json"];
    if !trusted {
        let output = fixture
            .command("http://127.0.0.1:1")
            .args(args)
            .env("REVERIE_WORKER_IDENTITY_FILE", &identity)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let denial: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(denial["success"], false);
        assert!(
            denial["error"]
                .as_str()
                .unwrap()
                .contains("installed laptop identity")
        );
    }
    let cookie = "q".repeat(43);
    let account = json!({"id":"acct-test","label":name,"pace":{"weekly":20},"extension":"kept"});
    let response = json!({"success":true,"data":{"result":account,"text":"Week 20%"}});
    let (output, requests) = fixture.run_sequence_with_input(
        vec![("200 OK".into(), response)],
        |cmd| {
            cmd.args(args);
            if trusted {
                cmd.env("REVERIE_WORKER_IDENTITY_FILE", &identity);
            } else {
                cmd.arg("--session-stdin")
                    .env_remove("REVERIE_WORKER_IDENTITY_FILE");
            }
        },
        (!trusted).then_some(cookie.as_str()),
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        account
    );
    let request = &requests[0];
    assert!(
        request.starts_with("GET /office/api/v1/plans?view=terminal&name=Codex%20%26%20Co HTTP/")
    );
    if trusted {
        assert!(request.contains(&format!("X-Reverie-Worker-Identity: {token}\r\n")));
    } else {
        assert!(request.contains(&format!("Cookie: reverie_owner={cookie}\r\n")));
        assert!(!request.contains("X-Reverie-Worker-Identity:"));
    }
    assert!(!request.contains("Authorization:"));
}

fn harness_fixture(path: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/harness.rs");
    let output = Command::new("rustc")
        .args(["--edition", "2024"])
        .arg(source)
        .arg("-o")
        .arg(path.join("opencode"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn exec_passes_literal_model_and_owner_marker_to_the_harness() {
    let fixture = Fixture::create();
    harness_fixture(&fixture.0);
    fs::write(
        fixture.0.join(".reverie-instance"),
        r#"{"instance":"./instance.json"}"#,
    )
    .unwrap();
    fs::write(
        fixture.0.join("instance.json"),
        r#"{"id":"agent-1","agent_name":"Fixture","owner_name":"Owner","persona":"Test","data_dir":"memory","role":"CTO"}"#,
    ).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(fixture.0.clone()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    let (output, _) = fixture.run(
        "200 OK",
        json!([{"id":"session-123","mode":"opencode","openCodeConfig":{"model":"vendor/model $(echo literal)"}}]),
        |cmd| { cmd.arg("opencode").env("PATH", path).env("REVERIE_INSTANCE_CONFIG", "missing.json"); },
    );
    assert_eq!(
        output.status.code(),
        Some(37),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!fixture.0.join("memory").exists());
}
