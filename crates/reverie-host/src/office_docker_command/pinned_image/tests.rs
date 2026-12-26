use super::*;
use serde_json::{Value, json};
use std::{future, io};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};

fn pinned() -> WorkerImageId {
    WorkerImageId::parse(&format!("sha256:{}", "a".repeat(64))).unwrap()
}

async fn read_from_engine(
    image: WorkerImageId,
    status: &str,
    body: &[u8],
) -> Result<CommandCompletion, CompletionFailure> {
    let (client, peer) = duplex(4096);
    let path = format!("GET /v1.45/images/{}/json HTTP/1.1\r\n", image.as_str());
    let respond = async {
        let (input, mut output) = tokio::io::split(peer);
        let mut input = BufReader::new(input);
        let mut first = String::new();
        input.read_line(&mut first).await.unwrap();
        assert_eq!(first, path);
        loop {
            let mut line = String::new();
            assert!(input.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
        let header = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        output.write_all(header.as_bytes()).await.unwrap();
        // The reader can close its side as soon as the bound is reached.
        let _ = output.write_all(body).await;
    };
    let (result, ()) = tokio::join!(
        PinnedImageRead::new(image).read(future::ready(Ok(client))),
        respond
    );
    result
}

#[tokio::test]
async fn reads_only_the_pinned_path_and_preserves_the_inspection_shape() {
    let image = pinned();
    let metadata = json!({"Id": image.as_str(), "Config": {"Labels": {"role": "worker"}}});
    let result = read_from_engine(image, "200 OK", &serde_json::to_vec(&metadata).unwrap())
        .await
        .ok()
        .unwrap();
    assert_eq!(result.exit_code, Some(0));
    assert_eq!(
        serde_json::from_str::<Value>(&result.stdout).unwrap(),
        json!([metadata])
    );
    assert!(!result.lost_resource_process);
}

#[tokio::test]
async fn mismatched_metadata_refuses_but_an_explicit_missing_image_keeps_its_class() {
    let result = read_from_engine(pinned(), "200 OK", br#"{"Id":"other"}"#).await;
    assert_eq!(result.err(), Some(CompletionFailure::Io));
    let image = pinned();
    let missing = read_from_engine(image.clone(), "404 Not Found", br#"{"message":"missing"}"#)
        .await
        .ok()
        .unwrap();
    assert_eq!(missing.exit_code, Some(1));
    assert!(missing.stdout.is_empty());
    assert!(
        missing
            .stderr
            .contains(&format!("No such image: {}", image.as_str()))
    );
}

#[tokio::test]
async fn overlong_replies_and_expired_reads_cannot_publish_metadata() {
    let oversized = vec![b'x'; BODY_LIMIT + 1];
    let result = read_from_engine(pinned(), "200 OK", &oversized).await;
    assert_eq!(result.err(), Some(CompletionFailure::StdoutOverflow));
    let expired = PinnedImageRead {
        image: pinned(),
        deadline: Instant::now(),
    };
    let result = expired
        .read(future::pending::<io::Result<DuplexStream>>())
        .await;
    assert_eq!(result.err(), Some(CompletionFailure::Deadline));
}
