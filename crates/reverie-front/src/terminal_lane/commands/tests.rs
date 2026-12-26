use super::*;
use reverie_application::office_terminals::PaneHost;
use reverie_contracts::terminal_lane_v1::{
    Event, MuxName, Pane, PanePid, Read, RecordingPart, Reply, Row, WaitLimits, WaitRead,
    WaitReply, WaitRequest, announced, prefix,
};
use reverie_core::session_waits::Signal;
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicU32, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Live panes `reverie-0000` (process 41) onward, whose memory is the number of the reading.
#[derive(Clone)]
struct Socket {
    panes: u16,
    readings: Arc<AtomicU32>,
    slow: Duration,
}

impl Default for Socket {
    fn default() -> Self {
        Self {
            panes: 1,
            readings: Arc::default(),
            slow: Duration::ZERO,
        }
    }
}

impl PaneHost for Socket {
    fn observe(&self) -> Pin<Box<dyn Future<Output = Vec<Row>> + Send + '_>> {
        Box::pin(async move {
            let reading = self.readings.fetch_add(1, Ordering::SeqCst) + 1;
            tokio::time::sleep(self.slow).await;
            (0..self.panes)
                .filter_map(|index| {
                    let pane = Pane {
                        mux_name: MuxName::parse(&format!("reverie-{index:04x}"))?,
                        pid: PanePid::try_new(41 + i32::from(index))?,
                    };
                    Row::try_new(pane, f64::from(reading), 0.0, 0, 5)
                })
                .collect()
        })
    }
}

struct Console {
    socket: UnixStream,
    terminals: OfficeTerminals,
    host: Socket,
    _lane: CommandLane,
}

fn console(host: Socket) -> Console {
    let (socket, served) = UnixStream::pair().unwrap();
    let terminals = OfficeTerminals::with_host(host.clone());
    Console {
        socket,
        _lane: CommandLane::start(served, terminals.clone()),
        terminals,
        host,
    }
}

impl Console {
    async fn send(&mut self, document: Value) {
        let document = document.to_string().into_bytes();
        self.socket
            .write_all(&prefix(&document).unwrap())
            .await
            .unwrap();
        self.socket.write_all(&document).await.unwrap();
    }

    /// The next frame, or `None` once the front has closed its end.
    async fn next(&mut self) -> Option<Value> {
        let mut head = [0; 4];
        self.socket.read_exact(&mut head).await.ok()?;
        let mut document = vec![0; announced(head).unwrap()];
        self.socket.read_exact(&mut document).await.unwrap();
        assert!(Frame::decode(&document).is_some(), "an owner frame");
        serde_json::from_slice(&document).ok()
    }

    /// The ask or mark the front writes between two frames.
    async fn signal(&mut self) -> [u8; 5] {
        let mut signal = [0; 5];
        self.socket.read_exact(&mut signal).await.unwrap();
        signal
    }

    async fn frame(&mut self) -> Value {
        self.next().await.expect("the lane is open")
    }

    fn readings(&self) -> u32 {
        self.host.readings.load(Ordering::SeqCst)
    }
}

fn read(id: u64) -> Value {
    json!({"version":1,"id":id,"op":{"statsRead":{"panes":[{"muxName":"reverie-0000","pid":41}]}}})
}

fn start(id: u64, interval: u32) -> Value {
    json!({"version":1,"id":id,"op":{"statsStart":{"intervalMs":interval}}})
}

fn wait_read(console: &Console, request: WaitRead) -> WaitReply {
    let Reply::Wait { outcome } = console
        .terminals
        .read(Read::Wait { request })
        .reply
        .unwrap()
    else {
        panic!("expected the wait owner");
    };
    outcome
}

#[tokio::test(start_paused = true)]
async fn held_waits_leave_regular_lane_slots_and_settle_on_the_original_exit() {
    let mut console = console(Socket::default());
    let count = MAX_IN_FLIGHT + 1;
    let limits = WaitLimits {
        total: count as u16,
        owner: count as u16,
        session: count as u16,
    };
    assert_eq!(
        wait_read(&console, WaitRead::Configure { limits }),
        WaitReply::Done
    );
    let session = RecordingPart::try_new(vec![0xd800]).unwrap();
    let mut first_token = None;
    for id in 1..=count as u64 {
        let WaitReply::Pending { token } = wait_read(
            &console,
            WaitRead::Signal {
                wait: WaitRequest {
                    session: session.clone(),
                    owner: None,
                    timeout_ms: 1000,
                    aborted: false,
                },
                until: vec![Signal::Exit],
                current: None,
                fresh: true,
            },
        ) else {
            panic!("wait was not admitted");
        };
        if id == 1 {
            first_token = Some(token);
        }
        console
            .send(json!({"version":1,"id":id,"op":{"waitCompletion":{"token":token}}}))
            .await;
    }
    console.send(read(50)).await;
    let sample = console.frame().await;
    assert_eq!(sample["id"], 50);
    assert!(sample["reply"]["stats"].is_object());
    assert_eq!(
        wait_read(
            &console,
            WaitRead::EndPane {
                tokens: vec![first_token.unwrap()],
                exited: true,
            }
        ),
        WaitReply::Count { settled: 1 },
    );
    let first = console.frame().await;
    assert_eq!(first["id"], 1);
    assert_eq!(
        first["reply"]["wait"]["outcome"]["ready"]["result"]["evidence"]["signal"]["signal"],
        "exit",
    );
    assert_eq!(
        wait_read(
            &console,
            WaitRead::CancelSession {
                session,
                exit: true
            }
        ),
        WaitReply::Count { settled: count - 1 },
    );
    for _ in 1..count {
        let frame = console.frame().await;
        let wait = &frame["reply"]["wait"]["outcome"]["ready"]["result"];
        assert_eq!(wait["evidence"]["signal"]["signal"], "exit");
        assert_eq!(wait["timedOut"], false);
    }
}

#[tokio::test(start_paused = true)]
async fn answers_by_id_and_pushes_the_running_sample_until_stopped() {
    let mut console = console(Socket::default());
    console.send(read(7)).await;
    let reply = console.frame().await;
    assert_eq!((&reply["id"], &reply["generation"]), (&json!(7), &json!(1)));
    assert_eq!(
        reply["reply"]["stats"]["rows"],
        json!([{"muxName":"reverie-0000","pid":41,"memoryMB":1.0,"cpuPercent":0.0,
            "childCount":0,"updatedAt":5}])
    );

    console.send(start(8, 2000)).await;
    let started = console.frame().await;
    assert_eq!(
        started["reply"],
        json!({"statsStarted":{"intervalMs":2000}})
    );
    assert_eq!(
        (&started["id"], &started["generation"]),
        (&json!(8), &json!(2))
    );
    for sample in [2.0, 3.0] {
        let event = console.frame().await;
        assert_eq!(event.get("id"), None);
        assert_eq!(event["generation"], 2);
        assert_eq!(event["event"]["stats"]["rows"][0]["memoryMB"], sample);
    }

    console
        .send(json!({"version":1,"id":9,"op":"statsStop"}))
        .await;
    let stopped = console.frame().await;
    assert_eq!(stopped["reply"], "statsStopped");
    assert_eq!(stopped["generation"], 3);
    tokio::time::sleep(Duration::from_secs(60)).await;
    console.send(read(10)).await;
    let after = console.frame().await;
    assert_eq!(after["id"], 10, "no event follows the stop: {after}");
    assert_eq!(console.readings(), 4);
}

#[tokio::test(start_paused = true)]
async fn refuses_an_unserved_operation_by_id_and_keeps_the_lane() {
    let mut console = console(Socket::default());
    console
        .send(json!({"version":1,"id":3,"op":{"inputPrepare":{"text":"x"}}}))
        .await;
    console.send(start(4, 1)).await;
    for id in [3, 4] {
        let refused = console.frame().await;
        assert_eq!(refused["id"], id);
        assert_eq!(
            refused["refused"],
            json!({"status":400,"error":"Invalid terminal request"})
        );
    }
    console.send(read(5)).await;
    assert_eq!(console.frame().await["id"], 5);
    assert_eq!(console.terminals.generation().get(), 1);
}

#[tokio::test(start_paused = true)]
async fn answers_overlapping_requests_and_refuses_one_over_the_limit() {
    let mut console = console(Socket {
        slow: Duration::from_millis(500),
        ..Socket::default()
    });
    let limit = u64::try_from(MAX_IN_FLIGHT).unwrap();
    for id in 1..=limit + 1 {
        console.send(read(id)).await;
    }
    let busy = console.frame().await;
    assert_eq!(busy["id"], limit + 1);
    assert_eq!(busy["refused"]["status"], 429);
    let mut answered = Vec::new();
    for _ in 0..limit {
        let reply = console.frame().await;
        assert!(reply["reply"]["stats"]["rows"].is_array(), "{reply}");
        answered.push(reply["id"].as_u64().unwrap());
    }
    answered.sort_unstable();
    assert_eq!(answered, (1..=limit).collect::<Vec<_>>());
    assert_eq!(u64::from(console.readings()), limit);
}

#[tokio::test(start_paused = true)]
async fn a_document_that_is_no_request_costs_only_itself_and_the_sampler_goes_on() {
    let mut console = console(Socket::default());
    console.send(start(1, 500)).await;
    assert_eq!(console.frame().await["generation"], 2);
    for unsound in [
        json!({"version":1,"id":2,"op":"statsStop","extra":true}),
        json!({"version":2,"id":2,"op":"statsStop"}),
        json!({"version":1,"op":"statsStop"}),
        json!("statsStop"),
    ] {
        console.send(unsound).await;
    }
    // Nothing answers what is no request: only samples arrive.
    for _ in 0..4 {
        let frame = console.frame().await;
        assert!(frame.get("event").is_some(), "{frame}");
    }
    console.send(read(3)).await;
    loop {
        let frame = console.frame().await;
        if frame.get("event").is_none() {
            assert_eq!(frame["id"], 3);
            break;
        }
    }
    assert_eq!(console.terminals.generation().get(), 2, "still sampling");
}

#[tokio::test(start_paused = true)]
async fn a_lost_place_is_asked_for_until_the_mark_and_then_requests_are_answered() {
    let mut console = console(Socket::default());
    console.send(read(1)).await;
    assert_eq!(console.frame().await["id"], 1);
    // A length no frame may have.
    console.socket.write_all(&[0, 1, 0, 1]).await.unwrap();
    assert_eq!(console.signal().await, ASK);
    // What the console sends before its mark is discarded, and the front asks again.
    console.send(read(2)).await;
    let asked = Instant::now();
    assert_eq!(console.signal().await, ASK);
    assert_eq!(asked.elapsed(), FRAME_DEADLINE);
    console.socket.write_all(&MARK).await.unwrap();
    console.send(read(3)).await;
    assert_eq!(console.frame().await["id"], 3);

    // The console lost its place: the front marks where its frames continue.
    console.socket.write_all(&ASK).await.unwrap();
    assert_eq!(console.signal().await, MARK);
    console.send(read(4)).await;
    assert_eq!(console.frame().await["id"], 4);

    // A frame left unfinished past its deadline is a lost place too.
    console.socket.write_all(&[0, 0, 0, 9, b'{']).await.unwrap();
    let began = Instant::now();
    assert_eq!(console.signal().await, ASK);
    assert_eq!(began.elapsed(), FRAME_DEADLINE);
    console.socket.write_all(&MARK).await.unwrap();
    console.send(read(5)).await;
    assert_eq!(console.frame().await["id"], 5);
    assert_eq!(console.readings(), 4);
}

/// One run of a lane whose first task dies before it reads anything.
async fn dying_once(
    run: u32,
    served: Arc<UnixStream>,
    terminals: OfficeTerminals,
    adrift: bool,
) -> io::Result<()> {
    assert_eq!(adrift, run > 0);
    assert!(run > 0, "the lane's task dies");
    serve(served, terminals, adrift).await
}

#[tokio::test(start_paused = true)]
async fn a_lane_whose_task_died_is_served_again_on_the_same_socket_and_asks() {
    let (console, served) = UnixStream::pair().unwrap();
    let served = Arc::new(served);
    let host = Socket::default();
    let terminals = OfficeTerminals::with_host(host.clone());
    let runs = Arc::new(AtomicU32::new(0));
    let (owner, counted) = (terminals.clone(), runs.clone());
    let supervisor = tokio::spawn(supervise(move |adrift| {
        let run = counted.fetch_add(1, Ordering::SeqCst);
        dying_once(run, served.clone(), owner.clone(), adrift)
    }));
    let mut console = Console {
        socket: console,
        terminals,
        host,
        _lane: CommandLane(tokio::spawn(async {})),
    };
    // The task died with a request half read. The next run finds the rest of it.
    console
        .socket
        .write_all(&[0, 0, 0, 30, b'{'])
        .await
        .unwrap();
    assert_eq!(console.signal().await, ASK);
    console.socket.write_all(&MARK).await.unwrap();
    console.send(read(1)).await;
    assert_eq!(console.frame().await["id"], 1);
    // The console closes the lane: that ends it, and nothing is started again.
    drop(console);
    supervisor.await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn a_console_that_closes_ends_the_lane_and_one_that_stops_reading_keeps_it() {
    let mut closing = console(Socket::default());
    closing.send(start(1, 500)).await;
    assert_eq!(closing.frame().await["id"], 1);
    let Console {
        socket,
        terminals,
        host,
        _lane,
    } = closing;
    drop(socket);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(
        terminals.generation().get(),
        3,
        "closing the lane stops sampling"
    );
    let sampled = host.readings.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(host.readings.load(Ordering::SeqCst), sampled);

    // This console starts the sampler on a full socket and then reads nothing for ten
    // minutes. The owner keeps sampling and keeps answering its other callers; the samples
    // the console has no room for are dropped. When the console reads again it finds whole
    // frames in order, and the lane answers it as before.
    let mut silent = console(Socket {
        panes: 256,
        ..Socket::default()
    });
    silent.send(start(1, 500)).await;
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(silent.terminals.generation().get(), 2, "the lane is kept");
    assert!(silent.readings() > 1_000, "{}", silent.readings());
    let asked = serde_json::from_value(json!([{"muxName":"reverie-0000","pid":41}])).unwrap();
    let rows = silent.terminals.statistics().read(&asked).await;
    assert_eq!(rows.as_slice().len(), 1);
    assert_eq!(silent.frame().await["id"], 1, "what was sent is in order");
    silent.send(read(2)).await;
    let mut events = 0;
    loop {
        let frame = silent.frame().await;
        if frame["id"] == 2 {
            break;
        }
        let event = Frame::decode(frame.to_string().as_bytes());
        assert!(matches!(
            event,
            Some(Frame::Event {
                event: Event::Stats { .. },
                ..
            })
        ));
        events += 1;
    }
    assert!(events > 0);
    assert!(
        events < silent.readings(),
        "samples were dropped, not queued"
    );
}

/// A socket whose observation panics, as a handler bug would.
struct Panicking;

impl PaneHost for Panicking {
    fn observe(&self) -> Pin<Box<dyn Future<Output = Vec<Row>> + Send + '_>> {
        Box::pin(async { panic!("a handler bug") })
    }
}

/// In a build that unwinds, a handler that panics refuses its own request and the lane serves
/// the next one.
#[tokio::test]
async fn a_panicking_handler_refuses_its_request_and_the_lane_goes_on() {
    let (mut socket, served) = UnixStream::pair().unwrap();
    let terminals = OfficeTerminals::with_host(Panicking);
    let _lane = CommandLane::start(served, terminals);
    let framed = |document: Value| {
        let document = document.to_string().into_bytes();
        [prefix(&document).unwrap().to_vec(), document].concat()
    };
    socket.write_all(&framed(read(1))).await.unwrap();
    assert_eq!(
        next_frame(&mut socket).await,
        json!({"version":1,"id":1,"generation":1,
            "refused":{"status":503,"error":"Office terminals are unavailable"}})
    );
    let stop = framed(json!({"version":1,"id":2,"op":"statsStop"}));
    socket.write_all(&stop).await.unwrap();
    let answer = next_frame(&mut socket).await;
    assert_eq!(answer["id"], 2);
    assert_eq!(answer["reply"], json!("statsStopped"));
}

async fn next_frame(socket: &mut UnixStream) -> Value {
    let mut head = [0; 4];
    socket.read_exact(&mut head).await.unwrap();
    let mut document = vec![0; announced(head).unwrap()];
    socket.read_exact(&mut document).await.unwrap();
    serde_json::from_slice(&document).unwrap()
}
