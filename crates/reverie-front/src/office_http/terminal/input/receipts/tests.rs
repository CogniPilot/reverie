use super::*;
use reverie_store::terminal_receipts::{Tag, input_hold};
use std::{
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::sync::oneshot;

const SESSION: &str = "fixture-tab";

struct Fixture {
    root: PathBuf,
    owner: Arc<InputOwner>,
    reader: Reader,
}

impl Fixture {
    fn new() -> Self {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "input-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        let root = path.canonicalize().unwrap();
        Self {
            owner: Arc::new(InputOwner::acquire(&root).unwrap()),
            reader: Reader::new(Some(root.clone())),
            root,
        }
    }

    fn pending(&self) -> Option<Reservation> {
        input_hold(&self.root, SESSION).unwrap().pending
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn attempt(root: &Path, id: &str) -> Result<Admission, StoreError> {
    let tag = Tag {
        client_id: "combined".into(),
        seq: 1,
        fingerprint: "a".repeat(64),
    };
    terminal_receipts::reserve(root, id, tag, "b".repeat(64))
}

async fn stall_reservation(fixture: &Fixture) -> Result<Admission, Problem> {
    let (entered, started) = oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let mut work = std::pin::pin!(reserve(
        &fixture.reader,
        &fixture.owner,
        SESSION,
        move |root, id| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            attempt(root, id)
        },
    ));
    tokio::select! {
        _ = &mut work => panic!("reservation did not start"),
        progress = started => progress.unwrap(),
    }
    tokio::time::advance(READ_TIMEOUT * 2).await;
    tokio::select! {
        biased;
        _ = &mut work => panic!("the writer must stay attached to its flight"),
        () = tokio::task::yield_now() => (),
    }
    release.send(()).unwrap();
    work.await
}

#[tokio::test(start_paused = true)]
async fn delayed_reservation_does_not_leave_a_hold_on_undispatched_input() {
    let fixture = Fixture::new();
    let _flight = fixture.owner.begin_input(SESSION).unwrap();
    let result = stall_reservation(&fixture).await;
    assert!(matches!(result, Err(problem) if problem.error == NOT_ISSUED.error));
    assert!(fixture.pending().is_none());
    assert!(matches!(
        attempt(&fixture.root, SESSION),
        Ok(Admission::Reserved(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn delayed_duplicate_cannot_clear_an_earlier_unknown_outcome() {
    let fixture = Fixture::new();
    let _flight = fixture.owner.begin_input(SESSION).unwrap();
    let Admission::Reserved(prior) = attempt(&fixture.root, SESSION).unwrap() else {
        panic!("expected pending input");
    };
    let result = stall_reservation(&fixture).await;
    assert!(matches!(result, Ok(Admission::Held)));
    assert_eq!(fixture.pending(), Some(prior));
}

#[tokio::test(start_paused = true)]
async fn an_admission_timeout_never_starts_a_late_write() {
    let fixture = Fixture::new();
    let _flight = fixture.owner.begin_input(SESSION).unwrap();
    let (entered, started) = oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let mut read = std::pin::pin!(fixture.reader.read_from(move |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
        Ok(())
    }));
    tokio::select! {
        _ = &mut read => panic!("read did not start"),
        progress = started => progress.unwrap(),
    }
    let mut work = std::pin::pin!(reserve(&fixture.reader, &fixture.owner, SESSION, attempt));
    tokio::select! {
        biased;
        _ = &mut work => panic!("an occupied slot must delay admission"),
        () = tokio::task::yield_now() => (),
    }
    tokio::time::advance(READ_TIMEOUT * 2).await;
    assert!(read.await.is_err());
    assert!(matches!(work.await, Err(problem) if problem.status == BUSY.status));
    release.send(()).unwrap();
    fixture.reader.read_from(|_| Ok(())).await.unwrap();
    assert!(fixture.pending().is_none());
}
