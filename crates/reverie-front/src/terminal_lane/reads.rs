//! The synchronous terminal lane: one read at a time, answered while the console waits.
//!
//! The console blocks its only thread on each answer, so this lane has a thread of its own:
//! an answer never queues behind the runtime, the stream channel or the asynchronous lane,
//! and the handler is not `async`, so it cannot wait on anything the console must do.
use super::{RESTART_PAUSE, Run, restarts};
use reverie_application::office_terminals::OfficeTerminals;
use reverie_contracts::terminal_lane_v1::{
    ASK, Deframer, FRAME_DEADLINE, Frame, MARK, Malformed, Read, Refusal, Request, RequestId,
    Taken, prefix,
};
use std::{
    io::{self, Read as _, Write as _},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::Instant,
};

#[cfg(test)]
mod tests;

pub(crate) struct ReadLane(UnixStream);

impl ReadLane {
    /// Serve `socket` on a new thread until the console closes it or the lane is dropped.
    pub(crate) fn start(socket: UnixStream, terminals: OfficeTerminals) -> io::Result<Self> {
        // The read deadline wakes the thread for a frame the console left unfinished. A
        // write waits as long as the console takes: an answer begun is always finished.
        socket.set_read_timeout(Some(FRAME_DEADLINE))?;
        socket.set_write_timeout(None)?;
        let lane = socket.try_clone()?;
        let answered = Answered::default();
        thread::Builder::new()
            .name("terminal-reads".into())
            .spawn(move || {
                supervise(|adrift| {
                    let (mut served, terminals) = (socket.try_clone()?, terminals.clone());
                    let answered = answered.clone();
                    thread::Builder::new()
                        .name("terminal-read-lane".into())
                        .spawn(move || serve(&mut served, &terminals, &answered, adrift))
                });
                // The lane keeps another handle to the socket: closing this one alone
                // would leave the console waiting on a lane nobody serves.
                let _ = socket.shutdown(Shutdown::Both);
            })?;
        Ok(Self(lane))
    }
}

impl Drop for ReadLane {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// Run the lane until its descriptor is finished, starting it again whenever its thread dies.
fn supervise(mut run: impl FnMut(bool) -> io::Result<thread::JoinHandle<io::Result<()>>>) {
    let mut adrift = false;
    loop {
        let ended = match run(adrift).map(thread::JoinHandle::join) {
            Ok(Ok(ended)) => Run::Ended(ended),
            Ok(Err(_)) => Run::Died,
            Err(error) => Run::Ended(Err(error)),
        };
        if !restarts("read", ended) {
            return;
        }
        adrift = true;
        thread::sleep(RESTART_PAUSE);
    }
}

fn serve(
    socket: &mut UnixStream,
    terminals: &OfficeTerminals,
    answered: &Answered,
    adrift: bool,
) -> io::Result<()> {
    let mut reader = if adrift {
        socket.write_all(&ASK)?;
        Deframer::adrift()
    } else {
        Deframer::default()
    };
    let mut chunk = [0; 4096];
    // Bytes arrived for a reader that was lost, and nothing has been asked since.
    let mut unheard = false;
    loop {
        while let Some(taken) = reader.take(Instant::now()) {
            match taken {
                Taken::Document(document) => reply(socket, terminals, answered, &document)?,
                Taken::Lost => socket.write_all(&ASK)?,
                Taken::Asked => socket.write_all(&MARK)?,
                Taken::Found => {}
            }
        }
        // The console sends only while it waits for an answer. If it still writes to a
        // reader that stays lost, the ask did not reach it.
        if unheard && reader.lost() {
            socket.write_all(&ASK)?;
        }
        unheard = false;
        match socket.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                unheard = reader.lost();
                reader.received().extend_from_slice(&chunk[..count]);
            }
            Err(error) if waits(&error) => {}
            Err(error) => return Err(error),
        }
    }
}

fn waits(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// The last request this lane answered, with the answer's bytes. The console writes a
/// request again when either side lost its place while it was in flight. A request may
/// change the registry, so it is carried out once and its answer is repeated.
#[derive(Clone, Default)]
pub(crate) struct Answered(Arc<Mutex<Option<Last>>>);

struct Last {
    id: RequestId,
    /// `None` while the request is being carried out.
    answer: Option<Vec<u8>>,
}

/// What the lane knows of a request it has seen before.
enum Seen {
    Answered(Vec<u8>),
    /// Begun and never answered: the thread serving it died. It may have changed the registry.
    Interrupted,
}

impl Answered {
    fn repeated(&self, id: RequestId) -> Option<Seen> {
        let last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let last = last.as_ref().filter(|last| last.id == id)?;
        Some(match &last.answer {
            Some(answer) => Seen::Answered(answer.clone()),
            None => Seen::Interrupted,
        })
    }

    /// Note `id` before it is carried out, so a repeat after the thread died is never run twice.
    fn begin(&self, id: RequestId) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Last { id, answer: None });
    }

    fn keep(&self, id: RequestId, answer: &[u8]) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Last {
            id,
            answer: Some(answer.to_vec()),
        });
    }
}

/// Answer one document. One that is no request gets no answer and costs only itself.
fn reply(
    socket: &mut UnixStream,
    terminals: &OfficeTerminals,
    answered: &Answered,
    document: &[u8],
) -> io::Result<()> {
    let frame = match Request::<Read>::decode(document) {
        Ok(request) => match answered.repeated(request.id) {
            Some(Seen::Answered(answer)) => return socket.write_all(&answer),
            Some(Seen::Interrupted) => Frame::Refused {
                id: request.id,
                generation: terminals.generation(),
                refusal: Refusal::UNKNOWN,
            },
            None => {
                answered.begin(request.id);
                let answer = terminals.read(request.operation);
                Frame::answered(request.id, answer.generation, answer.reply)
            }
        },
        // A command, or a read this owner does not serve.
        Err(Malformed::Operation(id)) => Frame::Refused {
            id,
            generation: terminals.generation(),
            refusal: Refusal::INVALID,
        },
        Err(Malformed::Frame) => return Ok(()),
    };
    let id = match &frame {
        Frame::Reply { id, .. } | Frame::Refused { id, .. } => Some(*id),
        Frame::Event { .. } => None,
    };
    let Ok(document) = frame.encode() else {
        return Ok(());
    };
    let Ok(head) = prefix(&document) else {
        return Ok(());
    };
    let answer = [&head[..], &document].concat();
    if let Some(id) = id {
        answered.keep(id, &answer);
    }
    // One write: the console wakes once, with the whole answer.
    socket.write_all(&answer)
}
