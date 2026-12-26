use super::{Changes, source_name};
use rustix::{
    fd::OwnedFd,
    fs::inotify::{self, CreateFlags, ReadFlags, Reader, WatchFlags},
    io::Errno,
};
use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    io,
    mem::{MaybeUninit, take},
    path::Path,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
    time::Duration,
};
use tokio::{sync::Notify, time::MissedTickBehavior};

const MAX_EVENTS: usize = 512;
const POLL: Duration = Duration::from_millis(40);
static RUNTIME: Mutex<Weak<Runtime>> = Mutex::new(Weak::new());

struct Runtime {
    fd: OwnedFd,
    subscribers: Mutex<HashMap<i32, Vec<Weak<Pending>>>>,
    driver: OnceLock<()>,
}

#[derive(Default)]
struct Pending {
    batch: Mutex<Batch>,
    ready: Notify,
}

#[derive(Default)]
struct Batch {
    files: BTreeSet<String>,
    rescan: bool,
    retired: bool,
}

pub struct DirectoryWatch {
    runtime: Arc<Runtime>,
    key: i32,
    pending: Arc<Pending>,
}

impl DirectoryWatch {
    /// Install the watch before enumerating the directory so intervening writes stay queued.
    pub fn open(path: &Path) -> io::Result<Self> {
        let runtime = Runtime::shared()?;
        let pending = Arc::new(Pending::default());
        let key = runtime.register(path, &pending)?;
        Ok(Self {
            runtime,
            key,
            pending,
        })
    }

    pub async fn observe<F, Fut>(self, mut publish: F) -> io::Result<()>
    where
        F: FnMut(Changes) -> Fut,
        Fut: Future<Output = bool>,
    {
        self.runtime.start();
        loop {
            self.pending.ready.notified().await;
            let batch = take(
                &mut *self
                    .pending
                    .batch
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
            );
            if batch.retired {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Subagent directory was removed or moved",
                ));
            }
            let changes = Changes {
                files: batch.files.into_iter().collect(),
                rescan: batch.rescan,
            };
            if (changes.rescan || !changes.files.is_empty()) && !publish(changes).await {
                return Ok(());
            }
        }
    }
}

impl Drop for DirectoryWatch {
    fn drop(&mut self) {
        let mut subscribers = self
            .runtime
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(listeners) = subscribers.get_mut(&self.key) {
            listeners.retain(|listener| listener.as_ptr() != Arc::as_ptr(&self.pending));
            if listeners.is_empty() {
                subscribers.remove(&self.key);
                let _ = inotify::remove_watch(&self.runtime.fd, self.key);
            }
        }
    }
}

impl Runtime {
    fn shared() -> io::Result<Arc<Self>> {
        let mut slot = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(runtime) = slot.upgrade() {
            return Ok(runtime);
        }
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let runtime = Arc::new(Self {
            fd,
            subscribers: Mutex::default(),
            driver: OnceLock::new(),
        });
        *slot = Arc::downgrade(&runtime);
        Ok(runtime)
    }

    fn register(&self, path: &Path, pending: &Arc<Pending>) -> io::Result<i32> {
        let flags = WatchFlags::CREATE
            | WatchFlags::MODIFY
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::MOVED_TO
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::ONLYDIR;
        let mut subscribers = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = inotify::add_watch(&self.fd, path, flags)?;
        subscribers
            .entry(key)
            .or_default()
            .push(Arc::downgrade(pending));
        Ok(key)
    }

    fn start(self: &Arc<Self>) {
        self.driver.get_or_init(|| {
            tokio::spawn(poll_events(Arc::downgrade(self)));
        });
    }

    fn drain(&self) {
        let mut buffer = [MaybeUninit::uninit(); 8192];
        let mut reader = Reader::new(&self.fd, &mut buffer);
        let mut subscribers = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for _ in 0..MAX_EVENTS {
            match reader.next() {
                Ok(event) => dispatch(&mut subscribers, &event),
                Err(Errno::AGAIN) => return,
                Err(_) => {
                    subscribers
                        .values()
                        .for_each(|listeners| update(listeners, |batch| batch.retired = true));
                    return;
                }
            }
        }
        for listeners in subscribers.values() {
            update(listeners, |batch| batch.rescan = true);
        }
    }
}

async fn poll_events(runtime: Weak<Runtime>) {
    let mut interval = tokio::time::interval(POLL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let Some(runtime) = runtime.upgrade() else {
            return;
        };
        runtime.drain();
    }
}

fn dispatch(subscribers: &mut HashMap<i32, Vec<Weak<Pending>>>, event: &inotify::Event<'_>) {
    let flags = event.events();
    if flags.contains(ReadFlags::QUEUE_OVERFLOW) {
        for listeners in subscribers.values() {
            update(listeners, |batch| batch.rescan = true);
        }
    } else if flags.intersects(ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF | ReadFlags::IGNORED) {
        if let Some(listeners) = subscribers.get(&event.wd()) {
            update(listeners, |batch| batch.retired = true);
        }
    } else if let (Some(listeners), Some(name)) = (
        subscribers.get(&event.wd()),
        event
            .file_name()
            .and_then(|name| name.to_str().ok())
            .filter(|name| source_name(name)),
    ) {
        update(listeners, |batch| {
            if batch.files.len() >= MAX_EVENTS {
                batch.rescan = true;
            } else {
                batch.files.insert(name.to_owned());
            }
        });
    }
}

fn update(listeners: &[Weak<Pending>], action: impl Fn(&mut Batch)) {
    for listener in listeners.iter().filter_map(Weak::upgrade) {
        action(
            &mut listener
                .batch
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        listener.ready.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, future, os::unix::fs::symlink};

    async fn first_batch(watch: DirectoryWatch) -> Changes {
        let mut first = None;
        let observed = watch.observe(|batch| {
            first = Some(batch);
            future::ready(false)
        });
        tokio::time::timeout(Duration::from_secs(2), observed)
            .await
            .unwrap()
            .unwrap();
        first.unwrap()
    }

    #[tokio::test]
    async fn shared_watches_keep_early_updates_scoped_and_report_queue_limits() {
        let directory = env::temp_dir().join(format!(
            "reverie-subagent-notifications-{}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        let sibling = directory.join("sibling");
        fs::create_dir(&sibling).unwrap();
        let alias = directory.join("alias");
        symlink(&sibling, &alias).unwrap();
        let watch = DirectoryWatch::open(&directory).unwrap();
        let other = DirectoryWatch::open(&alias).unwrap();
        assert!(Arc::ptr_eq(&watch.runtime, &other.runtime));

        fs::write(directory.join("journal.jsonl"), "ignored").unwrap();
        fs::write(directory.join("agent-first.jsonl"), "1\n").unwrap();
        fs::write(sibling.join("agent-other.meta.json"), "{}").unwrap();
        let (first, second) = tokio::join!(first_batch(watch), first_batch(other));
        assert_eq!(first.files, ["agent-first.jsonl"]);
        assert_eq!(second.files, ["agent-other.meta.json"]);
        assert!(!first.rescan && !second.rescan);

        let flooded = DirectoryWatch::open(&directory).unwrap();
        for index in 0..MAX_EVENTS {
            fs::write(directory.join(format!("agent-file-{index}.jsonl")), "1\n").unwrap();
        }
        assert!(first_batch(flooded).await.rescan);
        fs::remove_dir_all(&directory).unwrap();
    }
}
