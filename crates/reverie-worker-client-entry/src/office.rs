//! Run Office commands over a boxed laptop's Office connection.
use bytes::Bytes;
use http::{Request, Uri};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use reverie_http::{BoxStream, TimedIo, http1_builder, platform_tls, send_response};
use reverie_office_cli::{
    BOXED_CALLBACK_BYTES, CHAT_WAKE_WINDOW_SECONDS, COMPACT_FINISHED, ChatContextEvent, ChatWake,
    OfficeRequest, Origin, ReadError, chat_context, chat_wake, compaction_callback,
    provider_callback, status_callback,
};
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};
use tokio::net::TcpStream;

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn commands(args: &[OsString]) -> Option<ExitCode> {
    if matches!(args, [group, help] if group == "worker-callback" && (help == "--help" || help == "-h"))
    {
        println!(
            "Usage: reverie worker-callback <hook-event|status-telemetry|chat-wake|chat-context|session-brief>"
        );
        return Some(ExitCode::SUCCESS);
    }
    if matches!(args, [group, action] if group == "worker-callback" && action == "chat-wake") {
        return Some(with_origin(wait_chat_wake));
    }
    if let [group, action, options @ ..] = args
        && group == "worker-callback"
        && action == "hook-event"
    {
        return Some(hook_callback(options));
    }
    if let [group, action, options @ ..] = args
        && group == "worker-callback"
        && action == "status-telemetry"
    {
        return Some(status_telemetry(options));
    }
    if let [group, action, event] = args
        && group == "worker-callback"
        && action == "chat-context"
    {
        let Some(event) = event.to_str().and_then(ChatContextEvent::parse) else {
            return Some(ExitCode::FAILURE);
        };
        return Some(with_origin(|origin| emit_chat_context(origin, event)));
    }
    let command = office_arguments(args)?;
    Some(with_origin(|origin| {
        reverie_office_cli::entry(command.iter().cloned(), origin, read, None, None)
    }))
}

fn wait_chat_wake(origin: Origin<'_>) -> ExitCode {
    let Ok(generation) = env::var("REVERIE_HOOK_GENERATION") else {
        return ExitCode::SUCCESS;
    };
    if crate::install::read_bounded(BOXED_CALLBACK_BYTES, Duration::from_secs(2)).is_err() {
        return ExitCode::SUCCESS;
    }
    let deadline = Instant::now() + Duration::from_secs(u64::from(CHAT_WAKE_WINDOW_SECONDS));
    while Instant::now() < deadline {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(25));
        match chat_wake(origin, &generation, |request| {
            read_with(request, timeout, BOXED_CALLBACK_BYTES)
        }) {
            Ok(ChatWake::Wake) => {
                eprintln!(
                    "Reverie: new chat messages are waiting. Read them with reverie agent chat read."
                );
                return ExitCode::from(2);
            }
            Ok(ChatWake::Covered | ChatWake::Closed)
            | Err(ReadError::Status(400 | 401 | 403 | 404 | 405 | 501))
            | Err(ReadError::Api(400 | 401 | 403 | 404 | 405 | 501, _)) => break,
            Ok(ChatWake::Wait) | Err(_) => std::thread::sleep(Duration::from_secs(2)),
        }
    }
    ExitCode::SUCCESS
}

fn emit_chat_context(origin: Origin<'_>, event: ChatContextEvent) -> ExitCode {
    if crate::install::read_bounded(BOXED_CALLBACK_BYTES, Duration::from_secs(2)).is_ok()
        && let Ok(Some(context)) = chat_context(origin, event, |request| {
            read_with(request, Duration::from_secs(3), BOXED_CALLBACK_BYTES)
        })
    {
        let _ = writeln!(io::stdout().lock(), "{context}");
    }
    ExitCode::SUCCESS
}

pub(super) fn session_brief() -> ExitCode {
    with_origin(brief)
}

fn with_origin(run: impl FnOnce(Origin<'_>) -> ExitCode) -> ExitCode {
    let api_url = env::var("REVERIE_API_URL").unwrap_or_default();
    let identity_file = env::var_os("REVERIE_WORKER_IDENTITY_FILE");
    let session_id = env::var("REVERIE_SESSION_ID").ok();
    run(Origin::Worker {
        api_url: api_url.trim(),
        session_id: session_id.as_deref(),
        identity_file: identity_file.as_deref().map(Path::new),
    })
}

fn brief(origin: Origin<'_>) -> ExitCode {
    reverie_office_cli::entry(
        ["journal", "brief", "--hook-event", "SessionStart"]
            .into_iter()
            .map(OsString::from),
        origin,
        |request| read_with(request, Duration::from_secs(4), BOXED_CALLBACK_BYTES),
        None,
        None,
    )
}

fn hook_callback(options: &[OsString]) -> ExitCode {
    if matches!(options, [flag] if flag == "--help" || flag == "-h") {
        println!("Usage: reverie worker-callback hook-event --event <name>");
        return ExitCode::SUCCESS;
    }
    let event = match options {
        [flag, event] if flag == "--event" => event.to_str(),
        [option] => option
            .to_str()
            .and_then(|option| option.strip_prefix("--event=")),
        _ => None,
    };
    if event == Some(COMPACT_FINISHED) {
        return with_origin(compact);
    }
    match event {
        Some(event) => with_origin(|origin| report_hook(origin, event)),
        None => {
            eprintln!("Usage: reverie worker-callback hook-event --event <name>");
            ExitCode::FAILURE
        }
    }
}

fn report_hook(origin: Origin<'_>, event: &str) -> ExitCode {
    let result = report_input().and_then(|(generation, input)| {
        provider_callback(origin, &generation, event, &input, |request| {
            read_with(request, Duration::from_secs(5), BOXED_CALLBACK_BYTES)
        })
    });
    if result.is_ok() {
        return ExitCode::SUCCESS;
    }
    eprintln!("Worker callback unconfirmed; inspect the current session");
    ExitCode::FAILURE
}

fn report_input() -> Result<(String, Vec<u8>), ReadError> {
    let generation = env::var("REVERIE_HOOK_GENERATION").map_err(|_| ReadError::Unavailable)?;
    Ok((generation, callback_stdin()?))
}

fn callback_stdin() -> Result<Vec<u8>, ReadError> {
    crate::install::read_bounded(BOXED_CALLBACK_BYTES, Duration::from_secs(2))
        .map_err(|_| ReadError::Unavailable)
}

fn status_telemetry(options: &[OsString]) -> ExitCode {
    match options {
        [] => with_origin(report_status),
        [flag] if flag == "--help" || flag == "-h" => {
            println!("Usage: reverie worker-callback status-telemetry");
            ExitCode::SUCCESS
        }
        _ => ExitCode::FAILURE,
    }
}

fn report_status(origin: Origin<'_>) -> ExitCode {
    let result = (|| {
        let generation = match env::var("REVERIE_HOOK_GENERATION") {
            Ok(generation) => Some(generation),
            Err(env::VarError::NotPresent) => None,
            Err(_) => return Err(ReadError::Unavailable),
        };
        status_callback(
            origin,
            generation.as_deref(),
            &callback_stdin()?,
            |request| read_with(request, Duration::from_secs(5), BOXED_CALLBACK_BYTES),
        )
    })();
    match result {
        Ok(Some(footer)) if writeln!(io::stdout().lock(), "{footer}").is_ok() => ExitCode::SUCCESS,
        Ok(None) => ExitCode::SUCCESS,
        _ => {
            eprintln!("Worker callback unconfirmed; inspect the current session");
            ExitCode::FAILURE
        }
    }
}

fn compact(origin: Origin<'_>) -> ExitCode {
    let managed = super::managed_claude_brief();
    let result = report_input().and_then(|(generation, input)| {
        compaction_callback(origin, generation, &input, |request| {
            let timeout = if managed { 3 } else { 5 };
            read_with(request, Duration::from_secs(timeout), BOXED_CALLBACK_BYTES)
        })
    });
    if managed && result.is_ok() {
        return brief(origin);
    }
    match result {
        Ok(Some(context)) if writeln!(io::stdout().lock(), "{context}").is_ok() => {
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        _ => {
            eprintln!("Worker compaction report unconfirmed");
            ExitCode::FAILURE
        }
    }
}

fn office_arguments(args: &[OsString]) -> Option<&[OsString]> {
    let office = args.first().is_some_and(|arg| arg == "office");
    let args = if office { &args[1..] } else { args };
    match args {
        [agent, group, action, ..]
            if agent == "agent" && group == "journal" && action == "brief" =>
        {
            Some(&args[1..])
        }
        [group, action, ..] if group == "journal" && action == "brief" => Some(args),
        [group, ..] if group == "plans" || group == "chat" || (office && group == "board") => {
            Some(args)
        }
        [group, action, ..] if group == "board" && action == "show" => Some(args),
        [group, action, ..]
            if group == "board"
                && (action == "card"
                    || action == "issue"
                    || action == "track"
                    || action == "decision"
                    || action == "notes"
                    || action == "import"
                    || action == "schedule") =>
        {
            Some(args)
        }
        _ => None,
    }
}

fn read(request: OfficeRequest<'_>) -> Result<String, ReadError> {
    let timeout = request
        .extended_timeout_seconds()
        .map_or(TIMEOUT, Duration::from_secs);
    read_with(request, timeout, MAX_RESPONSE_BYTES)
}

fn read_with(
    request: OfficeRequest<'_>,
    timeout: Duration,
    response_bytes: usize,
) -> Result<String, ReadError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ReadError::Unavailable)?;
    runtime.block_on(async {
        tokio::time::timeout(timeout, exchange(request, timeout, response_bytes))
            .await
            .map_err(|_| ReadError::Unavailable)?
    })
}

async fn exchange(
    input: OfficeRequest<'_>,
    timeout: Duration,
    response_bytes: usize,
) -> Result<String, ReadError> {
    let uri: Uri = input.url.parse().map_err(|_| ReadError::Unavailable)?;
    let authority = uri.authority().ok_or(ReadError::Unavailable)?;
    let stream = socket(&uri).await?;
    let (mut sender, connection) = http1_builder()
        .handshake(TokioIo::new(TimedIo::new(stream, timeout, 0)))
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
            let bytes = Limited::new(reply.into_body(), response_bytes)
                .collect()
                .await
                .map_err(|_| ReadError::Unavailable);
            bytes.and_then(|body| {
                String::from_utf8(body.to_bytes().to_vec()).map_err(|_| ReadError::Unavailable)
            })
        }
        Ok(reply)
            if input.body.is_some() || uri.path() == reverie_office_cli::JOURNAL_BRIEF_PATH =>
        {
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

async fn socket(uri: &Uri) -> Result<BoxStream, ReadError> {
    let host = uri
        .host()
        .ok_or(ReadError::Unavailable)?
        .trim_matches(['[', ']']);
    let (secure, default_port) = match uri.scheme_str() {
        Some("https") => (true, 443),
        Some("http") => (false, 80),
        _ => return Err(ReadError::Unavailable),
    };
    let stream = TcpStream::connect((host, uri.port_u16().unwrap_or(default_port)))
        .await
        .map_err(|_| ReadError::Unavailable)?;
    if secure {
        platform_tls(host, stream)
            .await
            .map_err(|_| ReadError::Unavailable)
    } else {
        Ok(Box::new(stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn selects_native_board_commands() {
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
            (
                &["board", "notes", "show-focus", "employee-casey"][..],
                true,
            ),
            (&["board", "--help"][..], false),
        ] {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            assert_eq!(office_arguments(&args).is_some(), expected, "{args:?}");
        }
    }

    #[test]
    fn only_the_migrated_journal_command_goes_to_the_native_reader() {
        let args =
            ["agent", "journal", "brief", "--hook-event", "SessionStart"].map(OsString::from);
        assert_eq!(office_arguments(&args), Some(&args[1..]));
        let args = ["agent", "journal", "recall", "rules"].map(OsString::from);
        assert_eq!(office_arguments(&args), None);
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
