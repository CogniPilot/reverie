//! Sign in through the real CLI transport and reuse the saved session.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

const SESSION: &str = "reverie_owner=sssssssssssssssssssssssssssssssssssssssssss";
const PIPED: &str = "reverie_owner=ppppppppppppppppppppppppppppppppppppppppppp";

struct Reply {
    status: &'static str,
    cookies: &'static [&'static str],
    body: Value,
}

impl Reply {
    fn ok(body: Value) -> Self {
        Self {
            status: "200 OK",
            cookies: &[],
            body,
        }
    }
}

/// One Office address for every command, because a session is saved for its origin.
struct Office {
    listener: TcpListener,
    root: PathBuf,
}

impl Office {
    fn start() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "reverie-sign-in-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { listener, root }
    }

    fn origin(&self) -> String {
        format!("http://{}", self.listener.local_addr().unwrap())
    }

    fn saved(&self) -> PathBuf {
        let port = self.listener.local_addr().unwrap().port();
        self.root
            .join("state/reverie/office-sessions")
            .join(format!("http%3A%2F%2F127.0.0.1%3A{port}"))
    }

    /// Run one command against the scripted replies and return what the Office received.
    fn run(
        &self,
        args: &[&str],
        input: Option<&str>,
        replies: Vec<Reply>,
    ) -> (Output, Vec<String>) {
        self.run_as(None, args, input, replies)
    }

    /// The same command inside an employee session when `session` names one.
    fn run_as(
        &self,
        session: Option<&str>,
        args: &[&str],
        input: Option<&str>,
        replies: Vec<Reply>,
    ) -> (Output, Vec<String>) {
        let listener = self.listener.try_clone().unwrap();
        let office = thread::spawn(move || {
            replies
                .into_iter()
                .map(|reply| serve(accept(&listener), &reply))
                .collect::<Vec<_>>()
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_reverie-backend"));
        match session {
            Some(session) => command.env("REVERIE_SESSION_ID", session),
            None => command.env_remove("REVERIE_SESSION_ID"),
        };
        let mut child = command
            .arg("--office")
            .args(args)
            .env("REVERIE_API_URL", format!("{}/", self.origin()))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("HOME", &self.root)
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1")
            .env_remove("REVERIE_WORKER_IDENTITY_FILE")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = input {
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.as_bytes()).unwrap();
        }
        let output = child.wait_with_output().unwrap();
        let requests = office
            .join()
            .unwrap_or_else(|_| panic!("the Office exchange failed: {output:?}"));
        (output, requests)
    }
}

impl Drop for Office {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Wait a bounded time, so a command that never calls fails the test instead of hanging it.
fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("the command did not call the Office: {error}"),
        }
    }
}

fn serve(mut stream: TcpStream, reply: &Reply) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut request = String::new();
    let mut length = 0;
    loop {
        let start = request.len();
        if reader.read_line(&mut request).unwrap_or(0) == 0 || &request[start..] == "\r\n" {
            break;
        }
        let line = request[start..].to_ascii_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    request.push_str(&String::from_utf8(body).unwrap());
    let body = reply.body.to_string();
    let cookies: String = reply
        .cookies
        .iter()
        .map(|cookie| format!("Set-Cookie: {cookie}\r\n"))
        .collect();
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\n{cookies}Content-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    request
}

fn json_body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn person() -> Reply {
    Reply::ok(json!({"success":true,"data":{"person":{
        "id":"owner","name":"Casey","username":"casey","role":"owner"
    }}}))
}

#[test]
fn login_saves_a_private_session_that_later_commands_use_until_logout() {
    let office = Office::start();
    let origin = office.origin();
    let signed_in = Reply {
        status: "200 OK",
        cookies: &[
            "reverie_owner=sssssssssssssssssssssssssssssssssssssssssss; Max-Age=43200; Path=/; HttpOnly; SameSite=Strict",
            "reverie_owner_device=0d0d0d0d-0000-4000-8000-000000000000.x; Path=/api/owner; HttpOnly",
        ],
        body: json!({"success":true,"data":{"next":"done"}}),
    };

    let (output, requests) = office.run(
        &["login", "--json"],
        Some("casey\ncorrect horse \"battery\" staple\n"),
        vec![signed_in],
    );
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["data"]["signedIn"], true);
    assert!(requests[0].starts_with("POST /api/owner/login HTTP/1.1\r\n"));
    assert!(requests[0].contains(&format!("Origin: {origin}\r\n")));
    assert!(!requests[0].contains("Cookie:") && !requests[0].contains("Authorization:"));
    assert_eq!(
        json_body(&requests[0]),
        json!({"username":"casey","password":"correct horse \"battery\" staple"})
    );
    let saved = office.saved();
    assert_eq!(fs::read_to_string(&saved).unwrap(), format!("{SESSION}\n"));
    assert_eq!(fs::metadata(&saved).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(saved.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );

    let (output, requests) = office.run(&["whoami", "--json"], None, vec![person()]);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["data"]["username"], "casey");
    assert!(requests[0].starts_with("GET /api/office/me HTTP/1.1\r\n"));
    assert!(requests[0].contains(&format!("Cookie: {SESSION}\r\n")));

    let (output, requests) =
        office.run(&["whoami", "--session-stdin"], Some(PIPED), vec![person()]);
    assert!(output.status.success(), "{output:?}");
    assert!(requests[0].contains(&format!("Cookie: {PIPED}\r\n")));
    assert!(!requests[0].contains(SESSION));

    let expired = Reply {
        status: "401 Unauthorized",
        cookies: &[],
        body: json!({"success":false,"error":"Sign in first"}),
    };
    let (output, _) = office.run(&["whoami"], None, vec![expired]);
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Run reverie login"));

    // An employee session on the same account never borrows the person's session.
    let (output, requests) = office.run_as(Some("session-123"), &["whoami"], None, Vec::new());
    assert_eq!(output.status.code(), Some(3));
    assert!(requests.is_empty());
    let (output, requests) = office.run_as(
        Some("session-123"),
        &["login"],
        Some("casey\npassword\n"),
        Vec::new(),
    );
    assert_eq!(output.status.code(), Some(3));
    assert!(requests.is_empty() && saved.exists());

    let (output, requests) = office.run(
        &["logout"],
        None,
        vec![Reply::ok(json!({"success":true,"data":{"signedOut":true}}))],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(requests[0].starts_with("POST /api/owner/logout HTTP/1.1\r\n"));
    assert!(requests[0].contains(&format!("Cookie: {SESSION}\r\n")));
    assert!(requests[0].contains(&format!("Origin: {origin}\r\n")));
    assert!(!saved.exists());

    let (output, requests) = office.run(&["whoami"], None, Vec::new());
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Run reverie login"));
    assert!(requests.is_empty());
}

#[test]
fn a_refused_login_reports_the_office_reason_and_saves_nothing() {
    let office = Office::start();
    let refused = Reply {
        status: "401 Unauthorized",
        cookies: &[],
        body: json!({"success":false,"error":"Wrong credentials"}),
    };
    let (output, _) = office.run(&["login"], Some("casey\nwrong\n"), vec![refused]);
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "reverie: Wrong credentials\n"
    );
    assert!(!office.saved().exists());

    let (output, requests) = office.run(&["login", "--session-stdin"], Some(PIPED), Vec::new());
    assert_eq!(output.status.code(), Some(2));
    assert!(requests.is_empty());
}
