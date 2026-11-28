//! The office's control socket: one command line in, one JSON status line out.
//!
//! The socket lives in the runtime's private directory (mode 0700), which only this container's
//! processes can reach and which no laptop mounts. A peer of another user is refused as well.
use super::supervisor::{Order, Request};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{sleep, timeout};

/// The longest command accepted: `status`.
const COMMAND_LIMIT: usize = 16;
/// A peer that has not sent its command in this time is closed.
const READ_LIMIT: Duration = Duration::from_secs(5);

pub(super) async fn serve(listener: UnixListener, requests: mpsc::Sender<Request>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(answer(stream, requests.clone()));
            }
            Err(_) => sleep(Duration::from_millis(250)).await,
        }
    }
}

fn same_user(stream: &UnixStream) -> bool {
    stream
        .peer_cred()
        .is_ok_and(|peer| peer.uid() == nix::unistd::getuid().as_raw())
}

async fn answer(mut stream: UnixStream, requests: mpsc::Sender<Request>) {
    if !same_user(&stream) {
        return;
    }
    let Ok(Some(order)) = timeout(READ_LIMIT, read_command(&mut stream)).await else {
        let _ = stream.write_all(b"{\"error\":\"unknown command\"}\n").await;
        return;
    };
    let (reply, status) = oneshot::channel();
    if requests.send(Request { order, reply }).await.is_err() {
        return;
    }
    let Ok(status) = status.await else {
        return;
    };
    let Ok(mut line) = serde_json::to_vec(&status) else {
        return;
    };
    line.push(b'\n');
    let _ = stream.write_all(&line).await;
}

/// The command before the first newline or the end of input.
async fn read_command(stream: &mut UnixStream) -> Option<Order> {
    let mut line = Vec::with_capacity(COMMAND_LIMIT);
    let mut byte = [0_u8; 1];
    while line.len() <= COMMAND_LIMIT {
        if stream.read(&mut byte).await.ok()? == 0 || byte[0] == b'\n' {
            return Order::parse(&line);
        }
        line.push(byte[0]);
    }
    None
}
