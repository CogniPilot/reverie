//! Private one-request-at-a-time channel from the installed console child.
use crate::owner_streams::OwnerStreams;
#[cfg(target_os = "linux")]
use crate::{owner_identity::now_ms, owner_stream_probe::ProbeTask};
use reverie_owner_sessions::{MAX_OFFICE_FRAME, OfficeSessions};
use std::{io, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::Mutex,
    task::JoinHandle,
};

const FRAME_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(target_os = "linux")]
pub(crate) const SESSION_LOCK_WAIT: Duration = Duration::from_millis(125);

pub(crate) type SessionRegistry = Arc<Mutex<OfficeSessions>>;

pub(super) struct SessionLane(JoinHandle<()>);

struct Lane {
    sessions: SessionRegistry,
    #[cfg(target_os = "linux")]
    identity: crate::owner_identity::Reader,
    #[cfg(target_os = "linux")]
    streams: OwnerStreams,
    #[cfg(target_os = "linux")]
    probes: Option<ProbeTask>,
}

impl Lane {
    fn new(
        data: Option<PathBuf>,
        streams: OwnerStreams,
        sessions: SessionRegistry,
        #[cfg(target_os = "linux")] setup: crate::owner_identity::Gate,
    ) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = (data, streams);
        #[cfg(target_os = "linux")]
        let probes = data
            .as_ref()
            .map(|root| ProbeTask::start(Some(root.clone()), streams.clone()));
        Self {
            sessions,
            #[cfg(target_os = "linux")]
            identity: crate::owner_identity::Reader::for_installation(data, setup),
            #[cfg(target_os = "linux")]
            streams,
            #[cfg(target_os = "linux")]
            probes,
        }
    }

    async fn dispatch(&mut self, wire: &str) -> io::Result<String> {
        #[cfg(target_os = "linux")]
        {
            let frame = serde_json::from_str::<crate::owner_identity::Frame>(wire);
            let Ok(mut sessions) =
                tokio::time::timeout(SESSION_LOCK_WAIT, self.sessions.lock()).await
            else {
                return Ok(frame
                    .as_ref()
                    .map_or(
                        crate::owner_identity::SESSION_UNAVAILABLE,
                        crate::owner_identity::Frame::unavailable,
                    )
                    .to_owned());
            };
            let previous = sessions.revocations();
            let reply = match frame {
                Ok(frame) => {
                    crate::owner_identity::answer(
                        &self.identity,
                        &mut sessions,
                        self.probes.as_ref().map(|_| &self.streams),
                        frame,
                    )
                    .await
                }
                Err(_) => sessions.dispatch(wire).map_err(io::Error::other),
            };
            if sessions.primary_registered() {
                self.identity.close_setup();
            }
            if previous != sessions.revocations() {
                let now = now_ms();
                self.streams
                    .request_close(|ticket| !sessions.browser_is_live(ticket, now));
            }
            reply
        }
        #[cfg(not(target_os = "linux"))]
        self.sessions
            .lock()
            .await
            .dispatch(wire)
            .map_err(io::Error::other)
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
                    Some(observation) => {
                        if let Ok(mut sessions) = self.sessions.try_lock() {
                            observation.apply(&mut sessions, &self.streams);
                        }
                    }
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
        sessions: SessionRegistry,
        #[cfg(target_os = "linux")] setup: crate::owner_identity::Gate,
    ) -> Self {
        Self(tokio::spawn(async move {
            let lane = Lane::new(
                data,
                streams,
                sessions,
                #[cfg(target_os = "linux")]
                setup,
            );
            if serve(&mut socket, lane).await.is_err() {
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
