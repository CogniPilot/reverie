//! Exercise the actual CLI transport and its streaming stdout behavior.
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(6);
const COOKIE: &str = "reverie_owner=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn cli(listener: &TcpListener) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_reverie-backend"))
        .args([
            "--office",
            "terminal",
            "watch",
            "tab-123",
            "--session-stdin",
            "--json",
        ])
        .env_clear()
        .env(
            "REVERIE_API_URL",
            format!("http://{}", listener.local_addr().unwrap()),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(COOKIE.as_bytes())
        .unwrap();
    child
}

fn accept(listener: TcpListener) -> TcpStream {
    let (socket, _) = listener.accept().unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    let mut read = BufReader::new(&socket);
    let mut line = String::new();
    let mut headers = Vec::new();
    loop {
        assert!(read.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        headers.push(line.trim_end().to_ascii_lowercase());
        line.clear();
    }
    assert_eq!(
        headers[0],
        "get /api/sessions/tab-123/terminal/stream http/1.1"
    );
    assert!(headers.contains(&format!("cookie: {COOKIE}")));
    assert!(headers.contains(&"accept: text/event-stream".into()));
    socket
}

fn chunk(socket: &mut TcpStream, bytes: &str) {
    write!(socket, "{:x}\r\n{bytes}\r\n", bytes.len()).unwrap();
}

fn emit_live(listener: TcpListener, printed: Receiver<()>) {
    let mut socket = accept(listener);
    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
    chunk(&mut socket, "event: re");
    chunk(&mut socket, "ady\ndata: {}\n\n");
    chunk(&mut socket, "event: output\ndata: {\"data\":\"live🙂");
    chunk(&mut socket, "\\n\"}\n\n");
    // The server stays open until the test proves the CLI printed live data.
    printed.recv_timeout(WAIT).unwrap();
    socket.write_all(b"0\r\n\r\n").unwrap();
}

fn event(output: &mut impl BufRead) -> Value {
    let mut line = String::new();
    assert!(output.read_line(&mut line).unwrap() > 0);
    serde_json::from_str(&line).unwrap()
}

#[test]
fn watch_flushes_valid_events_before_the_connection_closes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut child = cli(&listener);
    let (printed, seen) = mpsc::channel();
    let server = thread::spawn(move || emit_live(listener, seen));
    let mut output = BufReader::new(child.stdout.take().unwrap());
    assert_eq!(event(&mut output)["event"], "ready");
    let live = event(&mut output);
    assert_eq!(live["event"], "output");
    assert_eq!(live["data"], "live🙂\n");
    printed.send(()).unwrap();
    assert_eq!(event(&mut output)["event"], "closed");
    assert!(child.wait().unwrap().success());
    server.join().unwrap();
}

#[test]
fn watch_requires_owner_access_and_the_event_content_type() {
    for (response, code, error) in [
        (
            "401 Unauthorized\r\nContent-Length: 0\r\n\r\n",
            3,
            "refused",
        ),
        (
            "200 OK\r\nContent-Type: text/html\r\nContent-Length: 0\r\n\r\n",
            4,
            "unavailable",
        ),
        (
            "302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\n\r\n",
            4,
            "unavailable",
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let child = cli(&listener);
        let server = thread::spawn(move || {
            write!(accept(listener), "HTTP/1.1 {response}").unwrap();
        });
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(code));
        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(json["error"]["code"], error);
        server.join().unwrap();
    }
}
