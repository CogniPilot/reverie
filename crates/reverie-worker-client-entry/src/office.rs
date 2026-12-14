//! Run Office commands over a boxed laptop's HTTP connection.
use bytes::Bytes;
use http::{Request, Uri};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use reverie_http::{TimedIo, http1_builder, send_response};
use reverie_office_cli::{OfficeRequest, Origin, ReadError};
use std::{env, ffi::OsString, path::Path, process::ExitCode, time::Duration};
use tokio::net::TcpStream;

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn commands(args: &[OsString]) -> Option<ExitCode> {
    let command = office_arguments(args)?;
    let api_url = env::var("REVERIE_API_URL").unwrap_or_default();
    let api_url = api_url.trim();
    if !api_url.is_empty() && !api_url.starts_with("http://") {
        // Existing HTTPS installations retain their worker transport until
        // the Office certificate is available to this native client.
        return None;
    }
    let identity_file = env::var_os("REVERIE_WORKER_IDENTITY_FILE");
    let session_id = env::var("REVERIE_SESSION_ID").ok();
    Some(reverie_office_cli::entry(
        command.iter().cloned(),
        Origin::Worker {
            api_url,
            session_id: session_id.as_deref(),
            identity_file: identity_file.as_deref().map(Path::new),
        },
        read,
    ))
}

fn office_arguments(args: &[OsString]) -> Option<&[OsString]> {
    let office = args.first().is_some_and(|arg| arg == "office");
    let args = if office { &args[1..] } else { args };
    match args {
        [group, ..] if group == "plans" || group == "chat" || (office && group == "board") => {
            Some(args)
        }
        [group, action, ..] if group == "board" && action == "show" => Some(args),
        [group, action, ..]
            if group == "board"
                && (action == "card"
                    || action == "issue"
                    || action == "track"
                    || action == "decision") =>
        {
            Some(args)
        }
        _ => None,
    }
}

fn read(request: OfficeRequest<'_>) -> Result<String, ReadError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ReadError::Unavailable)?;
    runtime.block_on(async {
        tokio::time::timeout(TIMEOUT, exchange(request))
            .await
            .map_err(|_| ReadError::Unavailable)?
    })
}

async fn exchange(input: OfficeRequest<'_>) -> Result<String, ReadError> {
    let uri: Uri = input.url.parse().map_err(|_| ReadError::Unavailable)?;
    let authority = uri.authority().ok_or(ReadError::Unavailable)?;
    let stream = TcpStream::connect((authority.host(), authority.port_u16().unwrap_or(80)))
        .await
        .map_err(|_| ReadError::Unavailable)?;
    let (mut sender, connection) = http1_builder()
        .handshake(TokioIo::new(TimedIo::new(Box::new(stream), TIMEOUT, 0)))
        .await
        .map_err(|_| ReadError::Unavailable)?;

    let mut request = Request::builder()
        .method(input.method.as_str())
        .uri(uri.path_and_query().ok_or(ReadError::Unavailable)?.as_str())
        .header("Host", authority.as_str())
        .header("Accept", "application/json")
        .header("Accept-Encoding", "identity")
        .header("Connection", "close");
    for (name, value) in input.headers {
        request = request.header(*name, value.as_str());
    }
    if input.body.is_some() {
        request = request.header("Content-Type", "application/json");
    }
    let request = request
        .body(Full::new(Bytes::copy_from_slice(
            input.body.unwrap_or_default().as_bytes(),
        )))
        .map_err(|_| ReadError::Unavailable)?;
    let driver = tokio::spawn(connection);
    let reply = send_response(&mut sender, request, false).await;
    let result = match reply {
        Ok(reply) if reply.status().is_success() => {
            let bytes = Limited::new(reply.into_body(), MAX_RESPONSE_BYTES)
                .collect()
                .await
                .map_err(|_| ReadError::Unavailable);
            bytes.and_then(|body| {
                String::from_utf8(body.to_bytes().to_vec()).map_err(|_| ReadError::Unavailable)
            })
        }
        Ok(reply) if input.body.is_some() => {
            let status = reply.status().as_u16();
            let body = Limited::new(reply.into_body(), 8192).collect().await.ok();
            let detail = body
                .map(http_body_util::Collected::to_bytes)
                .unwrap_or_default();
            Err(ReadError::from_response(
                status,
                std::str::from_utf8(&detail).unwrap_or_default(),
            ))
        }
        Ok(reply) => Err(ReadError::Status(reply.status().as_u16())),
        Err(_) => Err(ReadError::Unavailable),
    };
    driver.abort();
    let _ = driver.await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn selects_native_cards_tracking_and_decisions() {
        for (args, expected) in [
            (&["board", "show", "--mine"][..], true),
            (&["board", "card", "show", "i-1"][..], true),
            (&["office", "board", "--help"][..], true),
            (&["board", "card", "--help"][..], true),
            (&["board", "track", "review", "i-1", "abcdef0"][..], true),
            (&["board", "card", "add", "--title", "new card"][..], true),
            (
                &["board", "issue", "set", "i-1", "--scale", "hour"][..],
                true,
            ),
            (&["board", "issue", "move", "i-1", "done"][..], true),
            (&["board", "card", "tag", "i-1", "ready"][..], true),
            (&["board", "decision", "choose"][..], true),
            (&["board", "--help"][..], false),
        ] {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            assert_eq!(office_arguments(&args).is_some(), expected, "{args:?}");
        }
    }

    #[test]
    fn sends_only_the_scoped_headers_and_never_follows_a_redirect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let next = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/api/v1/plans?view=terminal",
            listener.local_addr().unwrap()
        );
        let target = next.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            let request = BufReader::new(&mut stream)
                .lines()
                .map(|line| line.unwrap())
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>();
            write!(stream, "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target}/capture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            request.join("\r\n") + "\r\n"
        });
        let result = read(OfficeRequest {
            method: reverie_office_cli::RequestMethod::Get,
            url: &url,
            headers: &[
                ("X-Reverie-Parent-Session", "session-1".into()),
                ("X-Reverie-Worker-Identity", "fixture".into()),
            ],
            body: None,
        });
        assert!(matches!(result, Err(ReadError::Status(307))));
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /api/v1/plans?view=terminal http/"));
        assert!(request.contains("x-reverie-parent-session: session-1\r\n"));
        assert!(request.contains("x-reverie-worker-identity: fixture\r\n"));
        assert!(!request.contains("authorization:"));
        next.set_nonblocking(true).unwrap();
        assert_eq!(
            next.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
