//! Probe the isolated website from its own network namespace.
use std::{
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpStream},
    process::ExitCode,
    time::Duration,
};

pub(super) const MODE: &str = "--check-local-boot";
const TIMEOUT: Duration = Duration::from_millis(600);

fn responds(port: SocketAddr, path: &str, status: &[u8]) -> std::io::Result<bool> {
    let mut stream = TcpStream::connect_timeout(&port, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes())?;
    // One read of the bounded HTTP status line. A partial line can be retried
    // by the next healthcheck without holding the caller or consuming a body.
    let mut reader = BufReader::with_capacity(256, stream);
    let line = reader.fill_buf()?;
    let Some(end) = line.iter().position(|byte| *byte == b'\n') else {
        return Ok(false);
    };
    let code = line[..end]
        .strip_prefix(b"HTTP/1.1 ")
        .or_else(|| line[..end].strip_prefix(b"HTTP/1.0 "));
    Ok(code.is_some_and(|code| code.starts_with(status)))
}

pub(super) fn probe() -> ExitCode {
    let listen = ([127, 0, 0, 1], 3000).into();
    if matches!(responds(listen, "/api/status", b"401 "), Ok(true))
        && matches!(responds(listen, "/api/owner/status", b"200 "), Ok(true))
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn answer(line: &'static [u8], wanted: &[u8]) -> bool {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            client.set_read_timeout(Some(TIMEOUT)).unwrap();
            let mut request = BufReader::new(&mut client);
            let mut header = String::new();
            request.read_line(&mut header).unwrap();
            assert_eq!(header, "GET /api/status HTTP/1.1\r\n");
            while header != "\r\n" {
                header.clear();
                assert_ne!(request.read_line(&mut header).unwrap(), 0);
            }
            client.write_all(line).unwrap();
        });
        let reported = responds(addr, "/api/status", wanted);
        server.join().unwrap();
        reported.unwrap()
    }

    #[test]
    fn only_a_complete_status_line_with_the_expected_code_passes() {
        assert!(answer(b"HTTP/1.1 401 Unauthorized\r\n", b"401 "));
        assert!(answer(b"HTTP/1.1 200 OK\r\n", b"200 "));
        assert!(!answer(b"HTTP/1.1 503 Service Unavailable\r\n", b"200 "));
        assert!(!answer(b"HTTP/1.1 401 Unauthorized", b"401 "));
    }
}
