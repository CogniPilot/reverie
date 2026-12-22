use super::*;
use futures_util::{SinkExt, StreamExt};
use hyper::header::{ORIGIN, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_EXTENSIONS, SEC_WEBSOCKET_KEY};
use tokio::time::{Duration, timeout};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        protocol::{CloseFrame, Role, frame::coding::CloseCode},
    },
};

const PATH: &str = "/ws/sessions/fixture/terminal";
const CONSOLE_PROOF: &str = "https://office.example.test";

async fn terminal_console(stream: DuplexStream) {
    let service = service_fn(|mut request: Request<Incoming>| async move {
        assert!(!request.headers().contains_key(SEC_WEBSOCKET_EXTENSIONS));
        assert_eq!(request.headers()[terminal_socket::OUTPUT_FORMAT], "utf16le");
        if request
            .headers()
            .get(ORIGIN)
            .is_none_or(|origin| origin != CONSOLE_PROOF)
        {
            let mut reply = text("denied by console");
            *reply.status_mut() = StatusCode::FORBIDDEN;
            return Ok::<_, Infallible>(reply);
        }
        assert_eq!(
            request.headers()[SEC_WEBSOCKET_KEY],
            "dGhlIHNhbXBsZSBub25jZQ=="
        );
        let upgrade = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let io = TokioIo::new(upgrade.await.unwrap());
            let mut console = WebSocketStream::from_raw_socket(io, Role::Server, None).await;
            console
                .send(Message::Ping(b"private".as_slice().into()))
                .await
                .unwrap();
            assert!(
                matches!(console.next().await, Some(Ok(Message::Pong(data))) if data.as_ref() == b"private")
            );
            console.send(Message::text("ready")).await.unwrap();
            assert_eq!(
                console.next().await.unwrap().unwrap(),
                Message::text("typed")
            );
            let mut binary = b"reverie-terminal-output\0".to_vec();
            binary.extend("terminal output".encode_utf16().flat_map(u16::to_le_bytes));
            console.send(Message::binary(binary)).await.unwrap();
            assert_eq!(
                console.next().await.unwrap().unwrap(),
                Message::text("drained")
            );
            console
                .close(Some(CloseFrame {
                    code: CloseCode::Library(4010),
                    reason: "Replaced".into(),
                }))
                .await
                .unwrap();
        });
        let mut reply = text("");
        *reply.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
        let headers = reply.headers_mut();
        headers.insert(
            header::CONNECTION,
            header::HeaderValue::from_static("upgrade"),
        );
        headers.insert(
            header::UPGRADE,
            header::HeaderValue::from_static("websocket"),
        );
        headers.insert(
            SEC_WEBSOCKET_ACCEPT,
            header::HeaderValue::from_static("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
        );
        Ok(reply)
    });
    let _ = server::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
}

async fn upgrade(origin: &'static str) -> Response<Incoming> {
    let (user, front) = duplex(RELAY_BUFFER);
    let (here, there) = duplex(RELAY_BUFFER);
    tokio::spawn(terminal_console(there));
    tokio::spawn(relay(front, here, |request| async move {
        assert!(terminal_socket::requested(request.uri().path(), &request));
        Answer::TerminalSocket(request, None)
    }));
    let (mut sender, connection) = client::Builder::new()
        .handshake::<_, Full<Bytes>>(TokioIo::new(user))
        .await
        .unwrap();
    tokio::spawn(connection.with_upgrades());
    let mut request = request(Method::GET, PATH, "");
    let headers = request.headers_mut();
    headers.insert(
        header::CONNECTION,
        header::HeaderValue::from_static("upgrade"),
    );
    headers.insert(
        header::UPGRADE,
        header::HeaderValue::from_static("websocket"),
    );
    headers.insert(ORIGIN, header::HeaderValue::from_static(origin));
    headers.insert(
        SEC_WEBSOCKET_KEY,
        header::HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
    );
    headers.insert(
        SEC_WEBSOCKET_EXTENSIONS,
        header::HeaderValue::from_static("permessage-deflate"),
    );
    sender.send_request(request).await.unwrap()
}

#[tokio::test]
async fn terminal_socket_relays_messages_and_replacement_close_after_console_admission() {
    timeout(Duration::from_secs(5), async {
        let response = upgrade(CONSOLE_PROOF).await;
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        assert!(!response.headers().contains_key(SEC_WEBSOCKET_EXTENSIONS));
        let io = TokioIo::new(hyper::upgrade::on(response).await.unwrap());
        let mut browser = WebSocketStream::from_raw_socket(io, Role::Client, None).await;
        assert_eq!(
            browser.next().await.unwrap().unwrap(),
            Message::text("ready")
        );
        browser.send(Message::text("typed")).await.unwrap();
        assert_eq!(
            browser.next().await.unwrap().unwrap(),
            Message::text(r#"{"t":"o","d":"\u001b[?2026hterminal output\u001b[?2026l"}"#)
        );
        browser.send(Message::text("drained")).await.unwrap();
        assert!(
            matches!(browser.next().await, Some(Ok(Message::Close(Some(frame))))
            if frame.code == CloseCode::Library(4010) && frame.reason.as_str() == "Replaced")
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn terminal_socket_leaves_a_console_rejection_as_http() {
    let response = upgrade("https://foreign.example.test").await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "denied by console"
    );
}
