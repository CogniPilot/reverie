use super::*;
use std::{
    io::{Read, Write},
    os::unix::net::UnixListener,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn an_expired_cutover_budget_refuses_before_connect_and_preserves_the_initial_bound() {
    let fixture = Fixture::new();
    let mut engine = fixture.engine();
    let initial = Instant::now() + Duration::from_secs(5);
    engine.restrict_initial_website(initial).unwrap();
    let expired = Instant::now();
    let error = engine
        .within_cutover(expired, || {
            let outside = thread::scope(|scope| scope.spawn(|| engine.deadline()).join().unwrap());
            assert_eq!(outside, Some(initial));
            engine.stop(&"a".repeat(64))
        })
        .unwrap_err();
    assert_eq!(error.code(), "DEPLOYMENT_OPERATION_DEADLINE");
    assert!(!error.outcome_unknown());
    assert_eq!(engine.deadline(), Some(initial));
    fixture.listener.set_nonblocking(true).unwrap();
    assert_eq!(
        fixture.listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn optional_container_observation_keeps_refusal_and_incomplete_responses_unknown() {
    for (status, body, length, accepted) in [
        ("404 Not Found", r#"{"message":"gone"}"#, None, true),
        ("200 OK", r#"{"Id":"recorded"}"#, None, true),
        ("200 OK", "null", None, false),
        ("403 Refused", r#"{"message":"not found"}"#, None, false),
        ("500 Refused", r#"{"message":"not found"}"#, None, false),
        (
            "404 Not Found",
            r#"{"message":"gone","foreign":true}"#,
            None,
            false,
        ),
        ("404 Not Found", r#"{"message":"gone"}"#, Some(100), false),
        ("404 Not Found", r#"{"message":false}"#, None, false),
    ] {
        let fixture = Fixture::new();
        let listener = fixture.listener.try_clone().unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(move || {
                let mut stream = accept(&listener);
                assert!(
                    read_head(&mut stream)
                        .starts_with(b"GET /containers/recorded/json HTTP/1.1\r\n")
                );
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length:{}\r\nConnection:close\r\n\r\n{body}",
                    length.unwrap_or(body.len())
                )
                .unwrap();
            });
            let result = fixture.engine().request_with_policy(
                "GET",
                "/containers/recorded/json",
                None,
                Duration::from_secs(2),
                nix::unistd::getuid().as_raw(),
                ReplyPolicy::ContainerOrAbsent,
            );
            assert_eq!(result.is_ok(), accepted, "{status} {body}");
            server.join().unwrap();
        });
    }
}
#[test]
fn old_container_absence_requires_complete_authenticated_404_not_error_text() {
    for (status, body, length, accepted) in [
        ("404 Not Found", r#"{"message":"gone"}"#, None, true),
        ("200 OK", r#"{"message":"not found"}"#, None, false),
        ("500 Refused", r#"{"message":"not found"}"#, None, false),
        (
            "404 Not Found",
            r#"{"message":"gone","foreign":true}"#,
            None,
            false,
        ),
        ("404 Not Found", "", None, false),
        ("404 Not Found", r#"{"message":"gone"}"#, Some(100), false),
        ("404 Not Found", r#"{"message":false}"#, None, false),
    ] {
        let fixture = Fixture::new();
        let listener = fixture.listener.try_clone().unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(move || {
                let mut stream = accept(&listener);
                assert!(read_head(&mut stream).starts_with(
                    format!("GET /containers/{}/json HTTP/1.1\r\n", "a".repeat(64)).as_bytes()
                ));
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length:{}\r\nConnection:close\r\n\r\n{body}",
                    length.unwrap_or(body.len())
                )
                .unwrap();
            });
            let result = fixture.engine().request_with_policy(
                "GET",
                &format!("/containers/{}/json", "a".repeat(64)),
                None,
                Duration::from_secs(2),
                nix::unistd::getuid().as_raw(),
                ReplyPolicy::AbsentContainer,
            );
            assert_eq!(result.is_ok(), accepted, "status {status}, body {body}");
            server.join().unwrap();
        });
    }
    let fixture = Fixture::new();
    assert_eq!(
        fixture
            .engine()
            .require_absent_container("name/or?selector")
            .unwrap_err()
            .code(),
        "DEPLOYMENT_CANONICAL_ID_REQUIRED"
    );
}
struct Fixture {
    directory: PathBuf,
    listener: UnixListener,
}
impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "dep-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let listener = UnixListener::bind(directory.join("s")).unwrap();
        Self {
            directory,
            listener,
        }
    }
    fn engine(&self) -> Engine {
        Engine::new(&self.directory.join("s")).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
fn read_head(stream: &mut std::os::unix::net::UnixStream) -> Vec<u8> {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
        assert!(bytes.len() < 8192);
    }
    bytes
}
fn accept(listener: &UnixListener) -> std::os::unix::net::UnixStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "fixture connection absent"
                );
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => panic!("fixture accept: {error}"),
        }
    }
}
fn status(listener: &UnixListener) {
    let mut stream = accept(listener);
    let head = read_head(&mut stream);
    assert!(head.starts_with(b"GET /containers/known/json HTTP/1.1\r\n"));
    stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length:11\r\nConnection:close\r\n\r\n{\"ok\":true}")
        .unwrap();
}
fn request(
    engine: &Engine,
    method: &str,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<Value> {
    engine.json_with_policy(method, path, body, timeout, nix::unistd::getuid().as_raw())
}
#[test]
fn response_timeout_closes_actual_connection_before_later_status() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let (release, released) = mpsc::channel();
    let (closed, closure) = mpsc::channel();
    thread::scope(|scope| {
        let server = scope.spawn(move || {
            let mut stream = accept(&listener);
            assert!(
                read_head(&mut stream).starts_with(b"POST /containers/known/start HTTP/1.1\r\n")
            );
            released.recv_timeout(Duration::from_secs(3)).unwrap();
            let mut byte = [0];
            assert_eq!(
                stream.read(&mut byte).unwrap(),
                0,
                "timed-out sender must close its socket"
            );
            closed.send(()).unwrap();
            status(&listener);
        });
        let engine = fixture.engine();
        let error = request(
            &engine,
            "POST",
            "/containers/known/start",
            None,
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert_eq!(error.code(), "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN");
        release.send(()).unwrap();
        closure
            .recv_timeout(Duration::from_secs(1))
            .expect("socket must settle without polling the Engine runtime again");
        assert_eq!(
            request(
                &engine,
                "GET",
                "/containers/known/json",
                None,
                Duration::from_secs(3)
            )
            .unwrap(),
            serde_json::json!({"ok":true})
        );
        server.join().unwrap();
    });
}
#[test]
fn request_backpressure_timeout_never_resumes_body_on_next_call() {
    let fixture = Fixture::new();
    let listener = fixture.listener.try_clone().unwrap();
    let (release, released) = mpsc::channel();
    let (closed, closure) = mpsc::channel();
    thread::scope(|scope| {
        let server = scope.spawn(move || {
            let mut stream = accept(&listener);
            assert!(read_head(&mut stream).starts_with(b"POST /containers/create HTTP/1.1\r\n"));
            released.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut remaining = Vec::new();
            stream.read_to_end(&mut remaining).unwrap();
            assert!(
                remaining.len() < 2 * 1024 * 1024,
                "timed-out driver must not complete pending body"
            );
            closed.send(()).unwrap();
            status(&listener);
        });
        let engine = fixture.engine();
        let body = serde_json::json!({"fixture":"x".repeat(2 * 1024 * 1024)});
        let error = request(
            &engine,
            "POST",
            "/containers/create",
            Some(&body),
            Duration::from_millis(750),
        )
        .unwrap_err();
        assert_eq!(error.code(), "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN");
        release.send(()).unwrap();
        closure
            .recv_timeout(Duration::from_secs(1))
            .expect("body socket must settle without polling the Engine runtime again");
        assert_eq!(
            request(
                &engine,
                "GET",
                "/containers/known/json",
                None,
                Duration::from_secs(3)
            )
            .unwrap()["ok"],
            true
        );
        server.join().unwrap();
    });
}
#[test]
fn a_log_stream_keeps_standard_output_only_and_survives_a_cut_frame() {
    let mut stream = Vec::new();
    for (kind, text) in [(1_u8, "{\"ok\":"), (2, "warning\n"), (1, "true}\n")] {
        stream.extend_from_slice(&[kind, 0, 0, 0]);
        stream.extend_from_slice(&u32::try_from(text.len()).unwrap().to_be_bytes());
        stream.extend_from_slice(text.as_bytes());
    }
    assert_eq!(log_output(&stream, LogChannel::Output), "{\"ok\":true}\n");
    assert_eq!(log_output(&stream, LogChannel::Error), "warning\n");
    stream.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 99, b'x']);
    assert_eq!(log_output(&stream, LogChannel::Output), "{\"ok\":true}\nx");
    assert_eq!(log_output(&stream, LogChannel::Error), "warning\n");
    assert_eq!(log_output(&[1, 0, 0], LogChannel::Output), "");
}
/// An Engine archive of one path: `entries` are (name, type, content).
fn archive(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, kind, content) in entries {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(*kind);
        header.set_mode(0o444);
        header.set_size(u64::try_from(content.len()).unwrap());
        builder.append_data(&mut header, name, *content).unwrap();
    }
    builder.into_inner().unwrap()
}
#[test]
fn an_archive_read_gives_the_text_of_its_one_regular_file_and_nothing_else() {
    let text = br#"{"workerImageId":"sha256:aa"}"#;
    assert_eq!(
        archived_text(&archive(&[(
            "boxed-runtime.json",
            tar::EntryType::Regular,
            text
        )]))
        .unwrap(),
        String::from_utf8_lossy(text)
    );
    let large = vec![b'a'; (1 << 20) + 1];
    for refused in [
        Vec::new(),
        b"not a tar archive".to_vec(),
        archive(&[("reverie", tar::EntryType::Directory, b"")]),
        archive(&[("boxed-runtime.json", tar::EntryType::Symlink, b"")]),
        archive(&[("boxed-runtime.json", tar::EntryType::Regular, &[0xff, 0xfe])]),
        archive(&[("boxed-runtime.json", tar::EntryType::Regular, &large)]),
    ] {
        assert_eq!(
            archived_text(&refused).unwrap_err().code(),
            "DEPLOYMENT_ENGINE_METADATA_INVALID"
        );
    }
}
#[test]
fn a_file_read_takes_the_archive_or_the_authenticated_absence_and_no_other_reply() {
    let found = archive(&[("boxed-runtime.json", tar::EntryType::Regular, b"{}")]);
    for (status, body, expected) in [
        ("200 OK", found.as_slice(), Some(Value::String("{}".into()))),
        (
            "404 Not Found",
            br#"{"message":"Could not find the file"}"#.as_slice(),
            Some(Value::Null),
        ),
        ("404 Not Found", b"gone".as_slice(), None),
        ("500 Refused", br#"{"message":"failed"}"#.as_slice(), None),
        ("200 OK", b"{}".as_slice(), None),
    ] {
        let fixture = Fixture::new();
        let listener = fixture.listener.try_clone().unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(move || {
                let mut stream = accept(&listener);
                assert!(read_head(&mut stream).starts_with(
                    b"GET /containers/known/archive?path=/etc/reverie/boxed-runtime.json HTTP/1.1\r\n"
                ));
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length:{}\r\nConnection:close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body).unwrap();
            });
            let result = fixture.engine().request_with_policy(
                "GET",
                "/containers/known/archive?path=/etc/reverie/boxed-runtime.json",
                None,
                Duration::from_secs(2),
                nix::unistd::getuid().as_raw(),
                ReplyPolicy::FileOrAbsent,
            );
            assert_eq!(result.ok(), expected, "{status}");
            server.join().unwrap();
        });
    }
}
