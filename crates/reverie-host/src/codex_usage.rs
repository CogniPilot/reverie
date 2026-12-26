//! Bounded read-only dialogue with the installed Codex app server.
use crate::command_capture::terminate;
use reverie_contracts::{
    plan_install_receipt::placement::routes_account,
    provider_usage::{Usage, codex},
};
use serde_json::{Value, json};
use std::{env, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

const TIMEOUT: Duration = Duration::from_secs(10);
const LIMIT: u64 = 256 * 1024;

pub async fn read(binary: &Path, version: &str, config: Option<&Path>) -> Option<Usage> {
    if !binary.is_absolute() || config.is_some_and(|path| !path.is_absolute()) {
        return None;
    }
    let mut command = Command::new(binary);
    if let Some(config) = config {
        for (key, _) in env::vars_os() {
            if key.to_str().is_some_and(routes_account) {
                command.env_remove(key);
            }
        }
        command.env("CODEX_HOME", config).current_dir("/");
    }
    let mut child = command
        .args(["app-server", "--stdio"])
        .env("REVERIE_INSTALL_CLIS", "none")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let input = child.stdin.take()?;
    let output = BufReader::new(child.stdout.take()?.take(LIMIT));
    let result = timeout(TIMEOUT, query(input, output, version)).await;
    terminate(&mut child).await;
    codex::read(&result.ok()??)
}

async fn query(
    mut input: impl AsyncWrite + Unpin,
    mut output: impl AsyncBufRead + Unpin,
    version: &str,
) -> Option<Value> {
    let initialize = json!({
        "method": "initialize", "id": 1,
        "params": { "clientInfo": { "name": "reverie", "title": "Reverie", "version": version }, "capabilities": null }
    });
    input
        .write_all(format!("{initialize}\n").as_bytes())
        .await
        .ok()?;
    response(&mut output, 1).await?;
    input
        .write_all(b"{\"method\":\"account/rateLimits/read\",\"id\":2}\n")
        .await
        .ok()?;
    response(&mut output, 2).await
}

async fn response(output: &mut (impl AsyncBufRead + Unpin), id: u64) -> Option<Value> {
    let mut frame = Vec::new();
    loop {
        frame.clear();
        output.read_until(b'\n', &mut frame).await.ok()?;
        if frame.last() != Some(&b'\n') {
            return None;
        }
        let Ok(mut message) = serde_json::from_slice::<Value>(&frame) else {
            continue;
        };
        if message["id"] == id {
            return message["error"].is_null().then(|| message["result"].take());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, split};

    #[tokio::test]
    async fn requests_only_the_main_usage_rpc_after_initialization() {
        let (request, reply) = duplex(1024);
        let (read, write) = split(request);
        let server = tokio::spawn(async move {
            let (read, mut write) = split(reply);
            let mut lines = BufReader::new(read).lines();
            let init: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(init["params"]["clientInfo"]["version"], "fixture");
            write
                .write_all(
                    b"noise\n{\"id\":2,\"result\":\"too early\"}\n{\"id\":1,\"result\":{}}\n",
                )
                .await
                .unwrap();
            let usage: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(usage["method"], "account/rateLimits/read");
            write
                .write_all(b"{\"id\":2,\"result\":{\"rateLimits\":{}}}\n")
                .await
                .unwrap();
        });
        assert_eq!(
            query(write, BufReader::new(read), "fixture").await,
            Some(json!({"rateLimits":{}}))
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn refuses_provider_errors_and_truncated_frames() {
        let mut malformed = BufReader::new(b"{\"id\":2,\"result\":\"truncated\"}".as_slice());
        assert!(response(&mut malformed, 2).await.is_none());
        let mut denied =
            BufReader::new(b"{\"id\":2,\"error\":{\"message\":\"private\"}}\n".as_slice());
        assert!(response(&mut denied, 2).await.is_none());
    }
}
