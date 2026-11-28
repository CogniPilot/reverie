//! A stand-in for llama-server: it listens on the `--host` socket, answers `GET /health` with 503
//! while it "loads" and 200 afterwards, and answers every other request with a fixed reply.
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const REPLY: &str = "synthetic model reply";

/// Runs the stand-in. With `REVERIE_FIXTURE_FAIL=model` its first start exits at once.
pub(super) fn run(args: &[String], state: &Path) -> ExitCode {
    let mut starts = OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("model.starts"))
        .unwrap();
    writeln!(starts, "{}", std::process::id()).unwrap();
    let crashed = state.join("model.crashed");
    if std::env::var("REVERIE_FIXTURE_FAIL").is_ok_and(|fail| fail == "model") && !crashed.exists()
    {
        fs::write(crashed, "").unwrap();
        return ExitCode::from(42);
    }
    let host = args
        .iter()
        .position(|arg| arg == "--host")
        .map(|at| args[at + 1].clone())
        .unwrap();
    let listener = UnixListener::bind(host).unwrap();
    let loaded = Arc::new(AtomicBool::new(false));
    let load = std::env::var("REVERIE_FIXTURE_MODEL_LOAD_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let flag = Arc::clone(&loaded);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(load));
        flag.store(true, Ordering::SeqCst);
    });
    for stream in listener.incoming().flatten() {
        let loaded = Arc::clone(&loaded);
        std::thread::spawn(move || answer(stream, loaded.load(Ordering::SeqCst)));
    }
    ExitCode::SUCCESS
}

fn answer(stream: UnixStream, loaded: bool) {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    if reader.read_line(&mut request).is_err() {
        return;
    }
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|read| read > 2) {
        header.clear();
    }
    let (status, body) = if !request.starts_with("GET /health ") {
        ("200 OK", REPLY)
    } else if loaded {
        ("200 OK", "{\"status\":\"ok\"}")
    } else {
        ("503 Service Unavailable", "{\"error\":\"Loading model\"}")
    };
    let _ = write!(
        reader.get_mut(),
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}
