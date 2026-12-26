use super::*;
use reverie_contracts::terminal_lane_v1::{Interval, MuxName, Pane, PanePid, Panes, Row, Rows};
use reverie_host::tmux_observation::process_stats::ProcessStats;
use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use tokio::time::{advance, timeout};

/// A socket whose panes the test sets, counting how often it was read.
#[derive(Clone, Default)]
struct Socket {
    live: Arc<Mutex<Vec<(&'static str, i32)>>>,
    readings: Arc<AtomicU32>,
    /// How long one reading takes.
    slow: Duration,
}

impl Socket {
    fn set(&self, live: &[(&'static str, i32)]) {
        *self.live.lock().unwrap() = live.to_vec();
    }
}

impl PaneHost for Socket {
    fn observe(&self) -> Pin<Box<dyn Future<Output = Vec<Row>> + Send + '_>> {
        Box::pin(async move {
            let reading = self.readings.fetch_add(1, Ordering::SeqCst) + 1;
            tokio::time::sleep(self.slow).await;
            let live = self.live.lock().unwrap().clone();
            live.into_iter()
                .map(|(name, pid)| row(name, pid, f64::from(reading)))
                .collect()
        })
    }
}

fn pane(name: &str, pid: i32) -> Pane {
    Pane {
        mux_name: MuxName::parse(name).unwrap(),
        pid: PanePid::try_new(pid).unwrap(),
    }
}

fn row(name: &str, pid: i32, memory_mb: f64) -> Row {
    Row::try_new(pane(name, pid), memory_mb, 0.5, 1, 7).unwrap()
}

fn interval(milliseconds: u32) -> Interval {
    Interval::from_millis(milliseconds).unwrap()
}
async fn stats(events: &mut Events) -> (Generation, Rows) {
    let (generation, Event::Stats { rows }) = events.next().await.unwrap() else {
        panic!("a statistics event");
    };
    (generation, rows)
}

async fn silent(events: &mut Events, milliseconds: u64) -> bool {
    timeout(Duration::from_millis(milliseconds), events.next())
        .await
        .is_err()
}

#[test]
fn live_rows_report_each_running_office_pane_once_with_its_usage() {
    let report = "0 11 reverie-ab\n0 12 reverie-ab\n0 12 reverie-ab\n1 13 reverie-dead\n\
        0 14 someone-else\n0 15 reverie-NOT\n0 16 reverie-c0\n0 1 reverie-d0\n0 17 reverie-e0\n";
    let rows = live_rows(report, |pid| {
        (pid != 17).then_some(ProcessStats {
            memory_mb: f64::from(pid),
            cpu_percent: 1.5,
            child_count: 2,
            updated_at: 99,
        })
    });
    let reported = rows
        .iter()
        .map(|row| {
            let pane = row.pane();
            (pane.mux_name.as_str(), pane.pid.get(), row.memory_mb())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reported,
        [
            ("reverie-ab", 11, 11.0),
            ("reverie-ab", 12, 12.0),
            ("reverie-c0", 16, 16.0)
        ]
    );
    assert_eq!(
        (
            rows[0].cpu_percent(),
            rows[0].child_count(),
            rows[0].updated_at()
        ),
        (1.5, 2, 99)
    );
    assert!(
        live_rows("0 11 reverie-ab\n", |_| Some(ProcessStats {
            memory_mb: f64::NAN,
            cpu_percent: 0.0,
            child_count: 0,
            updated_at: 1,
        }))
        .is_empty()
    );
}

#[tokio::test(start_paused = true)]
async fn the_owner_samples_on_its_interval_and_stops_publishing_when_asked() {
    let socket = Socket::default();
    socket.set(&[("reverie-ab", 11), ("reverie-cd", 12)]);
    let terminals = OfficeTerminals::with_host(socket.clone());
    let mut events = terminals.events();
    let before = terminals.generation();

    let started = terminals
        .answer(Operation::StatsStart {
            interval_ms: interval(2000),
        })
        .await;
    assert_eq!(
        started.reply.unwrap(),
        Reply::StatsStarted {
            interval_ms: interval(2000)
        }
    );
    assert!(started.generation > before);
    assert!(
        silent(&mut events, 1999).await,
        "no sample before the interval"
    );
    let (generation, rows) = stats(&mut events).await;
    assert_eq!(generation, started.generation);
    assert_eq!(
        rows.as_slice(),
        [row("reverie-ab", 11, 1.0), row("reverie-cd", 12, 1.0)]
    );

    socket.set(&[("reverie-cd", 12)]);
    let (_, rows) = stats(&mut events).await;
    assert_eq!(rows.as_slice(), [row("reverie-cd", 12, 2.0)]);

    let stopped = terminals.answer(Operation::StatsStop).await;
    assert_eq!(stopped.reply, Ok(Reply::StatsStopped));
    assert!(stopped.generation > started.generation);
    let sampled = socket.readings.load(Ordering::SeqCst);
    assert!(silent(&mut events, 10_000).await, "no sample after stop");
    assert_eq!(socket.readings.load(Ordering::SeqCst), sampled);
    let again = terminals.answer(Operation::StatsStop).await;
    assert_eq!(again.generation, stopped.generation);
}

#[tokio::test(start_paused = true)]
async fn a_second_start_replaces_the_interval_and_a_late_sample_is_not_published() {
    let socket = Socket {
        slow: Duration::from_millis(300),
        ..Socket::default()
    };
    socket.set(&[("reverie-ab", 11)]);
    let terminals = OfficeTerminals::with_host(socket.clone());
    let mut events = terminals.events();
    let statistics = terminals.statistics();

    let first = statistics.start(interval(1000));
    advance(Duration::from_millis(600)).await;
    let second = statistics.start(interval(5000));
    assert!(second > first);
    assert!(
        silent(&mut events, 4999).await,
        "the first interval is gone"
    );
    assert_eq!(socket.readings.load(Ordering::SeqCst), 0);
    let (generation, _) = stats(&mut events).await;
    assert_eq!(generation, second);

    // A reading still under way when its interval is stopped is never published.
    advance(Duration::from_millis(4800)).await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert_eq!(socket.readings.load(Ordering::SeqCst), 2);
    let stopped = statistics.stop();
    assert!(silent(&mut events, 60_000).await);
    assert_eq!(socket.readings.load(Ordering::SeqCst), 2);
    assert_eq!(terminals.generation(), stopped);

    drop(terminals);
    assert_eq!(events.next().await, None);
}

#[tokio::test]
async fn a_read_returns_only_the_asked_panes_the_socket_confirms() {
    let socket = Socket::default();
    socket.set(&[("reverie-ab", 11), ("reverie-cd", 12), ("reverie-ef", 13)]);
    let terminals = OfficeTerminals::with_host(socket.clone());
    let asked = Panes::try_new(vec![
        pane("reverie-ab", 11),
        pane("reverie-cd", 99),
        pane("reverie-00", 13),
    ])
    .unwrap();
    let answer = terminals
        .answer(Operation::StatsRead { panes: asked })
        .await;
    assert_eq!(
        answer.reply.unwrap(),
        Reply::Stats {
            rows: Rows::bounded([row("reverie-ab", 11, 1.0)])
        }
    );
    assert_eq!(answer.generation, terminals.generation());
    let none = terminals.statistics().read(&Panes::default()).await;
    assert!(none.as_slice().is_empty());
}

/// What a console reads from the published state file: the header, its document, the header
/// again.
#[cfg(target_os = "linux")]
fn published(file: &std::fs::File) -> Option<(u64, reverie_contracts::terminal_lane_v1::State)> {
    use reverie_contracts::terminal_lane_v1::{Header, State};
    use std::os::unix::fs::FileExt;
    let header = || {
        let mut bytes = [0; Header::BYTES];
        file.read_exact_at(&mut bytes, 0).ok()?;
        Header::decode(bytes)
    };
    let first = header()?;
    let mut document = vec![0; first.length as usize];
    file.read_exact_at(&mut document, first.offset()).ok()?;
    assert_eq!(header(), Some(first), "nothing was published meanwhile");
    Some((first.sequence, State::decode(&document)?))
}

#[cfg(target_os = "linux")]
#[tokio::test(start_paused = true)]
async fn the_state_file_holds_what_a_read_answers_before_the_change_is_answered() {
    let (writer, reader) = reverie_host::published_file::create(c"reverie-state-test").unwrap();
    let reader = std::fs::File::from(reader);
    let terminals = OfficeTerminals::publishing(Socket::default(), writer);
    let state = |terminals: &OfficeTerminals| {
        let (sequence, state) = published(&reader).expect("a published state");
        let Ok(Reply::Status { sampling }) = terminals.read(Read::Status).reply else {
            panic!("a status");
        };
        assert_eq!(
            (state.generation, state.sampling),
            (terminals.generation(), sampling),
            "the file is the owner's memory"
        );
        (sequence, state.generation.get(), state.sampling)
    };
    assert_eq!(state(&terminals), (1, 1, None));

    let started = terminals
        .answer(Operation::StatsStart {
            interval_ms: interval(2000),
        })
        .await;
    assert_eq!(
        state(&terminals),
        (2, started.generation.get(), Some(interval(2000)))
    );
    terminals.statistics().start(interval(500));
    assert_eq!(state(&terminals), (3, 3, Some(interval(500))));
    terminals.statistics().stop();
    assert_eq!(state(&terminals), (4, 4, None));
    // Stopping what is not running changes nothing, so nothing is published.
    terminals.statistics().stop();
    assert_eq!(state(&terminals), (4, 4, None));

    // Publications alternate between the two slots: the one a reader was pointed at is
    // never the one being written.
    use reverie_contracts::terminal_lane_v1::Header;
    use std::os::unix::fs::FileExt;
    let mut slots = Vec::new();
    for _ in 0..4 {
        terminals.statistics().start(interval(500));
        let mut bytes = [0; Header::BYTES];
        reader.read_exact_at(&mut bytes, 0).unwrap();
        slots.push(Header::decode(bytes).unwrap().slot);
    }
    assert!(slots.windows(2).all(|pair| pair[0] != pair[1]), "{slots:?}");
}

#[cfg(target_os = "linux")]
#[tokio::test(start_paused = true)]
async fn an_owner_without_a_console_publishes_nowhere() {
    let terminals = OfficeTerminals::with_host(Socket::default());
    terminals.statistics().start(interval(500));
    assert_eq!(
        terminals.read(Read::Status).reply.unwrap(),
        Reply::Status {
            sampling: Some(interval(500))
        }
    );
}
