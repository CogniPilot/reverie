use super::*;
use reverie_application::office_terminals::PaneHost;
use reverie_contracts::terminal_lane_v1::{Interval, Row, announced};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::mpsc,
    time::{Duration, Instant},
};

/// A socket with no panes: these reads never reach it.
struct Quiet;

impl PaneHost for Quiet {
    fn observe(&self) -> Pin<Box<dyn Future<Output = Vec<Row>> + Send + '_>> {
        Box::pin(async { Vec::new() })
    }
}

/// The console's end: it writes a request and blocks until the answer has arrived.
struct Console(UnixStream);

impl Console {
    fn open(terminals: &OfficeTerminals) -> (Self, ReadLane) {
        let (console, served) = UnixStream::pair().unwrap();
        console
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        (
            Self(console),
            ReadLane::start(served, terminals.clone()).unwrap(),
        )
    }

    fn send(&mut self, document: &Value) {
        let document = document.to_string().into_bytes();
        let head = prefix(&document).unwrap();
        self.0.write_all(&[&head[..], &document].concat()).unwrap();
    }

    /// The next answer. An ask on the way is given its mark, as the console's client does.
    fn answer(&mut self) -> Value {
        let mut head = [0xFF; 4];
        while head == [0xFF; 4] {
            self.0.read_exact(&mut head).unwrap();
            if head == [0xFF; 4] && self.signal_kind() == ASK[4] {
                self.0.write_all(&MARK).unwrap();
            }
        }
        let mut document = vec![0; announced(head).unwrap()];
        self.0.read_exact(&mut document).unwrap();
        assert!(Frame::decode(&document).is_some(), "an owner frame");
        serde_json::from_slice(&document).unwrap()
    }

    fn signal_kind(&mut self) -> u8 {
        let mut kind = [0];
        self.0.read_exact(&mut kind).unwrap();
        kind[0]
    }

    /// The ask or mark the front writes between two frames.
    fn signal(&mut self) -> [u8; 5] {
        let mut signal = [0; 5];
        self.0.read_exact(&mut signal).unwrap();
        signal
    }

    fn ask(&mut self, document: &Value) -> Value {
        self.send(document);
        self.answer()
    }

    fn closed(&mut self) -> bool {
        matches!(self.0.read(&mut [0]), Ok(0))
    }
}

fn status(id: u64) -> Value {
    json!({"version":1,"id":id,"op":"status"})
}

#[tokio::test]
async fn answers_one_read_at_a_time_from_owner_memory() {
    let terminals = OfficeTerminals::with_host(Quiet);
    let (mut console, _lane) = Console::open(&terminals);
    assert_eq!(
        console.ask(&status(1)),
        json!({"version":1,"id":1,"generation":1,"reply":{"status":{"sampling":null}}})
    );
    terminals
        .statistics()
        .start(Interval::from_millis(2000).unwrap());
    assert_eq!(
        console.ask(&status(2)),
        json!({"version":1,"id":2,"generation":2,"reply":{"status":{"sampling":2000}}})
    );
    // Two requests written together are still answered in order, one at a time.
    console.send(&status(3));
    console.send(&status(4));
    assert_eq!(console.answer()["id"], 3);
    assert_eq!(console.answer()["id"], 4);
}

#[tokio::test]
async fn a_command_is_refused_by_id_and_a_document_that_is_no_request_costs_only_itself() {
    let terminals = OfficeTerminals::with_host(Quiet);
    let (mut console, _lane) = Console::open(&terminals);
    // A command belongs to the asynchronous lane. Here it is refused and never run.
    let refused = console.ask(&json!({"version":1,"id":5,"op":{"statsStart":{"intervalMs":2000}}}));
    assert_eq!(
        refused,
        json!({"version":1,"id":5,"generation":1,
            "refused":{"status":400,"error":"Invalid terminal request"}})
    );
    assert_eq!(terminals.statistics().interval(), None);
    assert_eq!(console.ask(&status(6))["id"], 6);
    // Nothing answers these, and the lane goes on.
    console.send(&json!({"version":2,"id":7,"op":"status"}));
    console.send(&json!({"version":1,"id":8,"op":"status","extra":true}));
    console.send(&json!([]));
    assert_eq!(console.ask(&status(9))["id"], 9);
}

#[test]
fn a_reader_that_lost_its_place_asks_and_answers_again_after_the_mark() {
    let terminals = OfficeTerminals::with_host(Quiet);
    let (mut console, _lane) = Console::open(&terminals);
    assert_eq!(console.ask(&status(1))["id"], 1);
    // A length no frame may have, then bytes that cannot be framed.
    console.0.write_all(&[0, 1, 0, 1]).unwrap();
    assert_eq!(console.signal(), ASK);
    // The console's next request reaches a reader that is still lost: it asks again.
    console.send(&status(2));
    assert_eq!(console.signal(), ASK);
    console.0.write_all(&MARK).unwrap();
    assert_eq!(console.ask(&status(3))["id"], 3);

    // The console lost its place in the answers: the front marks where they continue.
    console.0.write_all(&ASK).unwrap();
    assert_eq!(console.signal(), MARK);
    assert_eq!(console.ask(&status(4))["id"], 4);

    // A frame left unfinished past its deadline is a lost place too.
    console.0.write_all(&[0, 0, 0, 9, b'{']).unwrap();
    let began = Instant::now();
    assert_eq!(console.signal(), ASK);
    assert!(began.elapsed() >= FRAME_DEADLINE - Duration::from_millis(100));
    console.0.write_all(&MARK).unwrap();
    assert_eq!(console.ask(&status(5))["id"], 5);
}

#[test]
fn a_lane_whose_thread_died_is_served_again_on_the_same_socket_and_asks() {
    let terminals = OfficeTerminals::with_host(Quiet);
    let (console, served) = UnixStream::pair().unwrap();
    let mut console = Console(console);
    console
        .0
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut runs = Vec::new();
    // The first thread dies with a request half read. The second finds the rest of it.
    console.0.write_all(&[0, 0, 0, 30, b'{']).unwrap();
    let supervisor = thread::spawn(move || {
        supervise(|adrift| {
            runs.push(adrift);
            let (mut served, terminals) = (served.try_clone()?, terminals.clone());
            let dies = runs.len() == 1;
            thread::Builder::new().spawn(move || {
                assert!(!dies, "the lane's thread dies");
                serve(&mut served, &terminals, &Answered::default(), adrift)
            })
        });
        runs
    });
    assert_eq!(console.signal(), ASK);
    console.0.write_all(&MARK).unwrap();
    assert_eq!(console.ask(&status(1))["id"], 1);
    // The console closes the lane: that ends it, and nothing is started again.
    drop(console);
    assert_eq!(supervisor.join().unwrap(), [false, true]);
}

#[test]
fn dropping_the_lane_ends_it_for_the_console() {
    let terminals = OfficeTerminals::with_host(Quiet);
    let (mut console, lane) = Console::open(&terminals);
    assert_eq!(console.ask(&status(1))["id"], 1);
    drop(lane);
    assert!(console.closed());
}

/// The deadlock this lane must not have. The console is blocked on a read, so it takes nothing
/// from the stream channel, and the front's writer on that channel is stuck behind a full
/// socket. If answering a read needed that writer, a relay, a reply from the console or even
/// one turn of the Office runtime, console and front would wait on each other for ever.
///
/// Here the stream channel is full and the runtime's only thread is parked inside a task until
/// the console has been answered a thousand times. Each answer can only have come from the
/// lane's own thread and owner memory.
#[test]
fn reads_are_answered_while_the_stream_channel_is_full_and_the_runtime_is_stalled() {
    let (front_stream, _console_stream) = UnixStream::pair().unwrap();
    front_stream.set_nonblocking(true).unwrap();
    let mut queued = 0;
    while let Ok(count) = (&front_stream).write(&[0; 64 * 1024]) {
        queued += count;
    }
    assert!(queued > 0, "the stream channel took nothing");
    assert_eq!(
        (&front_stream).write(&[0]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock,
        "the stream channel is full"
    );

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let terminals = runtime.block_on(async {
        let terminals = OfficeTerminals::with_host(Quiet);
        terminals
            .statistics()
            .start(Interval::from_millis(500).unwrap());
        terminals
    });
    let (mut console, _lane) = Console::open(&terminals);
    let (done, answered) = mpsc::channel();
    let reader = thread::spawn(move || {
        for id in 1..=1000 {
            let answer = console.ask(&status(id));
            assert_eq!(answer["id"], id);
            assert_eq!(answer["reply"]["status"]["sampling"], 500);
        }
        done.send(()).unwrap();
    });
    let began = Instant::now();
    runtime.block_on(async move {
        // No await: the runtime makes no progress until the console has its answers.
        answered
            .recv_timeout(Duration::from_secs(30))
            .expect("the console was answered while the runtime was stalled");
    });
    reader.join().unwrap();
    assert!(began.elapsed() < Duration::from_secs(30));
    assert_eq!(
        (&front_stream).write(&[0]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock,
        "the stream channel stayed full throughout"
    );
}

/// One measured phase of the console child's run, in microseconds.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Phase {
    requests: u32,
    per_second: f64,
    stream_bytes: u64,
    /// How many reads of the state file found a new publication and decoded it.
    decodes: u32,
    p50: f64,
    p95: f64,
    p99: f64,
    p999: f64,
    max: f64,
    over_one_second: u32,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Measured {
    state_flowing: Phase,
    lane_flowing: Phase,
    state_blocked: Phase,
    lane_blocked: Phase,
}

/// The stage entry gate, on the real descriptors of a real console child.
///
/// The child (`terminal-reads-child.mjs`) reads the owner's state 2,000 times a second, first
/// from the published state file on descriptor 8 and then by asking on the read lane on
/// descriptor 7, as the console does. Meanwhile the front writes to the stream channel on
/// descriptor 3 as fast as the socket takes it, and the owner publishes a change a hundred
/// times a second. In the `flowing` phases the child drains the stream channel at full speed.
/// In the `blocked` phases it stops reading it, so the front's writer is stuck behind a full
/// socket throughout.
///
/// The gate is on memory reads: 99 of 100 reads of the state file are answered within a
/// millisecond in both conditions. A read on the lane costs two context switches, so its tail
/// depends on the host scheduler. Both paths must also meet the one-second interaction budget.
#[test]
#[ignore = "requires explicit REVERIE_TEST_NODE; entry gate: read latency while fd 3 is saturated"]
fn memory_reads_stay_under_a_millisecond_at_two_thousand_a_second_while_the_stream_channel_is_saturated()
 {
    use crate::process::{FrontChild, InstalledChild};
    use std::{
        io::BufRead as _,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let data = std::env::temp_dir().join("reverie-front-read-lane-qualification");
    let spec = InstalledChild {
        node: std::env::var_os("REVERIE_TEST_NODE")
            .expect("explicit pinned Node")
            .into(),
        entrypoint: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/terminal-reads-child.mjs"),
        arguments: Vec::new(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (mut child, terminals) = runtime.block_on(async {
        let mut child = FrontChild::spawn(spec, Some(&data)).unwrap();
        let page = child.take_terminal_state().unwrap();
        let terminals = OfficeTerminals::publishing(Quiet, page);
        terminals
            .statistics()
            .start(Interval::from_millis(500).unwrap());
        (child, terminals)
    });
    let _lane = ReadLane::start(child.take_terminal_reads().unwrap(), terminals.clone()).unwrap();
    // The owner's state keeps changing while it is read.
    let publisher = {
        let (terminals, stop) = (terminals.clone(), stop.clone());
        runtime.spawn(async move {
            while !stop.load(Ordering::Acquire) {
                terminals
                    .statistics()
                    .start(Interval::from_millis(500).unwrap());
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
    };

    // The front's side of the stream channel: one writer that never stops offering bytes.
    let written = Arc::new(AtomicU64::new(0));
    let flood = {
        let (mut stream, written, stop) = (child.channel().unwrap(), written.clone(), stop.clone());
        thread::spawn(move || {
            let chunk = [b'.'; 64 * 1024];
            while !stop.load(Ordering::Acquire) {
                match stream.write(&chunk) {
                    Ok(count) => written.fetch_add(count as u64, Ordering::Relaxed),
                    Err(_) => break,
                };
            }
        })
    };

    let results = child.channel().unwrap();
    results
        .set_read_timeout(Some(Duration::from_secs(300)))
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(results)
        .read_line(&mut line)
        .unwrap();
    let measured: Measured = serde_json::from_str(&line).expect("the child's measurements");
    let offered = written.load(Ordering::Relaxed);
    stop.store(true, Ordering::Release);
    child.close_channel().unwrap();
    runtime.block_on(async {
        let _ = publisher.await;
        let _ = child
            .reap_by(tokio::time::Instant::now() + Duration::from_secs(5))
            .await;
    });
    flood.join().unwrap();

    println!("front offered {offered} stream bytes; {measured:#?}");
    measured.qualify(offered);
}

impl Measured {
    fn qualify(&self, offered: u64) {
        let measured = self;
        let phases = [
            ("state file, channel flowing", &measured.state_flowing, true),
            ("read lane, channel flowing", &measured.lane_flowing, false),
            ("state file, channel blocked", &measured.state_blocked, true),
            ("read lane, channel blocked", &measured.lane_blocked, false),
        ];
        // Print all four rows before asserting so CI retains the slow cases.
        println!(
            "\n| Read path | Count | Median (µs) | P95 (µs) | P99 (µs) | Max (µs) | Over 1 s |"
        );
        println!("| --- | ---: | ---: | ---: | ---: | ---: | ---: |");
        for (name, phase, _) in phases {
            println!(
                "| {name} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {} |",
                phase.requests, phase.p50, phase.p95, phase.p99, phase.max, phase.over_one_second
            );
        }
        for (name, phase, memory) in phases {
            assert!(phase.requests >= 10_000, "{name}: {phase:?}");
            assert!(phase.per_second >= 1_900.0, "{name} fell behind: {phase:?}");
            assert!(0.0 <= phase.p50 && phase.p50 <= phase.p95 && phase.p95 <= phase.p99);
            assert!(phase.p99 <= phase.p999 && phase.p999 <= phase.max);
            assert_eq!(phase.over_one_second, 0, "{name}: {phase:?}");
            assert!(phase.max <= 1_000_000.0, "{name}: {phase:?}");
            if memory {
                assert!(phase.p99 < 1_000.0, "{name} p99 is {} us", phase.p99);
                assert!(phase.decodes >= 100, "{name} saw no change: {phase:?}");
            }
        }
        for flowing in [&measured.state_flowing, &measured.lane_flowing] {
            assert!(
                flowing.stream_bytes > 64 * 1024 * 1024,
                "the stream channel was not busy: {flowing:?}"
            );
        }
        for blocked in [&measured.state_blocked, &measured.lane_blocked] {
            assert_eq!(
                blocked.stream_bytes, 0,
                "the console read the stream channel while it was meant to be full"
            );
        }
        let drained = measured.state_flowing.stream_bytes + measured.lane_flowing.stream_bytes;
        assert!(
            offered > drained,
            "the front's writer was not stuck behind the full channel"
        );
    }
}

#[tokio::test]
async fn a_registry_request_written_twice_is_carried_out_once() {
    use reverie_application::office_terminals::mux::{OfficeMux, SAVED_FILE};
    let root = std::env::temp_dir().join(format!(
        "reverie-front-read-registry-{}-{:?}",
        std::process::id(),
        Instant::now()
    ));
    std::fs::create_dir_all(&root).unwrap();
    // No request here reads tmux, so the socket this host names is never opened.
    let host = OfficeMux::named("reverie-front-read-registry".into());
    let terminals = OfficeTerminals::owning(Quiet, None, &root.join(SAVED_FILE), host).unwrap();
    let (mut console, _lane) = Console::open(&terminals);
    let begin = json!({"version":1,"id":1,"op":{"muxBegin":{"sessionId":"s-1"}}});
    let first = console.ask(&begin);
    assert_eq!(
        first["reply"],
        json!({"muxBegun":{"mutation":{"sessionId":"s-1","serial":1}}})
    );
    // The same request again, as the console writes it after either side lost its place.
    assert_eq!(console.ask(&begin), first);
    // Another request for the same session is another claim, and is refused.
    let second = console.ask(&json!({"version":1,"id":2,"op":{"muxBegin":{"sessionId":"s-1"}}}));
    assert_eq!(
        second["refused"],
        json!({"status":409,"error":"Another operation owns this terminal"})
    );
    // Without a registry the same request is refused as unavailable.
    let (mut bare, _bare_lane) = Console::open(&OfficeTerminals::with_host(Quiet));
    assert_eq!(bare.ask(&begin)["refused"]["status"], 503);
    let _ = std::fs::remove_dir_all(root);
}

/// A request begun on a thread that died before it answered may have changed the registry. Its
/// repeat is answered "outcome unknown" and never carried out a second time.
#[test]
fn a_request_begun_and_never_answered_is_not_carried_out_again() {
    let terminals = OfficeTerminals::with_host(Quiet);
    let (mut console, served) = UnixStream::pair().unwrap();
    console
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut served = served;
    let answered = Answered::default();
    let id = RequestId::try_new(4).unwrap();
    answered.begin(id);
    reply(
        &mut served,
        &terminals,
        &answered,
        status(4).to_string().as_bytes(),
    )
    .unwrap();
    let mut head = [0; 4];
    console.read_exact(&mut head).unwrap();
    let mut document = vec![0; announced(head).unwrap()];
    console.read_exact(&mut document).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&document).unwrap(),
        json!({"version":1,"id":4,"generation":1,
            "refused":{"status":503,"error":"Terminal request outcome is unknown"}})
    );
    // A request it finished is answered again with the same bytes.
    reply(
        &mut served,
        &terminals,
        &answered,
        status(5).to_string().as_bytes(),
    )
    .unwrap();
    let first = {
        let mut head = [0; 4];
        console.read_exact(&mut head).unwrap();
        let mut document = vec![0; announced(head).unwrap()];
        console.read_exact(&mut document).unwrap();
        document
    };
    reply(
        &mut served,
        &terminals,
        &answered,
        status(5).to_string().as_bytes(),
    )
    .unwrap();
    let mut again = vec![0; 4 + first.len()];
    console.read_exact(&mut again).unwrap();
    assert_eq!(&again[4..], first.as_slice());
}
