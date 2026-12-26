//! Pane resource measurements from a shared, bounded process-table snapshot.
use super::{DIAGNOSTIC_BYTES, run_command};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, LazyLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{process::Command, sync::Mutex};

const MAX_REPORT: usize = 8 * 1024 * 1024;
const FRESH_FOR: Duration = Duration::from_secs(2);
static CACHE: LazyLock<Mutex<Option<Cache>>> = LazyLock::new(|| Mutex::new(None));

struct Cache {
    captured: Instant,
    sample: Option<Arc<Snapshot>>,
}

#[derive(Clone, Copy)]
pub enum Scope {
    Pane,
    PaneAndChildren,
}

#[derive(Debug)]
pub struct ProcessStats {
    pub memory_mb: f64,
    pub cpu_percent: f64,
    pub child_count: u32,
    pub updated_at: u64,
}

#[derive(Clone, Copy, Default)]
struct Load {
    rss_kib: u64,
    cpu: f64,
    count: u32,
}

impl Load {
    fn add(&mut self, other: Self) {
        self.rss_kib = self.rss_kib.saturating_add(other.rss_kib);
        self.cpu += other.cpu;
        self.count = self.count.saturating_add(other.count);
    }
}

pub struct Snapshot {
    by_pid: HashMap<i32, Load>,
    direct_children: HashMap<i32, Load>,
    updated_at: u64,
}

/// Reuse the same two-second observation across overlapping Office reads.
/// An unsuccessful refresh expires on the same schedule as a successful one.
pub async fn snapshot() -> Option<Arc<Snapshot>> {
    let mut cached = CACHE.lock().await;
    if let Some(current) = cached
        .as_ref()
        .filter(|current| current.captured.elapsed() < FRESH_FOR)
    {
        return current.sample.clone();
    }
    let sample = capture().await.map(Arc::new);
    *cached = Some(Cache {
        captured: Instant::now(),
        sample: sample.clone(),
    });
    sample
}

async fn capture() -> Option<Snapshot> {
    let mut ps = Command::new("ps");
    ps.args(["-e", "-o", "pid=,ppid=,rss=,pcpu="]);
    let output = run_command(ps, MAX_REPORT, DIAGNOSTIC_BYTES).await.ok()?;
    if !output.status.success() {
        return None;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    Snapshot::parse(
        std::str::from_utf8(&output.bytes).ok()?,
        u64::try_from(now).ok()?,
    )
}

impl Snapshot {
    fn parse(text: &str, updated_at: u64) -> Option<Self> {
        let mut by_pid = HashMap::new();
        let mut direct_children = HashMap::<i32, Load>::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let (pid, parent, load) = parse_row(line)?;
            let Entry::Vacant(entry) = by_pid.entry(pid) else {
                return None;
            };
            entry.insert(load);
            if parent != pid {
                direct_children.entry(parent).or_default().add(load);
            }
        }
        Some(Self {
            by_pid,
            direct_children,
            updated_at,
        })
    }

    /// Children are counted in either scope. The fleet view also includes
    /// their memory and CPU, preserving the pane view's existing distinction.
    pub fn stats(&self, pid: i32, scope: Scope) -> Option<ProcessStats> {
        let mut load = *self.by_pid.get(&pid)?;
        let children = self.direct_children.get(&pid).copied().unwrap_or_default();
        if matches!(scope, Scope::PaneAndChildren) {
            load.add(children);
        }
        let cpu_percent = (load.cpu * 10.0).round() / 10.0;
        if !cpu_percent.is_finite() {
            return None;
        }
        Some(ProcessStats {
            memory_mb: ((load.rss_kib as f64 / 1024.0) * 10.0).round() / 10.0,
            cpu_percent,
            child_count: children.count,
            updated_at: self.updated_at,
        })
    }
}

fn parse_row(line: &str) -> Option<(i32, i32, Load)> {
    let mut fields = line.split_ascii_whitespace();
    let pid = fields.next()?.parse::<i32>().ok().filter(|pid| *pid > 0)?;
    let parent = fields.next()?.parse::<i32>().ok().filter(|pid| *pid >= 0)?;
    let rss_kib = fields.next()?.parse().ok()?;
    let cpu = fields
        .next()?
        .parse::<f64>()
        .ok()
        .filter(|cpu| cpu.is_finite() && *cpu >= 0.0)?;
    fields.next().is_none().then_some((
        pid,
        parent,
        Load {
            rss_kib,
            cpu,
            count: 1,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_sample_distinguishes_pane_usage_and_direct_children() {
        let sample = Snapshot::parse(
            "10 1 1024 1.2\n11 10 2048 3.4\n12 11 4096 30.0\n13 10 512 0.5\n",
            11,
        )
        .unwrap();
        let pane = sample.stats(10, Scope::Pane).unwrap();
        assert_eq!(
            (pane.memory_mb, pane.cpu_percent, pane.child_count),
            (1.0, 1.2, 2)
        );
        let combined = sample.stats(10, Scope::PaneAndChildren).unwrap();
        assert_eq!(
            (
                combined.memory_mb,
                combined.cpu_percent,
                combined.updated_at
            ),
            (3.5, 5.1, 11)
        );
        assert!(sample.stats(99, Scope::Pane).is_none());
    }

    #[test]
    fn refuses_malformed_or_duplicate_rows() {
        assert!(Snapshot::parse("10 1 1024 0\n10 1 0 0\n", 0).is_none());
        assert!(Snapshot::parse("10 1 1024 NaN\n", 0).is_none());
        assert!(Snapshot::parse("-1 1 0 0\n", 0).is_none());
    }
}
