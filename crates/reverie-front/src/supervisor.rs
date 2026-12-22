//! Installed process supervision. One child, no replay or restart; the outer
//! service supervisor owns restarting a failed generation.
use crate::{
    channel::Channel,
    owner_sessions::SessionLane,
    owner_streams::OwnerStreams,
    process::{FrontChild, InstalledChild},
    session::{self, SessionEnd, ShutdownRequest},
};
use reverie_contracts::route_frames_v2::Signal;
use std::{
    io, num::NonZeroU64, os::unix::process::ExitStatusExt, path::PathBuf, process::ExitStatus,
    time::Duration,
};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::watch,
    task::JoinHandle,
    time::Instant,
};

/// The canonical Office data directory and the terminal input lock the front holds for it.
#[cfg(target_os = "linux")]
type PairedLock = (
    PathBuf,
    std::sync::Arc<reverie_store::terminal_receipts::InputOwner>,
);
#[cfg(not(target_os = "linux"))]
type PairedLock = std::convert::Infallible;
pub(crate) struct Signals {
    pub(crate) received: watch::Receiver<Option<ShutdownRequest>>,
    task: JoinHandle<()>,
}
struct OwnedSession(JoinHandle<io::Result<SessionEnd>>);
impl Drop for OwnedSession {
    fn drop(&mut self) {
        self.0.abort();
    }
}
impl Signals {
    pub(crate) fn start() -> io::Result<Self> {
        // Register before spawning the child so startup signals are retained.
        let mut term = signal(SignalKind::terminate())?;
        let mut int = signal(SignalKind::interrupt())?;
        let mut hup = signal(SignalKind::hangup())?;
        let (tx, received) = watch::channel(None);
        let task = tokio::spawn(async move {
            let received = tokio::select! {
                _ = term.recv() => Signal::Term,
                _ = int.recv() => Signal::Int,
                _ = hup.recv() => Signal::Hup,
            };
            let _ = tx.send(Some(ShutdownRequest::new(received)));
        });
        Ok(Self { received, task })
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        self.task.abort();
    }
}
pub async fn run(spec: InstalledChild) -> io::Result<i32> {
    run_with_tls(spec, None).await
}
pub async fn run_with_tls(
    spec: InstalledChild,
    tls: Option<crate::tls::TlsFiles>,
) -> io::Result<i32> {
    run_installed(spec, tls, None).await
}
pub async fn run_installed(
    spec: InstalledChild,
    tls: Option<crate::tls::TlsFiles>,
    data: Option<PathBuf>,
) -> io::Result<i32> {
    if data.as_ref().is_some_and(|root| !root.is_absolute()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Office data directory must be absolute",
        ));
    }
    #[cfg(target_os = "linux")]
    let input_owner = if let Some(root) = data.clone() {
        Some(
            tokio::task::spawn_blocking(move || {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .recursive(true)
                    .create(&root)?;
                let root = root.canonicalize()?;
                let owner = reverie_store::terminal_receipts::InputOwner::acquire(&root)
                    .map_err(io::Error::other)?;
                Ok::<_, io::Error>((root, std::sync::Arc::new(owner)))
            })
            .await
            .map_err(io::Error::other)??,
        )
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let input_owner = None;
    let signals = Signals::start()?;
    run_configured(spec, signals.received.clone(), tls, data, input_owner).await
}
#[cfg(test)]
async fn run_with_signals(
    spec: InstalledChild,
    received: watch::Receiver<Option<ShutdownRequest>>,
) -> io::Result<i32> {
    run_configured(spec, received, None, None, None).await
}
async fn run_configured(
    spec: InstalledChild,
    received: watch::Receiver<Option<ShutdownRequest>>,
    tls: Option<crate::tls::TlsFiles>,
    data: Option<PathBuf>,
    input_owner: Option<PairedLock>,
) -> io::Result<i32> {
    let mut child = FrontChild::spawn(spec, data.as_deref())?;
    let owner_streams = OwnerStreams::default();
    let sessions = crate::owner_sessions::SessionRegistry::default();
    #[cfg(target_os = "linux")]
    let setup = crate::owner_identity::Gate::from_environment();
    #[cfg(target_os = "linux")]
    let _owner_mutations = match child.take_owner_mutations() {
        Ok(socket) => socket.zip(data.clone()).map(|(socket, root)| {
            crate::office_http::mutations::MutationLane::start(
                socket,
                root,
                sessions.clone(),
                owner_streams.clone(),
                setup.clone(),
            )
        }),
        Err(error) => {
            let _ = child.reap_by(Instant::now()).await;
            return Err(error);
        }
    };
    // One owner of terminal state for the console's lane and the routes the front answers.
    #[cfg(target_os = "linux")]
    let (terminals, _terminal_lanes) = match crate::terminal_lane::Lanes::start(
        &mut child,
        data.as_deref(),
        input_owner.as_ref().map(|(_, owner)| owner.clone()),
    ) {
        Ok(started) => started,
        Err(error) => {
            let _ = child.reap_by(Instant::now()).await;
            return Err(error);
        }
    };
    #[cfg(target_os = "linux")]
    let paired = input_owner.map(|(root, input_owner)| crate::office_http::paired::Inputs {
        root,
        sessions: sessions.clone(),
        streams: owner_streams.clone(),
        setup: setup.clone(),
        input_owner,
        terminals: terminals.clone(),
    });
    #[cfg(not(target_os = "linux"))]
    let paired = input_owner.and(None);
    let _owner_sessions = match child.take_owner_sessions() {
        Ok(socket) => SessionLane::start(
            socket,
            data,
            owner_streams.clone(),
            sessions,
            #[cfg(target_os = "linux")]
            setup,
        ),
        Err(error) => {
            let _ = child.reap_by(Instant::now()).await;
            return Err(error);
        }
    };
    let channel = match child.channel().and_then(Channel::start) {
        Ok(channel) => channel,
        Err(error) => {
            let _ = child.reap_by(Instant::now()).await;
            return Err(error);
        }
    };
    let (loss, lost) = watch::channel(false);
    let mut session = OwnedSession(tokio::spawn(session::run_supervised(
        channel,
        NonZeroU64::new(1).expect("nonzero"),
        received.clone(),
        lost,
        tls,
        owner_streams,
        paired,
    )));
    tokio::select! {
        status = child.wait() => {
            let _ = loss.send(true);
            finish_exited(&child, &mut session, status?).await
        }
        result = &mut session.0 => settle_session(&mut child, result, &received).await,
        () = wait_deadline(received.clone()) => {
            // This branch is independent of actor work, including a slow bind.
            // KILL is initiated at the captured deadline before awaiting cleanup.
            let _ = loss.send(true);
            let status = child.reap_by(Instant::now()).await?;
            finish_exited(&child, &mut session, status).await
        }
    }
}
async fn settle_session(
    child: &mut FrontChild,
    result: Result<io::Result<SessionEnd>, tokio::task::JoinError>,
    received: &watch::Receiver<Option<ShutdownRequest>>,
) -> io::Result<i32> {
    let outcome = result.map_err(io::Error::other).and_then(|value| value);
    if let Some(status) = child.try_wait()? {
        return Ok(exited_code(status, outcome));
    }
    let _ = child.close_channel();
    let deadline = received.borrow().map_or_else(
        || Instant::now() + Duration::from_secs(2),
        ShutdownRequest::deadline,
    );
    let status = child.reap_by(deadline).await?;
    Ok(exited_code(status, outcome))
}
async fn wait_deadline(mut received: watch::Receiver<Option<ShutdownRequest>>) {
    loop {
        let request = *received.borrow_and_update();
        if let Some(request) = request {
            tokio::time::sleep_until(request.deadline()).await;
            return;
        }
        if received.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}
async fn finish_exited(
    child: &FrontChild,
    session: &mut OwnedSession,
    status: ExitStatus,
) -> io::Result<i32> {
    // Drain already-written frames before forcing the read side shut. Otherwise
    // malformed-frame + exit0 could race past the contract reader as success.
    let outcome = match tokio::time::timeout(Duration::from_secs(2), &mut session.0).await {
        Ok(result) => result,
        Err(_) => {
            let _ = child.close_channel();
            (&mut session.0).await
        }
    }
    .map_err(io::Error::other)
    .and_then(|value| value);
    Ok(exited_code(status, outcome))
}
fn exited_code(status: ExitStatus, outcome: io::Result<SessionEnd>) -> i32 {
    if let Err(error) = outcome {
        let transport_loss = error.kind() == io::ErrorKind::BrokenPipe
            || (!status.success() && error.kind() == io::ErrorKind::UnexpectedEof);
        if !transport_loss {
            let _ = reverie_diagnostics::stderr(
                format!("reverie-front: generation fault: {error}\n").as_bytes(),
            );
            return 70;
        }
    }
    exit_code(status)
}
fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
