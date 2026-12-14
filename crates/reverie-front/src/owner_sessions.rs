//! Private one-request-at-a-time channel from the installed console child.
use crate::owner_streams::OwnerStreams;
#[cfg(target_os = "linux")]
use crate::{owner_identity::now_ms, owner_stream_probe::ProbeTask};
use reverie_owner_sessions::{MAX_OFFICE_FRAME, OfficeSessions};
use std::{io, path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    task::JoinHandle,
};

const FRAME_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct SessionLane(JoinHandle<()>);

struct Lane {
    sessions: OfficeSessions,
    #[cfg(target_os = "linux")]
    identity: crate::owner_identity::Reader,
    #[cfg(target_os = "linux")]
    streams: OwnerStreams,
    #[cfg(target_os = "linux")]
    probes: Option<ProbeTask>,
}

impl Lane {
    fn new(data: Option<PathBuf>, streams: OwnerStreams) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = (data, streams);
        #[cfg(target_os = "linux")]
        let probes = data
            .as_ref()
            .map(|root| ProbeTask::start(Some(root.clone()), streams.clone()));
        Self {
            sessions: OfficeSessions::default(),
            #[cfg(target_os = "linux")]
            identity: crate::owner_identity::Reader::new(data),
            #[cfg(target_os = "linux")]
            streams,
            #[cfg(target_os = "linux")]
            probes,
        }
    }

    async fn dispatch(&mut self, wire: &str) -> io::Result<String> {
        #[cfg(target_os = "linux")]
        {
            let previous = self.sessions.revocations();
            let reply = match serde_json::from_str::<crate::owner_identity::Frame>(wire) {
                Ok(frame) => {
                    crate::owner_identity::answer(
                        &self.identity,
                        &mut self.sessions,
                        self.probes.as_ref().map(|_| &self.streams),
                        frame,
                    )
                    .await
                }
                Err(_) => self.sessions.dispatch(wire).map_err(io::Error::other),
            };
            if self.sessions.primary_registered() {
                self.identity.close_setup();
            }
            if previous != self.sessions.revocations() {
                let now = now_ms();
                self.streams
                    .request_close(|ticket| !self.sessions.browser_is_live(ticket, now));
            }
            reply
        }
        #[cfg(not(target_os = "linux"))]
        self.sessions.dispatch(wire).map_err(io::Error::other)
    }

    async fn read_prefix(
        &mut self,
        socket: &mut UnixStream,
        first: &mut [u8],
    ) -> io::Result<usize> {
        #[cfg(target_os = "linux")]
        while let Some(probes) = &mut self.probes {
            tokio::select! {
                received = probes.results.recv() => match received {
                    Some(observation) => observation.apply(&mut self.sessions, &self.streams),
                    None => {
                        self.probes = None;
                        self.streams.request_close(|_| true);
                    }
                },
                amount = socket.read(first) => return amount,
            }
        }
        socket.read(first).await
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        self.streams.request_close(|_| true);
    }
}

impl SessionLane {
    pub(super) fn start(
        mut socket: UnixStream,
        data: Option<PathBuf>,
        streams: OwnerStreams,
    ) -> Self {
        Self(tokio::spawn(async move {
            if serve(&mut socket, Lane::new(data, streams)).await.is_err() {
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

async fn serve(socket: &mut UnixStream, mut lane: Lane) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    lane.identity.initialize_setup().await;
    let mut prefix = [0; 4];
    while lane.read_prefix(socket, &mut prefix[..1]).await? == 1 {
        tokio::time::timeout(FRAME_TIMEOUT, request(socket, &mut lane, &mut prefix))
            .await
            .map_err(io::Error::other)??;
    }
    Ok(())
}

async fn request(socket: &mut UnixStream, lane: &mut Lane, prefix: &mut [u8; 4]) -> io::Result<()> {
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
    let reply = lane.dispatch(wire).await?;
    socket.write_u32(reply.len() as u32).await?;
    socket.write_all(reply.as_bytes()).await
}
