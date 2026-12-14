//! Private one-request-at-a-time channel from the installed console child.
use reverie_owner_sessions::{MAX_OFFICE_FRAME, OfficeSessions};
use std::{io, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    task::JoinHandle,
};

const FRAME_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct SessionLane(JoinHandle<()>);

impl SessionLane {
    pub(super) fn start(mut socket: UnixStream) -> Self {
        Self(tokio::spawn(async move {
            if serve(&mut socket).await.is_err() {
                let _ =
                    reverie_diagnostics::stderr(b"reverie-front: owner session channel failed\n");
            }
        }))
    }
}

impl Drop for SessionLane {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn serve(socket: &mut UnixStream) -> io::Result<()> {
    let mut sessions = OfficeSessions::default();
    let mut prefix = [0; 4];
    while socket.read(&mut prefix[..1]).await? == 1 {
        tokio::time::timeout(FRAME_TIMEOUT, request(socket, &mut sessions, &mut prefix))
            .await
            .map_err(io::Error::other)??;
    }
    Ok(())
}

async fn request(
    socket: &mut UnixStream,
    sessions: &mut OfficeSessions,
    prefix: &mut [u8; 4],
) -> io::Result<()> {
    socket.read_exact(&mut prefix[1..]).await?;
    let size = u32::from_be_bytes(*prefix) as usize;
    if size == 0 || size > MAX_OFFICE_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Owner session frame size",
        ));
    }
    let mut body = vec![0; size];
    socket.read_exact(&mut body).await?;
    let wire = std::str::from_utf8(&body).map_err(io::Error::other)?;
    let reply = sessions.dispatch(wire).map_err(io::Error::other)?;
    socket.write_u32(reply.len() as u32).await?;
    socket.write_all(reply.as_bytes()).await
}
