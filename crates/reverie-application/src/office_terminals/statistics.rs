//! Process statistics of the Office's panes, sampled on the owner's own interval.
use super::Generations;
use reverie_contracts::{
    terminal_lane_v1::{Interval, MuxName, Pane, PanePid, Panes, Row, Rows},
    tmux_panes,
};
use reverie_core::revision::Generation;
use reverie_host::tmux_observation::{
    self,
    process_stats::{self, ProcessStats, Scope},
};
use std::{
    collections::{BTreeMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at, timeout},
};

/// One reading of the socket and the process table never takes longer than this.
const READ_DEADLINE: Duration = Duration::from_secs(2);

/// A published sample and the owner generation it was published at.
pub(super) type Sample = (Generation, Rows);

/// Where pane usage comes from.
pub trait PaneHost: Send + Sync + 'static {
    /// One bounded reading: a row for every live pane the socket shows whose process the
    /// process table also shows. Empty when either could not be read.
    fn observe(&self) -> Pin<Box<dyn Future<Output = Vec<Row>> + Send + '_>>;
}

/// A tmux socket of this host and the host's process table.
pub struct OfficeSocket {
    socket: String,
}

impl OfficeSocket {
    /// The socket the installed Office environment names.
    pub fn installed() -> Self {
        Self::named(tmux_observation::office_socket_name())
    }

    pub fn named(socket: String) -> Self {
        Self { socket }
    }
}

impl PaneHost for OfficeSocket {
    fn observe(&self) -> Pin<Box<dyn Future<Output = Vec<Row>> + Send + '_>> {
        Box::pin(async move {
            let reading = timeout(READ_DEADLINE, async {
                tokio::join!(
                    tmux_observation::liveness(&self.socket),
                    process_stats::snapshot()
                )
            });
            match reading.await {
                Ok((Some(live), Some(sample))) => {
                    live_rows(&live, |pid| sample.stats(pid, Scope::PaneAndChildren))
                }
                _ => Vec::new(),
            }
        })
    }
}

/// The rows of one tmux liveness report: each running pane of an Office session, once, with
/// the usage of its process and direct children. A pane that exited, a session that is not
/// the Office's and a process the table does not show have no row.
pub fn live_rows(live: &str, usage: impl Fn(i32) -> Option<ProcessStats>) -> Vec<Row> {
    let panes = tmux_panes::live_panes(live)
        .filter_map(|(name, pid)| {
            Some(Pane {
                mux_name: MuxName::parse(name)?,
                pid: PanePid::try_new(pid)?,
            })
        })
        .map(|pane| ((pane.mux_name.clone(), pane.pid), pane))
        .collect::<BTreeMap<_, _>>();
    panes
        .into_values()
        .filter_map(|pane| {
            let stats = usage(pane.pid.get())?;
            Row::try_new(
                pane,
                stats.memory_mb,
                stats.cpu_percent,
                stats.child_count,
                stats.updated_at,
            )
        })
        .collect()
}

/// The actor that owns the sampling interval. Cloning shares it.
#[derive(Clone)]
pub struct ProcessStatistics(Arc<Shared>);

struct Shared {
    host: Box<dyn PaneHost>,
    generations: Arc<Generations>,
    /// Called after the running interval changed, with no lock of this actor held.
    changed: Arc<dyn Fn() + Send + Sync>,
    sampler: Mutex<Option<Sampler>>,
    feed: watch::Sender<Option<Sample>>,
}

/// The running interval. Replacing or dropping it ends the task.
struct Sampler {
    started: Generation,
    interval: Interval,
    task: JoinHandle<()>,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ProcessStatistics {
    pub(super) fn new(
        host: impl PaneHost,
        generations: Arc<Generations>,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self(Arc::new(Shared {
            host: Box::new(host),
            generations,
            changed,
            sampler: Mutex::new(None),
            feed: watch::Sender::new(None),
        }))
    }

    pub(super) fn feed(&self) -> watch::Receiver<Option<Sample>> {
        self.0.feed.subscribe()
    }

    /// Sample every live pane at `interval` from now on, replacing a running interval. The
    /// first sample is published one interval from now. Must be called on the Office runtime.
    pub fn start(&self, interval: Interval) -> Generation {
        let mut sampler = self.0.sampler();
        let started = self.0.generations.advance();
        let task = tokio::spawn(sample(Arc::downgrade(&self.0), started, interval));
        *sampler = Some(Sampler {
            started,
            interval,
            task,
        });
        drop(sampler);
        (self.0.changed)();
        started
    }

    /// The interval of the running sampler, read from memory.
    pub fn interval(&self) -> Option<Interval> {
        self.0.sampler().as_ref().map(|running| running.interval)
    }

    /// End the interval. Nothing is published after this returns.
    pub fn stop(&self) -> Generation {
        let mut sampler = self.0.sampler();
        if sampler.take().is_none() {
            return self.0.generations.current();
        }
        self.0.feed.send_replace(None);
        let stopped = self.0.generations.advance();
        drop(sampler);
        (self.0.changed)();
        stopped
    }

    /// One sample now, of the asked panes the live socket confirms by name and process id.
    pub async fn read(&self, panes: &Panes) -> Rows {
        let asked = panes.as_slice().iter().collect::<HashSet<_>>();
        let live = self.0.host.observe().await;
        Rows::bounded(live.into_iter().filter(|row| asked.contains(row.pane())))
    }
}

impl Shared {
    fn sampler(&self) -> std::sync::MutexGuard<'_, Option<Sampler>> {
        self.sampler.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publish only for the interval that is still the running one.
    fn publish(&self, started: Generation, rows: Vec<Row>) {
        let sampler = self.sampler();
        if sampler.as_ref().map(|running| running.started) == Some(started) {
            let sample = (self.generations.current(), Rows::bounded(rows));
            self.feed.send_replace(Some(sample));
        }
    }
}

async fn sample(shared: Weak<Shared>, started: Generation, interval: Interval) {
    let period = interval.duration();
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let rows = shared.host.observe().await;
        shared.publish(started, rows);
    }
}
