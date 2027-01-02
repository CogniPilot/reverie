//! The asynchronous terminal lane: the console's requests, answered by id, and the owner's
//! event feed.
use super::{RESTART_PAUSE, Run, restarts};
use reverie_application::office_terminals::{Events, OfficeTerminals};
use reverie_contracts::terminal_lane_v1::{
    ASK, Deframer, FRAME_DEADLINE, Frame, MARK, MAX_WAIT_REPLIES, Malformed, Operation, Refusal,
    Request, RequestId, Taken, prefix,
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::UnixStream,
    sync::{Notify, Semaphore, mpsc},
    task::{AbortHandle, JoinHandle, JoinSet},
    time::{Instant, sleep_until, timeout},
};

/// Requests the owner works on at once. One more is refused as busy.
const MAX_IN_FLIGHT: usize = 32;
/// Frames waiting for the console to read them: every answer in flight and as many events.
const OUTBOUND: usize = 2 * MAX_IN_FLIGHT;
/// No answer takes longer than the owner's slowest bounded read; this is the backstop.
const ANSWER_DEADLINE: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests;

pub(crate) struct CommandLane(JoinHandle<()>);

impl CommandLane {
    pub(crate) fn start(socket: UnixStream, terminals: OfficeTerminals) -> Self {
        let socket = Arc::new(socket);
        Self(tokio::spawn(async move {
            let _lost = LaneLoss(terminals.clone());
            supervise(|adrift| serve(socket.clone(), terminals.clone(), adrift)).await;
        }))
    }
}

impl Drop for CommandLane {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Run the lane until its descriptor is finished, starting it again whenever its task dies.
async fn supervise<F>(mut run: impl FnMut(bool) -> F)
where
    F: Future<Output = io::Result<()>> + Send + 'static,
{
    let mut adrift = false;
    loop {
        // The set ends the run with this supervisor.
        let mut running = JoinSet::new();
        running.spawn(run(adrift));
        let ended = match running.join_next().await {
            Some(Ok(ended)) => Run::Ended(ended),
            Some(Err(error)) if error.is_panic() => Run::Died,
            Some(Err(_)) | None => return,
        };
        if !restarts("command", ended) {
            return;
        }
        adrift = true;
        tokio::time::sleep(RESTART_PAUSE).await;
    }
}

/// What the lane's console had started ends with the lane: nothing reads its samples now.
struct LaneLoss(OfficeTerminals);

impl Drop for LaneLoss {
    fn drop(&mut self) {
        self.0.statistics().stop();
        self.0.stop_waits();
    }
}

/// The signals the reader wants written between two frames. They are never queued behind
/// frames and never dropped.
#[derive(Default)]
struct Signals {
    ask: AtomicBool,
    mark: AtomicBool,
    wake: Notify,
}

impl Signals {
    fn raise(&self, signal: &AtomicBool) {
        signal.store(true, Ordering::Release);
        self.wake.notify_one();
    }
}

struct Lane {
    terminals: OfficeTerminals,
    outbound: mpsc::Sender<Frame>,
    signals: Arc<Signals>,
    permits: Arc<Semaphore>,
    waits: Arc<Semaphore>,
    /// Requests being answered, the event forwarder and the writer. They end with the lane.
    work: JoinSet<io::Result<()>>,
    /// When a reader that is still lost asks again.
    asks_again: Option<Instant>,
}

async fn serve(
    socket: Arc<UnixStream>,
    terminals: OfficeTerminals,
    adrift: bool,
) -> io::Result<()> {
    let (outbound, queue) = mpsc::channel(OUTBOUND);
    let mut lane = Lane {
        outbound,
        signals: Arc::default(),
        permits: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
        waits: Arc::new(Semaphore::new(usize::from(MAX_WAIT_REPLIES))),
        work: JoinSet::new(),
        asks_again: None,
        terminals,
    };
    lane.work
        .spawn(write(socket.clone(), queue, lane.signals.clone()));
    lane.work
        .spawn(forward(lane.terminals.events(), lane.outbound.clone()));
    let mut reader = if adrift {
        lane.ask();
        Deframer::adrift()
    } else {
        Deframer::default()
    };
    loop {
        while let Some(taken) = reader.take(Instant::now().into_std()) {
            lane.take(taken);
        }
        let wake = reader
            .deadline()
            .map(Instant::from_std)
            .or(lane.asks_again.filter(|_| reader.lost()));
        tokio::select! {
            read = read_some(&socket, reader.received()) => {
                if read? == 0 {
                    return Ok(());
                }
            }
            () = sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {
                if reader.lost() {
                    lane.ask();
                }
            }
            // The writer and the forwarder never return while the lane is sound.
            Some(ended) = lane.work.join_next() => ended.map_err(io::Error::other)??,
        }
    }
}

impl Lane {
    fn take(&mut self, taken: Taken) {
        match taken {
            Taken::Document(document) => self.admit(&document),
            Taken::Lost => self.ask(),
            Taken::Asked => self.signals.raise(&self.signals.mark),
            Taken::Found => self.asks_again = None,
        }
    }

    fn ask(&mut self) {
        self.signals.raise(&self.signals.ask);
        self.asks_again = Some(Instant::now() + FRAME_DEADLINE);
    }

    /// Start answering one request. Nothing here waits: a request over the limit is refused,
    /// and a document that is no request costs only itself.
    fn admit(&mut self, document: &[u8]) {
        let request = match Request::decode(document) {
            Ok(request) => request,
            Err(Malformed::Operation(id)) => return self.refuse(id, Refusal::INVALID),
            Err(Malformed::Frame) => return,
        };
        let permits = match request.operation {
            Operation::WaitCompletion { .. }
            | Operation::AwaitClaudeStartup { .. }
            | Operation::AwaitSessionDialog { .. }
            | Operation::AwaitSessionPaneDeadline { .. }
            | Operation::AwaitSessionProbe { .. } => &self.waits,
            _ => &self.permits,
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            return self.refuse(request.id, Refusal::BUSY);
        };
        let (terminals, outbound) = (self.terminals.clone(), self.outbound.clone());
        self.work.spawn(async move {
            let frame = answer_alone(terminals, request).await;
            // The permit is held until the console has room for the answer, so a console
            // that stopped reading is refused as busy and holds a bounded number of answers.
            let _ = outbound.send(frame).await;
            drop(permit);
            Ok(())
        });
    }

    /// A console that has left this many frames unread gets no refusal either: its own
    /// deadline answers the request.
    fn refuse(&self, id: RequestId, refusal: Refusal) {
        let _ = self.outbound.try_send(Frame::Refused {
            id,
            generation: self.terminals.generation(),
            refusal,
        });
    }
}

/// The answer to one request, on a task of its own. A handler that panics refuses its own request
/// with 503 and leaves the lane and every other request alone. This holds where the front
/// unwinds, as in tests; the release front aborts on a panic, and its process supervisor
/// restarts it (see `docs/typescript-migration.md`, "The terminal lane").
async fn answer_alone(terminals: OfficeTerminals, request: Request) -> Frame {
    let id = request.id;
    let task = tokio::spawn({
        let terminals = terminals.clone();
        async move { answer(&terminals, request).await }
    });
    let _stop = Stop(task.abort_handle());
    task.await.unwrap_or_else(|_| Frame::Refused {
        id,
        generation: terminals.generation(),
        refusal: Refusal::UNAVAILABLE,
    })
}

/// Ends the request's task with the lane that started it.
struct Stop(AbortHandle);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn answer(terminals: &OfficeTerminals, request: Request) -> Frame {
    let id = request.id;
    if matches!(
        request.operation,
        Operation::WaitCompletion { .. }
            | Operation::AwaitSessionDialog { .. }
            | Operation::AwaitSessionPaneDeadline { .. }
            | Operation::AwaitSessionProbe { .. }
    ) {
        let answer = terminals.answer(request.operation).await;
        return Frame::answered(id, answer.generation, answer.reply);
    }
    match timeout(ANSWER_DEADLINE, terminals.answer(request.operation)).await {
        Ok(answer) => Frame::answered(id, answer.generation, answer.reply),
        Err(_) => Frame::Refused {
            id,
            generation: terminals.generation(),
            refusal: Refusal::UNAVAILABLE,
        },
    }
}

/// Events are the newest state, never a queue: one the console has no room for is dropped
/// and the next sample replaces it.
async fn forward(mut events: Events, outbound: mpsc::Sender<Frame>) -> io::Result<()> {
    while let Some((generation, event)) = events.next().await {
        let _ = outbound.try_send(Frame::Event { generation, event });
    }
    std::future::pending().await
}

/// The only writer of the lane. A frame it began is always finished, however long the
/// console takes to read, so the console never loses its place to a deadline of the front's.
async fn write(
    socket: Arc<UnixStream>,
    mut frames: mpsc::Receiver<Frame>,
    signals: Arc<Signals>,
) -> io::Result<()> {
    loop {
        if signals.ask.swap(false, Ordering::AcqRel) {
            write_all(&socket, &ASK).await?;
        }
        if signals.mark.swap(false, Ordering::AcqRel) {
            write_all(&socket, &MARK).await?;
        }
        tokio::select! {
            () = signals.wake.notified() => {}
            Some(frame) = frames.recv() => {
                // A frame too large to send is not sent: the console's deadline answers.
                let Ok(document) = frame.encode() else { continue };
                let Ok(head) = prefix(&document) else { continue };
                write_all(&socket, &[&head[..], &document].concat()).await?;
            }
        }
    }
}

async fn write_all(socket: &UnixStream, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        socket.writable().await?;
        match socket.try_write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => bytes = &bytes[count..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// More bytes of the lane; 0 once the console has closed it. Dropping this future loses
/// nothing, so it may race the lane's other work.
async fn read_some(socket: &UnixStream, received: &mut Vec<u8>) -> io::Result<usize> {
    loop {
        socket.readable().await?;
        match socket.try_read_buf(received) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            read => return read,
        }
    }
}
