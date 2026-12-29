//! The owner's writer of `mux-sessions.json`.
//!
//! The order of writes, the retry of a write that failed before it replaced the file, the
//! incident a write of unknown outcome opens, and the receipt of its repair are decided by
//! `reverie_store::mux_metadata::queue::Queue`, as they were for the console's writer. This
//! is the transport that queue needs: it runs each write on a blocking thread, wakes retries
//! and reports status changes. The document it is given is written byte for byte.
use reverie_store::{
    StoreError,
    mux_metadata::{
        self,
        queue::{
            Failure, Queue, RepairAdmission, RepairResult, Retry, Status, Ticket, Transition, Write,
        },
    },
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::watch;

#[cfg(test)]
mod tests;

/// Why the saved file may not hold the newest registry.
#[derive(Debug, PartialEq)]
pub enum Unsaved {
    /// A write failed before it replaced the file. It is tried again automatically.
    Deferred(Failure),
    /// A write's outcome is unknown. Explicit reconciliation is required.
    Unconfirmed(Failure),
}

/// Why a reconciliation did not produce a receipt.
#[derive(Debug, PartialEq)]
pub enum Unreconciled {
    /// The incident, its writer or its authorization is not what the caller named.
    Changed,
    /// Another reconciliation of this incident is still pending.
    Busy,
    /// The repair write's outcome is unknown too. The incident stays open.
    Unconfirmed(Failure),
}

struct Writer {
    queue: Queue,
    /// A drain task is writing. Only one runs, so writes reach the file in request order.
    running: bool,
}

impl Writer {
    /// Reserve the drain under the same lock as the request or retry.
    fn reserve(&mut self) -> Option<Write> {
        if self.running {
            return None;
        }
        let write = self.queue.next_write()?;
        self.running = true;
        Some(write)
    }
}

struct Shared {
    /// The runtime the writes run on. A request may come from a thread outside it.
    runtime: tokio::runtime::Handle,
    root: PathBuf,
    resource: String,
    writer: Mutex<Writer>,
    /// Refresh the terminal state page before reporting a background status change.
    republish: Arc<dyn Fn() + Send + Sync>,
    /// The newest status notice and whether a drain is running.
    changed: watch::Sender<(Option<Status>, bool)>,
}

#[derive(Clone)]
pub struct MetadataPublisher(Arc<Shared>);

fn lost(code: &str) -> Failure {
    Failure {
        code: code.into(),
        uncertain: true,
        cleanup: Vec::new(),
    }
}

fn primary_code(error: &StoreError, cleanup: &mut Vec<String>) -> &'static str {
    match error {
        StoreError::CommitUncertain { cause } => primary_code(cause, cleanup),
        StoreError::Finalization { primary, secondary } => {
            cleanup.push(secondary.code().into());
            primary_code(primary, cleanup)
        }
        other => other.code(),
    }
}

fn failure(error: &StoreError) -> Failure {
    let mut cleanup = Vec::new();
    let code = primary_code(error, &mut cleanup).into();
    Failure {
        code,
        uncertain: error.is_uncertain(),
        cleanup,
    }
}

fn diagnostic(message: &str) {
    let _ = reverie_diagnostics::stderr(format!("[office-terminals] {message}\n").as_bytes());
}

impl MetadataPublisher {
    /// A writer of the `mux-sessions.json` at `file`, with a writer id of its own. Must be
    /// called inside the Tokio runtime its writes are to run on.
    pub fn new(file: &Path) -> io::Result<Self> {
        Self::publishing(file, Arc::new(|| {}))
    }

    pub(super) fn publishing(
        file: &Path,
        republish: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        let root = file
            .parent()
            .filter(|root| root.is_absolute())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "metadata path"))?;
        let queue = Queue::fresh().map_err(io::Error::other)?;
        Ok(Self(Arc::new(Shared {
            runtime: tokio::runtime::Handle::try_current().map_err(io::Error::other)?,
            root: root.to_owned(),
            resource: Queue::resource_id(&file.to_string_lossy()),
            republish,
            writer: Mutex::new(Writer {
                queue,
                running: false,
            }),
            changed: watch::Sender::new((None, false)),
        })))
    }

    /// The grant selector of this file's publication, unchanged from the console's writer.
    pub fn resource_id(&self) -> &str {
        &self.0.resource
    }

    pub fn status(&self) -> Status {
        self.writer().queue.status()
    }

    /// Each status notice as the queue raises it.
    pub fn notices(&self) -> watch::Receiver<(Option<Status>, bool)> {
        self.0.changed.subscribe()
    }

    fn writer(&self) -> MutexGuard<'_, Writer> {
        self.0.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Save `document`, the registry as it is now. `None` records that the registry could
    /// not be captured, which opens an incident. Never waits: the newest request replaces
    /// one that has not been written yet.
    ///
    /// The registry calls this while it holds its own lock, so that documents reach the queue
    /// in the order the registry changed. The lock order is therefore registry, then writer,
    /// and nothing in this module may read the registry while it holds the writer.
    pub fn request(&self, document: Option<String>) {
        let (transition, first) = {
            let mut writer = self.writer();
            let transition = writer.queue.request(document);
            (transition, writer.reserve())
        };
        self.dispatch(transition);
        self.start(first);
    }

    /// Wait until no write is in flight, then report whether the file holds the registry.
    pub async fn flush(&self) -> Result<(), Unsaved> {
        let Some(failure) = self.idle().await.queue.failure().cloned() else {
            return Ok(());
        };
        Err(if failure.uncertain {
            Unsaved::Unconfirmed(failure)
        } else {
            Unsaved::Deferred(failure)
        })
    }

    fn idle_writer(&self) -> Option<MutexGuard<'_, Writer>> {
        let writer = self.writer();
        (!writer.running).then_some(writer)
    }

    /// A notice from an earlier drain can arrive after another writer started.
    /// Subscribe before checking and keep the lock through the caller's decision.
    async fn idle(&self) -> MutexGuard<'_, Writer> {
        let mut changed = self.0.changed.subscribe();
        loop {
            if let Some(writer) = self.idle_writer() {
                return writer;
            }
            // The sender lives in self.
            let _ = changed.changed().await;
        }
    }

    fn activity(&self) {
        self.0
            .changed
            .send_modify(|(_, running)| *running = self.writer().running);
    }

    fn start(&self, first: Option<Write>) {
        if let Some(write) = first {
            self.activity();
            self.0.runtime.spawn(self.clone().drain(write));
        }
    }

    async fn drain(self, first: Write) {
        let mut next = Some(first);
        while let Some(write) = next {
            let failed = self.publish(write.json.to_string(), None).await;
            let refused = failed.is_some();
            let transition = self.writer().queue.settle(write.ticket, failed);
            // A retry can change the delay or clear a hold without a registry
            // mutation. The page reader takes both locks, so release the writer
            // before publishing. Ordinary successful writes need no extra copy.
            if refused || transition.notice.is_some() {
                (self.0.republish)();
            }
            self.dispatch(transition);
            let mut writer = self.writer();
            next = writer.queue.next_write();
            writer.running = next.is_some();
        }
        self.activity();
    }

    /// One write on a blocking thread. `current` is asked under the document lock, before
    /// the file is replaced.
    async fn publish(&self, document: String, current: Option<Guard>) -> Option<Failure> {
        let root = self.0.root.clone();
        tokio::task::spawn_blocking(move || {
            mux_metadata::publish(&root, document.as_bytes(), || {
                current.as_ref().is_none_or(|current| current())
            })
            .err()
            .map(|error| failure(&error))
        })
        .await
        .unwrap_or_else(|_| Some(lost("MUX_METADATA_NATIVE_RESULT_LOST")))
    }

    fn dispatch(&self, transition: Transition) {
        if let Some(retry) = transition.retry {
            self.0.runtime.spawn(self.clone().retry(retry));
        }
        if let Some(message) = transition.diagnostic {
            diagnostic(message);
        }
        if let Some(notice) = transition.notice {
            self.notify(notice);
        }
    }

    async fn retry(self, retry: Retry) {
        tokio::time::sleep(Duration::from_millis(retry.delay_ms.into())).await;
        let first = {
            let mut writer = self.writer();
            if !writer.queue.wake(retry.ticket) {
                return;
            }
            writer.reserve()
        };
        self.start(first);
    }

    fn notify(&self, status: Status) {
        self.0
            .changed
            .send_modify(|(notice, _)| *notice = Some(status));
    }

    /// Repair the incident `incident` of writer `writer`: write the registry as `read` gives
    /// it and, if nothing changed meanwhile and `admitted` held throughout, close the
    /// incident with a receipt. A repeated call for a repaired incident returns its receipt.
    pub async fn reconcile(
        &self,
        writer: &str,
        incident: &str,
        read: impl Fn() -> String + Send + Sync + 'static,
        admitted: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Status, Unreconciled> {
        let admission = self
            .writer()
            .queue
            .begin_repair(writer, incident, admitted());
        let ticket = match admission {
            RepairAdmission::Replayed { receipt } => return Ok(receipt),
            RepairAdmission::Changed => return Err(Unreconciled::Changed),
            RepairAdmission::Busy => return Err(Unreconciled::Busy),
            RepairAdmission::Reserved { ticket } => ticket
                .parse::<Ticket>()
                .map_err(|_| Unreconciled::Changed)?,
        };
        let repair = Arc::new(Repair {
            publisher: self.clone(),
            ticket,
            read: Box::new(read),
            admitted: Box::new(admitted),
            refused: Mutex::new(false),
        });
        let (confirmed, problem) = repair.clone().write().await;
        let refused = *repair
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let result = self
            .writer()
            .queue
            .settle_repair(ticket, confirmed, refused, problem);
        match result {
            RepairResult::Reconciled(receipt) => {
                self.notify(receipt.clone());
                Ok(receipt)
            }
            RepairResult::Changed => Err(Unreconciled::Changed),
            RepairResult::Unconfirmed(failure) => {
                diagnostic("MUX_METADATA_RECONCILIATION_UNCONFIRMED");
                Err(Unreconciled::Unconfirmed(failure))
            }
        }
    }
}

type Guard = Box<dyn Fn() -> bool + Send + Sync>;

struct Repair {
    publisher: MetadataPublisher,
    ticket: Ticket,
    read: Box<dyn Fn() -> String + Send + Sync>,
    admitted: Guard,
    /// The guard refused at least once: the registry or the authorization changed.
    refused: Mutex<bool>,
}

impl Repair {
    /// Whether the prepared document is still the registry and the caller still admitted.
    fn current(&self) -> bool {
        let allowed = (self.admitted)();
        // The registry is read before the writer is locked. A registry change locks the
        // registry and then the writer (`MetadataPublisher::request`), so reading the registry
        // under the writer lock would take the two in the opposite order and could deadlock.
        let fresh = allowed && {
            let document = (self.read)();
            self.publisher
                .writer()
                .queue
                .repair_current(self.ticket, &document, allowed)
        };
        if !fresh {
            *self.refused.lock().unwrap_or_else(PoisonError::into_inner) = true;
        }
        fresh
    }

    /// The repair write: whether it is confirmed, and its failure when it has one.
    async fn write(self: Arc<Self>) -> (bool, Option<Failure>) {
        let publisher = self.publisher.clone();
        if !publisher
            .idle()
            .await
            .queue
            .capture_repair(self.ticket, (self.admitted)())
        {
            return (false, None);
        }
        let document = (self.read)();
        let prepared = publisher.writer().queue.prepare_repair(
            self.ticket,
            document.clone(),
            (self.admitted)(),
        );
        if !prepared {
            return (false, None);
        }
        let guard = self.clone();
        let problem = publisher
            .publish(document, Some(Box::new(move || guard.current())))
            .await;
        (problem.is_none() && self.current(), problem)
    }
}
