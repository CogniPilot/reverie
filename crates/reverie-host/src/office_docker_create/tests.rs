use super::*;
use crate::office_docker_transport::HEADER_LIMIT;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const NAME: &str = "reverie-boxed-destination";
const SECRET: &str = "PRIVATE_ENV_SENTINEL /private/host/source";

#[tokio::test]
async fn sends_one_private_json_request_to_the_fixed_engine_route() {
    let configuration = json!({"Env":[format!("TOKEN={SECRET}")]}).to_string();
    let id = "a".repeat(64);
    let body = json!({"Id":id,"Warnings":null}).to_string();
    let (result, wire) =
        round_trip(configuration.as_bytes(), &response(201, body.as_bytes())).await;
    assert_eq!(
        result,
        CreateResult::Created(ContainerId::parse(&id).unwrap())
    );
    let wire = String::from_utf8(wire).unwrap();
    let (head, body) = wire.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with(&format!(
        "POST /v1.45/containers/create?name={NAME} HTTP/1.1\r\n"
    )));
    assert!(head.contains("content-type: application/json\r\n"));
    assert!(!head.contains(SECRET));
    assert_eq!(body, configuration);
}

#[test]
fn only_admits_packaged_names_and_bounded_configurations() {
    for name in [
        "reverie-boxed-",
        "reverie-boxed-escape?x=y",
        "reverie-boxed-Upper",
        "reverie-boxed-test\n",
    ] {
        assert!(CreateRequest::prepare(name, b"{}", false).is_err());
    }
    assert!(
        CreateRequest::prepare(
            &format!("reverie-boxed-storage-{}", "a".repeat(100)),
            b"{}",
            false
        )
        .is_ok()
    );
    assert!(
        CreateRequest::prepare(&format!("reverie-boxed-{}", "a".repeat(101)), b"{}", false)
            .is_err()
    );
    assert!(CreateRequest::prepare(NAME, &vec![b' '; REQUEST_LIMIT + 1], false).is_err());
    let body = br#"{"Labels":{"reverie.office.model.office":"office_1","org.reverie.purpose":"office-model-v1"}}"#;
    assert!(CreateRequest::prepare("office_1-model", body, true).is_ok());
    assert!(CreateRequest::prepare("other-model", body, true).is_err());
    assert!(CreateRequest::prepare("office_1-model", b"{}", true).is_err());
}

#[tokio::test]
async fn classifies_only_complete_known_rejections() {
    let detail = json!({"message":SECRET}).to_string();
    for (status, expected) in [
        (400, CreateResult::ConfigRejected),
        (404, CreateResult::DependencyMissing),
        (409, CreateResult::NameConflict),
        (200, CreateResult::Unconfirmed),
        (202, CreateResult::Unconfirmed),
        (302, CreateResult::Unconfirmed),
        (401, CreateResult::Unconfirmed),
        (500, CreateResult::Unconfirmed),
        (503, CreateResult::Unconfirmed),
    ] {
        let (result, _) = round_trip(b"{}", &response(status, detail.as_bytes())).await;
        assert_eq!(result, expected);
        assert!(!format!("{result:?}").contains(SECRET));
    }
}

#[test]
fn reports_only_the_first_matching_target_of_a_request_bind() {
    let configuration = br#"{"HostConfig":{"Mounts":[
        {"Type":"bind","Source":"/private/host/drive","Target":"/reverie_workspace"},
        {"Type":"bind","Source":"/private/host/drive","Target":"/workspace"},
        {"Type":"tmpfs","Source":"/secret","Target":"/tmp"},
        {"Type":"bind","Source":"/invalid-target","Target":"/invalid\npath"}
    ]}}"#;
    let result = |message| {
        let detail = json!({"message":message}).to_string();
        classify(StatusCode::BAD_REQUEST, detail.as_bytes(), configuration)
    };
    assert_eq!(
        result("invalid mount: bind source path does not exist: /private/host/drive"),
        CreateResult::MissingBind("/reverie_workspace".to_owned())
    );
    for path in [
        "/outside",
        "/secret",
        "/invalid-target",
        "/private/host/drive\nextra",
    ] {
        let detail =
            json!({"message":format!("bind source path does not exist: {path}")}).to_string();
        assert_eq!(
            classify(StatusCode::BAD_REQUEST, detail.as_bytes(), configuration),
            CreateResult::ConfigRejected
        );
    }
}

#[tokio::test]
async fn holds_malformed_oversized_or_truncated_replies() {
    let id = "b".repeat(64);
    let valid = json!({"Id":id}).to_string();
    let uppercase = json!({"Id":"B".repeat(64)}).to_string();
    for reply in [
        response(201, b"{}"),
        response(201, b"[]"),
        response(201, b"null"),
        response(201, b"{"),
        response(201, br#"{"Id":17}"#),
        response(201, uppercase.as_bytes()),
        response(201, &[0xff]),
        response(201, &vec![b' '; REPLY_LIMIT + 1]),
        Vec::new(),
    ] {
        assert_eq!(round_trip(b"{}", &reply).await.0, CreateResult::Unconfirmed);
    }
    for status in [201, 400, 404, 409, 500] {
        let mut reply = response(status, valid.as_bytes());
        reply.pop();
        assert_eq!(round_trip(b"{}", &reply).await.0, CreateResult::Unconfirmed);
    }
}

#[tokio::test]
async fn reads_complete_chunking_and_refuses_a_missing_terminator_or_oversized_header() {
    let id = "c".repeat(64);
    let body = json!({"Id": id}).to_string();
    let frames = format!(
        "HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n",
        body.len()
    );
    let complete = format!("{frames}0\r\n\r\n");
    assert_eq!(
        round_trip(b"{}", complete.as_bytes()).await.0,
        CreateResult::Created(ContainerId::parse(&id).unwrap())
    );
    assert_eq!(
        round_trip(b"{}", frames.as_bytes()).await.0,
        CreateResult::Unconfirmed
    );
    let header = format!(
        "HTTP/1.1 201 Created\r\nX-Large: {}\r\nContent-Length: {}\r\n\r\n{body}",
        "x".repeat(HEADER_LIMIT),
        body.len()
    );
    assert_eq!(
        round_trip(b"{}", header.as_bytes()).await.0,
        CreateResult::Unconfirmed
    );
}

#[tokio::test]
async fn bounds_connect_and_response_with_one_deadline() {
    let budget = Duration::from_millis(30);
    let create = || CreateRequest::prepare(NAME, b"{}", false).unwrap();
    let connect = std::future::pending::<std::io::Result<UnixStream>>();
    assert_eq!(
        create().issue_with(connect, budget).await,
        CreateResult::Unconfirmed
    );
    let (client, _stalled_peer) = UnixStream::pair().unwrap();
    assert_eq!(
        create().issue_with(async { Ok(client) }, budget).await,
        CreateResult::Unconfirmed
    );
    let refused = async { Err::<UnixStream, _>(std::io::ErrorKind::ConnectionRefused.into()) };
    assert_eq!(
        create().issue_with(refused, budget).await,
        CreateResult::Unconfirmed
    );
}

fn response(status: u16, body: &[u8]) -> Vec<u8> {
    let mut wire = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    wire.extend_from_slice(body);
    wire
}

async fn round_trip(configuration: &[u8], reply: &[u8]) -> (CreateResult, Vec<u8>) {
    let create = CreateRequest::prepare(NAME, configuration, false).unwrap();
    let (client, mut peer) = UnixStream::pair().unwrap();
    let fixture = async {
        let mut wire = Vec::new();
        loop {
            let mut buffer = [0; 2048];
            let received = peer.read(&mut buffer).await.unwrap();
            assert!(received > 0);
            wire.extend_from_slice(&buffer[..received]);
            if wire
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .is_some_and(|offset| wire.len() >= offset + 4 + configuration.len())
            {
                break;
            }
        }
        peer.write_all(reply).await.unwrap();
        peer.shutdown().await.unwrap();
        wire
    };
    tokio::join!(
        create.issue_with(async { Ok(client) }, Duration::from_secs(5)),
        fixture
    )
}
