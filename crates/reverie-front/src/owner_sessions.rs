//! Private one-request-at-a-time channel from the installed console child.
#[cfg(target_os = "linux")]
use crate::owner_stream_probe::ProbeTask;
use crate::owner_streams::OwnerStreams;
use reverie_owner_sessions::{Error as SessionError, MAX_OFFICE_FRAME, OfficeSessions};
use std::{io, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::Mutex,
    task::JoinHandle,
};

const FRAME_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const SESSION_UNAVAILABLE: &str = r#"{"outcome":"unavailable"}"#;
#[cfg(test)]
mod tests;
#[cfg(target_os = "linux")]
pub(crate) const SESSION_LOCK_WAIT: Duration = Duration::from_millis(125);

pub(crate) type SessionRegistry = Arc<Mutex<OfficeSessions>>;

pub(super) struct SessionLane(JoinHandle<()>);

struct Lane {
    sessions: SessionRegistry,
    reported_refusal: bool,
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
            reported_refusal: false,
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
                        SESSION_UNAVAILABLE,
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
                Err(_) => dispatch_registry(&mut sessions, wire),
            };
            if sessions.primary_registered() {
                self.identity.close_setup();
            }
            self.streams.close_revoked(&sessions, previous);
            reply
        }
        #[cfg(not(target_os = "linux"))]
        {
            let mut sessions = self.sessions.lock().await;
            dispatch_registry(&mut sessions, wire)
        }
    }

    fn report_refusal(&mut self, error: &io::Error) {
        if !self.reported_refusal {
            self.reported_refusal = true;
            report("request refused", error.kind());
        }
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
            if let Err(error) = serve(&mut socket, lane).await {
                report("channel failed", error.kind());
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
        request(socket, &mut lane, &mut prefix).await?;
    }
    Ok(())
}

async fn read_body(socket: &mut UnixStream, prefix: &mut [u8; 4]) -> io::Result<Vec<u8>> {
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
    Ok(body)
}

async fn request(socket: &mut UnixStream, lane: &mut Lane, prefix: &mut [u8; 4]) -> io::Result<()> {
    let body = tokio::time::timeout(FRAME_TIMEOUT, read_body(socket, prefix))
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
    // A complete frame has a known boundary even when its request is refused.
    // Keep the lane so the child can still use the shared session registry.
    let result = match std::str::from_utf8(&body) {
        Ok(wire) => lane.dispatch(wire).await,
        Err(_) => Err(io::ErrorKind::InvalidData.into()),
    };
    let reply = match &result {
        Ok(reply) => reply.as_str(),
        Err(error) => {
            lane.report_refusal(error);
            SESSION_UNAVAILABLE
        }
    };
    // Account I/O and session lock waits each have their own bound. Once the
    // request is complete, give the reply its own transport deadline.
    tokio::time::timeout(FRAME_TIMEOUT, async {
        socket.write_u32(reply.len() as u32).await?;
        socket.write_all(reply.as_bytes()).await
    })
    .await
    .map_err(|_| io::ErrorKind::TimedOut)?
}

fn dispatch_registry(sessions: &mut OfficeSessions, wire: &str) -> io::Result<String> {
    sessions.dispatch(wire).map_err(|error| match error {
        SessionError::Input => io::ErrorKind::InvalidData.into(),
        _ => io::Error::other(error),
    })
}

fn report(context: &str, kind: io::ErrorKind) {
    let message = format!("reverie-front: owner session {context} ({kind})\n");
    let _ = reverie_diagnostics::stderr(message.as_bytes());
}
