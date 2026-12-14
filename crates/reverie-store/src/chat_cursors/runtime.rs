//! The retained cursor map owns its save schedule and serializes publication.
use super::{
    BoardPosition, CursorFile, Mark, Marks, SeenRow,
    positions::{self, BOARD_POSITION},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant},
};

const DEBOUNCE: Duration = Duration::from_secs(1);
const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Cursors {
    inner: Arc<Inner>,
}

struct Inner {
    kind: CursorFile,
    root: Option<PathBuf>,
    state: Mutex<State>,
    scheduled: Condvar,
    writer: Mutex<()>,
}

struct State {
    marks: Marks,
    revision: String,
    generation: u64,
    published: u64,
    loading: u64,
    deadline: Option<Instant>,
    held: bool,
    stopped: bool,
    worker: bool,
}

impl Cursors {
    pub fn new(kind: CursorFile, root: Option<PathBuf>) -> Self {
        let inner = Arc::new(Inner {
            kind,
            root,
            state: Mutex::new(State {
                marks: Marks::new(),
                revision: "missing".to_owned(),
                generation: 0,
                published: 0,
                loading: 0,
                deadline: None,
                held: false,
                stopped: false,
                worker: false,
            }),
            scheduled: Condvar::new(),
            writer: Mutex::new(()),
        });
        Self { inner }
    }

    pub fn load(&self) {
        let Some(root) = &self.inner.root else { return };
        let (generation, loading) = {
            let mut state = self.inner.state();
            state.loading += 1;
            (state.generation, state.loading)
        };
        let deadline = Instant::now() + IO_TIMEOUT;
        let (done, complete) = mpsc::sync_channel(1);
        let inner = Arc::clone(&self.inner);
        let root = root.clone();
        let worker = thread::Builder::new()
            .name("reverie-chat-cursor-load".to_owned())
            .spawn(move || {
                let _ = done.send(inner.reload(&root, generation, loading, deadline));
            });
        if worker.is_err()
            || complete.recv_timeout(deadline.saturating_duration_since(Instant::now())) != Ok(true)
        {
            let mut state = self.inner.state();
            if state.loading == loading {
                state.hold();
                self.inner.scheduled.notify_all();
            }
        }
    }

    pub fn flush(&self) {
        let mut state = self.inner.state();
        if self.inner.root.is_none() || state.held || state.generation == state.published {
            return;
        }
        let generation = state.generation;
        if state.deadline.is_some() {
            state.deadline = Some(Instant::now());
            self.inner.scheduled.notify_all();
        }
        let (mut state, _) = self
            .inner
            .scheduled
            .wait_timeout_while(state, IO_TIMEOUT, |state| {
                !state.held && state.published < generation
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.published < generation {
            state.hold();
            self.inner.scheduled.notify_all();
        }
    }

    pub fn get(&self, session: &str, room: &str) -> Option<Mark> {
        self.inner.state().marks.get(session)?.get(room).cloned()
    }

    pub fn board(&self, session: &str) -> Option<BoardPosition> {
        self.get(session, BOARD_POSITION).map(positions::board)
    }

    pub fn seen(&self, session: &str, room: &str, rows: &[SeenRow], received: &[String]) -> bool {
        if self.inner.kind != CursorFile::Seen || received.is_empty() {
            return false;
        }
        self.update(|marks| positions::seen(marks, session, room, rows, received))
    }

    /// Equal-time legacy digest IDs still use the console's locale ordering.
    /// Accept its observation only if the compared previous ID is still current.
    pub fn digest_room(
        &self,
        session: &str,
        room: &str,
        mark: Mark,
        tied_after: Option<&str>,
    ) -> bool {
        if self.inner.kind != CursorFile::Digest || room == BOARD_POSITION {
            return false;
        }
        self.update(|marks| {
            positions::advance(marks, session, room, mark, |prior, next| {
                prior.message_id != next.message_id && tied_after == Some(prior.message_id.as_str())
            })
        })
    }

    pub fn digest_board(&self, session: &str, at: f64, versions: &[String]) -> bool {
        if self.inner.kind != CursorFile::Digest {
            return false;
        }
        let Ok(message_id) = serde_json::to_string(versions) else {
            return false;
        };
        self.update(|marks| {
            positions::advance(
                marks,
                session,
                BOARD_POSITION,
                Mark { message_id, at },
                |prior, next| prior.message_id != next.message_id,
            )
        })
    }

    pub fn forget(&self, session: Option<&str>, room: Option<&str>) {
        self.update(|marks| match (session, room) {
            (Some(session), None) => marks.shift_remove(session).is_some(),
            (Some(session), Some(room)) => marks
                .get_mut(session)
                .is_some_and(|rooms| rooms.shift_remove(room).is_some()),
            (None, Some(room)) => {
                let mut removed = false;
                for rooms in marks.values_mut() {
                    removed |= rooms.shift_remove(room).is_some();
                }
                removed
            }
            (None, None) => false,
        });
    }

    fn update(&self, apply: impl FnOnce(&mut Marks) -> bool) -> bool {
        let mut state = self.inner.state();
        if !apply(&mut state.marks) {
            return false;
        }
        state.generation += 1;
        if self.inner.root.is_some() && !state.held && state.deadline.is_none() {
            state.deadline = Some(Instant::now() + DEBOUNCE);
            if !state.worker {
                state.worker = true;
                drop(state);
                self.inner.start();
            }
        }
        true
    }
}

impl Drop for Cursors {
    fn drop(&mut self) {
        self.inner.state().stopped = true;
        self.inner.scheduled.notify_all();
    }
}

impl State {
    fn hold(&mut self) {
        if !self.held {
            eprintln!(
                "[chatroom] Cursor storage unavailable or changed. Keeping new reads in memory until reload."
            );
        }
        self.held = true;
        self.deadline = None;
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn start(self: &Arc<Self>) {
        let runner = Arc::clone(self);
        if thread::Builder::new()
            .name("reverie-chat-cursors".to_owned())
            .spawn(move || runner.run())
            .is_err()
        {
            let mut state = self.state();
            state.worker = false;
            state.hold();
            self.scheduled.notify_all();
        }
    }

    fn reload(&self, root: &Path, generation: u64, loading: u64, deadline: Instant) -> bool {
        let _gate = lock(&self.writer);
        if Instant::now() >= deadline {
            return false;
        }
        let loaded = self.kind.read(root);
        let mut state = self.state();
        if state.loading != loading || Instant::now() >= deadline {
            return false;
        }
        match loaded {
            Ok(snapshot) if state.generation == generation => {
                state.marks = snapshot.marks;
                state.revision = snapshot.revision;
                state.published = generation;
                state.deadline = None;
                state.held = false;
            }
            _ => state.hold(),
        }
        self.scheduled.notify_all();
        true
    }

    fn run(&self) {
        loop {
            let mut state = self.state();
            let Some(deadline) = state.deadline.filter(|_| !state.stopped) else {
                state.worker = false;
                return;
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                drop(state);
                self.save();
            } else {
                let _ = self.scheduled.wait_timeout(state, remaining);
            }
        }
    }

    fn save(&self) {
        let Some(root) = &self.root else { return };
        let _gate = lock(&self.writer);
        let snapshot = {
            let mut state = self.state();
            let due = state.deadline.is_some_and(|due| due <= Instant::now());
            if state.stopped || state.held || !due {
                return;
            }
            state.deadline = None;
            (
                state.marks.clone(),
                state.revision.clone(),
                state.generation,
            )
        };
        let saved = self
            .kind
            .save(root, &snapshot.1, &positions::encode(&snapshot.0));
        let mut state = self.state();
        match saved {
            Ok(revision) => {
                state.revision = revision;
                state.published = snapshot.2;
            }
            Err(_) => state.hold(),
        }
        self.scheduled.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
