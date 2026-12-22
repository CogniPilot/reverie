use super::*;
use crate::test_process::fixture_directory;
use reverie_contracts::terminal_lane_v1::PanePid;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const CREATED: &str = include_str!("../../../tests/fixtures/mux-sessions/created.json");
const LOCAL: &str = "0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e";
const BOXED: &str = "7f3e2d1c-0b9a-4c8d-8e7f-6a5b4c3d2e1f";
const RESTORED: &str = "restored-reverie-ab12cd34";

/// A tmux that says what the test tells it to and counts how often it is asked.
#[derive(Default)]
pub(in crate::office_terminals) struct FakeHost {
    reconciliation: Mutex<Option<String>>,
    panes: Mutex<Option<String>>,
    asked: AtomicUsize,
    /// Run while the reconciliation read is in flight, as a concurrent request would.
    during: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Each effect carried out, and what the next one comes to.
    effects: Mutex<Vec<Effect>>,
    outcome: Mutex<Option<Outcome>>,
    during_effect: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Reads never answer, as tmux under load may not before a caller gives up.
    stalled: std::sync::atomic::AtomicBool,
    /// What the Docker viewer proof reads.
    pub(in crate::office_terminals) viewer: Mutex<FakeViewer>,
}

impl Host for Arc<FakeHost> {
    fn reconciliation(&self) -> Reading<'_> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.stalled.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            if let Some(during) = self.during.lock().unwrap().take() {
                during();
            }
            self.reconciliation.lock().unwrap().clone()
        })
    }

    fn panes(&self) -> Reading<'_> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.stalled.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            self.panes.lock().unwrap().clone()
        })
    }

    fn now(&self) -> f64 {
        1_797_552_009_000.0
    }

    fn working_directory(&self) -> String {
        "/srv/console".into()
    }

    fn tmux(&self, effect: Effect) -> Effecting<'_> {
        Box::pin(async move {
            self.effects.lock().unwrap().push(effect);
            if let Some(during) = self.during_effect.lock().unwrap().take() {
                during();
            }
            self.outcome
                .lock()
                .unwrap()
                .take()
                .unwrap_or(Outcome::Done(true))
        })
    }

    fn socket_name(&self) -> &str {
        "office"
    }

    fn server(&self) -> Reading<'_> {
        Box::pin(async move { self.viewer.lock().unwrap().server.clone() })
    }

    fn clients(&self) -> Reading<'_> {
        Box::pin(async move { self.viewer.lock().unwrap().clients.clone() })
    }

    fn detach<'a>(&'a self, tty: &'a str) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            self.viewer.lock().unwrap().detached.push(tty.to_owned());
            true
        })
    }

    fn evidence(&self) -> Option<&dyn ViewerEvidence> {
        Some(self)
    }
}

/// The machine as the Docker viewer proof reads it in these tests.
#[derive(Default)]
pub(in crate::office_terminals) struct FakeViewer {
    pub server: Option<String>,
    pub clients: Option<String>,
    pub detached: Vec<String>,
    /// Each process's facts and its NUL-separated arguments.
    pub processes: std::collections::HashMap<u32, (serde_json::Value, Vec<u8>)>,
    /// The socket's stamp and the process that accepts on it.
    pub socket: Option<(String, u32)>,
}

impl ViewerEvidence for Arc<FakeHost> {
    fn process(&self, pid: u32) -> Option<Observation> {
        let viewer = self.viewer.lock().unwrap();
        let (facts, arguments) = viewer.processes.get(&pid)?;
        Observation::read(&facts.to_string(), arguments, pid, 200, 1000)
    }

    fn socket(&self, _path: &str, _name: &str) -> Option<(String, u32)> {
        self.viewer.lock().unwrap().socket.clone()
    }
}

struct Fixture {
    file: PathBuf,
    host: Arc<FakeHost>,
    mux: Mux,
    published: Arc<AtomicUsize>,
}

fn fixture(saved: Option<&str>) -> Fixture {
    let file = fixture_directory("reverie-application-mux").join(SAVED_FILE);
    if let Some(saved) = saved {
        std::fs::write(&file, saved).unwrap();
    }
    let host = Arc::new(FakeHost::default());
    let published = Arc::new(AtomicUsize::new(0));
    let counted = published.clone();
    let mux = Mux::restore(&file, host.clone(), move || {
        counted.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    Fixture {
        file,
        host,
        mux,
        published,
    }
}

impl Fixture {
    fn read(&self, read: Read) -> Result<Reply, Refusal> {
        self.mux.read(read).expect("a registry request")
    }

    fn registration(&self, id: &str) -> Registration {
        let published = self.mux.published().unwrap();
        let session = published
            .sessions
            .iter()
            .find(|session| session.registration.session_id.as_str() == id);
        session.expect("a registered session").registration.clone()
    }

    fn row(&self, id: &str) -> String {
        let published = self.mux.published().unwrap();
        let session = published
            .sessions
            .iter()
            .find(|session| session.registration.session_id.as_str() == id);
        session.expect("a registered session").row.get().to_owned()
    }

    async fn saved(&self) -> String {
        assert_eq!(self.mux.flush().await, Flushed::Saved);
        std::fs::read_to_string(&self.file).unwrap()
    }

    fn begin(&self, id: &str) -> Result<Mutation, Refusal> {
        let session_id = SessionId::parse(id).unwrap();
        match self.read(Read::MuxBegin { session_id })? {
            Reply::MuxBegun { mutation } => Ok(mutation),
            other => panic!("not a claim: {other:?}"),
        }
    }
}

fn row(json: &str) -> Document {
    Document::parse(json.to_owned()).unwrap()
}

fn generation(registration: &Registration) -> u64 {
    registration.generation.get()
}

fn registered(reply: Result<Reply, Refusal>) -> Registration {
    match reply {
        Ok(Reply::MuxRegistered { registration }) => registration,
        other => panic!("not a registration: {other:?}"),
    }
}

#[tokio::test]
async fn restores_the_saved_registry_without_touching_tmux_or_the_file() {
    let fixture = fixture(Some(CREATED));
    let published = fixture.mux.published().unwrap();
    let ids: Vec<_> = published
        .sessions
        .iter()
        .map(|session| session.registration.session_id.as_str().to_owned())
        .collect();
    assert_eq!(ids[..3], [LOCAL, BOXED, RESTORED]);
    assert!(
        published
            .sessions
            .iter()
            .all(|session| { generation(&session.registration) == 1 && session.born.get() == 1 })
    );
    assert!(published.mutations.is_empty() && published.exits.is_empty());
    assert_eq!(
        fixture.row(LOCAL),
        r#"{"sessionId":"0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e","muxName":"reverie-0b9d6c1e","pid":4242,"createdAt":1797552000123,"workingDir":"/home/user/project","mode":"claude","attached":false}"#
    );
    // Boot reads the file and nothing else: tmux is not asked and the file is not rewritten.
    assert_eq!(fixture.saved().await, CREATED);
    assert_eq!(fixture.host.asked.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.published.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn starts_empty_without_a_saved_file_and_writes_none() {
    let fixture = fixture(None);
    assert!(fixture.mux.published().unwrap().sessions.is_empty());
    assert_eq!(fixture.mux.flush().await, Flushed::Saved);
    assert!(!fixture.file.exists());
}

#[tokio::test]
async fn a_claimed_create_registers_once_and_a_respawn_keeps_the_row() {
    let fixture = fixture(None);
    let claim = fixture.begin("11111111-aaaa").unwrap();
    assert_eq!(fixture.begin("11111111-aaaa"), Err(Refusal::OWNED));
    assert_eq!(
        fixture.mux.published().unwrap().mutations,
        std::slice::from_ref(&claim)
    );
    let json = r#"{"sessionId":"11111111-aaaa","muxName":"reverie-11111111","pid":10,"mode":"claude","attached":false}"#;
    let created = registered(fixture.read(Read::MuxCreated {
        mutation: claim.clone(),
        row: row(json),
    }));
    assert_eq!(generation(&created), 1);
    // A claim publishes once.
    let again = fixture.read(Read::MuxCreated {
        mutation: claim.clone(),
        row: row(json),
    });
    assert_eq!(again, Err(Refusal::REPLACED));
    assert_eq!(
        fixture.read(Read::MuxRelease { mutation: claim }),
        Ok(Reply::MuxDone)
    );

    let respawn = fixture.begin("11111111-aaaa").unwrap();
    let respawned = registered(fixture.read(Read::MuxRespawned {
        mutation: respawn.clone(),
        pid: PanePid::try_new(11).unwrap(),
    }));
    assert_eq!(generation(&respawned), 2);
    let published = fixture.mux.published().unwrap();
    assert_eq!(published.sessions[0].born.get(), 1);
    assert_eq!(
        published.sessions[0].row.get(),
        r#"{"sessionId":"11111111-aaaa","muxName":"reverie-11111111","pid":11,"mode":"claude","attached":false}"#
    );
    // The registration the console read before the respawn is no longer admitted.
    let stale = fixture.read(Read::MuxRemove {
        registration: created,
    });
    assert_eq!(stale, Err(Refusal::REPLACED));
    fixture
        .read(Read::MuxRelease { mutation: respawn })
        .unwrap();
    assert!(fixture.mux.published().unwrap().mutations.is_empty());
    assert_eq!(
        fixture.saved().await,
        "[\n  {\n    \"sessionId\": \"11111111-aaaa\",\n    \"muxName\": \"reverie-11111111\",\n    \"pid\": 11,\n    \"mode\": \"claude\",\n    \"attached\": false\n  }\n]"
    );
}

#[tokio::test]
async fn a_row_registered_under_a_claim_revokes_it() {
    let fixture = fixture(None);
    let claim = fixture.begin("22222222-bbbb").unwrap();
    let json = r#"{"sessionId":"22222222-bbbb","muxName":"reverie-22222222","pid":5}"#;
    registered(fixture.read(Read::MuxRegister { row: row(json) }));
    assert!(fixture.mux.published().unwrap().mutations.is_empty());
    let late = fixture.read(Read::MuxCreated {
        mutation: claim.clone(),
        row: row(json),
    });
    assert_eq!(late, Err(Refusal::REPLACED));
    // Only its holder gives a claim back, good or revoked.
    assert_eq!(fixture.begin("22222222-bbbb"), Err(Refusal::OWNED));
    fixture.read(Read::MuxRelease { mutation: claim }).unwrap();
    assert!(fixture.begin("22222222-bbbb").is_ok());
}

#[tokio::test]
async fn a_put_keeps_the_console_s_property_order_and_refuses_another_id() {
    let fixture = fixture(Some(CREATED));
    let registration = fixture.registration(LOCAL);
    let renamed = r#"{"sessionId":"0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e","muxName":"reverie-0b9d6c1e","pid":4242,"createdAt":1797552000123,"workingDir":"/home/user/project","mode":"claude","attached":true,"name":"renamed"}"#;
    let put = fixture.read(Read::MuxPut {
        registration: registration.clone(),
        row: row(renamed),
    });
    assert_eq!(put, Ok(Reply::MuxDone));
    assert_eq!(fixture.row(LOCAL), renamed);
    assert_eq!(fixture.registration(LOCAL), registration);
    let moved = fixture.read(Read::MuxPut {
        registration,
        row: row(r#"{"sessionId":"another","muxName":"reverie-0b9d6c1e"}"#),
    });
    assert_eq!(moved, Err(Refusal::INVALID));
    assert_eq!(fixture.row(LOCAL), renamed);
    let saved = fixture.saved().await;
    assert!(saved.contains("    \"attached\": true,\n    \"name\": \"renamed\"\n  },"));
}

#[tokio::test]
async fn reconciliation_tracks_removes_and_discovers_without_starting_anything() {
    let fixture = fixture(Some(CREATED));
    let before = fixture.registration(LOCAL);
    // The local pane has a new process, the boxed session is gone, one Office session is
    // unknown, one name is unsafe and one belongs to somebody else.
    *fixture.host.reconciliation.lock().unwrap() = Some(
        "reverie-0b9d6c1e|4300\nreverie-ab12cd34|77\nreverie-feed0001|900\nreverie-Bad|12\nother|13\n"
            .into(),
    );
    let result = fixture.mux.reconcile().await.unwrap();
    let ids = |ids: &[SessionId]| -> Vec<String> {
        ids.iter().map(|id| id.as_str().to_owned()).collect()
    };
    assert!(ids(&result.alive).contains(&LOCAL.to_owned()));
    assert!(ids(&result.alive).contains(&RESTORED.to_owned()));
    assert!(ids(&result.dead).contains(&BOXED.to_owned()));
    assert_eq!(ids(&result.discovered), ["restored-feed0001"]);
    // The tracked row keeps its registration and takes the pane tmux has now.
    assert_eq!(fixture.registration(LOCAL), before);
    assert!(fixture.row(LOCAL).contains(r#""pid":4300,"#));
    assert_eq!(
        fixture.row("restored-feed0001"),
        r#"{"sessionId":"restored-feed0001","muxName":"reverie-feed0001","pid":900,"createdAt":1797552009000,"workingDir":"/srv/console","mode":"claude","attached":false,"name":"Restored: reverie-feed0001","discovered":true}"#
    );
    let saved = fixture.saved().await;
    assert!(!saved.contains(BOXED));
    assert!(saved.ends_with(
        "  {\n    \"sessionId\": \"restored-feed0001\",\n    \"muxName\": \"reverie-feed0001\",\n    \"pid\": 900,\n    \"createdAt\": 1797552009000,\n    \"workingDir\": \"/srv/console\",\n    \"mode\": \"claude\",\n    \"attached\": false,\n    \"name\": \"Restored: reverie-feed0001\",\n    \"discovered\": true\n  }\n]"
    ));
    // One read of tmux, and no other effect exists on this host.
    assert_eq!(fixture.host.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reconciliation_changes_nothing_it_could_not_verify() {
    let fixture = fixture(Some(CREATED));
    // tmux does not answer.
    assert_eq!(fixture.mux.reconcile().await, Err(Refusal::UNVERIFIED));
    // One row is unreadable.
    *fixture.host.reconciliation.lock().unwrap() = Some("reverie-0b9d6c1e|4242\n|\n".into());
    assert_eq!(fixture.mux.reconcile().await, Err(Refusal::UNVERIFIED));
    // The registry changed while tmux was read.
    *fixture.host.reconciliation.lock().unwrap() = Some("reverie-0b9d6c1e|4242\n".into());
    let (mux, registration) = (fixture.mux.clone(), fixture.registration(BOXED));
    *fixture.host.during.lock().unwrap() = Some(Box::new(move || {
        mux.read(Read::MuxRemove { registration }).unwrap().unwrap();
    }));
    assert_eq!(fixture.mux.reconcile().await, Err(Refusal::UNVERIFIED));
    // A create or respawn is running.
    let claim = fixture.begin(LOCAL).unwrap();
    assert_eq!(fixture.mux.reconcile().await, Err(Refusal::RECONCILING));
    fixture.read(Read::MuxRelease { mutation: claim }).unwrap();
    let published = fixture.mux.published().unwrap();
    assert_eq!(published.sessions.len(), 3);
    assert!(fixture.row(LOCAL).contains(r#""pid":4242,"#));
}

#[tokio::test]
async fn pane_exits_are_read_for_local_panes_counted_and_cleared() {
    let fixture = fixture(Some(CREATED));
    *fixture.host.panes.lock().unwrap() =
        Some("reverie-0b9d6c1e|4242|1|0|\nreverie-7f3e2d1c|99999|0||\n".into());
    fixture.mux.refresh_exits().await;
    fixture.mux.refresh_exits().await;
    let exits = fixture.mux.published().unwrap().exits;
    assert_eq!(
        exits,
        [Exit {
            mux_name: "reverie-0b9d6c1e".into(),
            status: Some(0.0),
            signal: None,
            at: 1_797_552_009_000.0,
            reads: 2,
        }]
    );
    let cleared = fixture.read(Read::PaneExitClear {
        mux_name: "reverie-0b9d6c1e".into(),
    });
    assert_eq!(cleared, Ok(Reply::MuxDone));
    assert!(fixture.mux.published().unwrap().exits.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_exit_watcher_reads_at_its_interval_and_stops() {
    let fixture = fixture(Some(CREATED));
    *fixture.host.panes.lock().unwrap() = Some("reverie-0b9d6c1e|4242|1|0|\n".into());
    let mut reads = fixture.mux.exit_reads();
    fixture.mux.watch_exits(Interval::from_millis(2_000));
    reads.changed().await.unwrap();
    reads.changed().await.unwrap();
    assert_eq!(fixture.mux.published().unwrap().exits[0].reads, 2);
    fixture.mux.watch_exits(None);
    let asked = fixture.host.asked.load(Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
    assert_eq!(fixture.host.asked.load(Ordering::SeqCst), asked);
}

#[tokio::test]
async fn a_long_text_crosses_in_parts_both_ways_and_is_used_once() {
    use reverie_contracts::terminal_lane_v1::{Held, Keys, MAX_PART, Part, Text};
    let fixture = fixture(None);
    let long = "é".repeat(MAX_PART);
    let (first, rest) = long.split_at(MAX_PART);
    let Ok(Outcome::Held(held)) = fixture
        .mux
        .tmux(Effect::Hold {
            part: first.into(),
            to: None,
        })
        .await
    else {
        panic!("a first part is held");
    };
    let more = Effect::Hold {
        part: rest.into(),
        to: Some(held),
    };
    assert_eq!(fixture.mux.tmux(more).await, Ok(Outcome::Held(held)));
    let input = |text| Effect::Input {
        name: "reverie-0b9d6c1e".into(),
        pid: 4242,
        keys: Keys::Literal { text },
    };
    let sent = fixture.mux.tmux(input(Text::Held { held })).await;
    assert_eq!(sent, Ok(Outcome::Done(true)));
    assert_eq!(
        fixture.host.effects.lock().unwrap().as_slice(),
        [input(Text::Inline(long.clone()))]
    );
    // Used once: the same id names nothing now, and nothing reaches tmux.
    let again = fixture.mux.tmux(input(Text::Held { held })).await;
    assert_eq!(again, Err(Refusal::INVALID));
    assert_eq!(fixture.host.effects.lock().unwrap().len(), 1);

    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(Some(Part {
        part: long.clone(),
        rest: None,
    })));
    let capture = Effect::Capture {
        name: "reverie-0b9d6c1e".into(),
        pane: None,
        escapes: false,
    };
    let Ok(Outcome::Text(Some(Part {
        part,
        rest: Some(rest),
    }))) = fixture.mux.tmux(capture).await
    else {
        panic!("a long answer comes in parts");
    };
    let mut whole = part;
    let mut next = Some(rest);
    while let Some(held) = next {
        let Ok(Outcome::Text(Some(Part { part, rest }))) =
            fixture.mux.tmux(Effect::Take { held }).await
        else {
            panic!("each rest is held until taken");
        };
        assert!(part.len() <= MAX_PART);
        whole.push_str(&part);
        next = rest;
    }
    assert_eq!(whole, long);
    let gone = fixture.mux.tmux(Effect::Take { held: Held(rest.0) }).await;
    assert_eq!(gone, Err(Refusal::INVALID));
}

#[test]
fn a_blocking_effect_runs_without_the_callers_runtime_and_inside_one() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let fixture = runtime.block_on(async { fixture(None) });
    let exists = || Effect::Exists {
        name: "reverie-0b9d6c1e".into(),
    };
    assert_eq!(fixture.mux.tmux_blocking(exists()), Ok(Outcome::Done(true)));
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Done(false));
    let inside = runtime.block_on(async { fixture.mux.tmux_blocking(exists()) });
    assert_eq!(inside, Ok(Outcome::Done(false)));
    assert_eq!(fixture.host.effects.lock().unwrap().len(), 2);
    // The owner's runtime goes with it, wherever the owner is dropped.
    runtime.block_on(async move { drop(fixture) });
}

/// A read the caller gave up on, as the lane's deadline or a replaced watcher gives up, does
/// not keep its slot: the next reconciliation and exit read still run.
#[tokio::test]
async fn a_cancelled_tmux_read_gives_its_slot_back() {
    let fixture = fixture(Some(CREATED));
    fixture.host.stalled.store(true, Ordering::SeqCst);
    let gave_up = tokio::time::timeout(
        std::time::Duration::from_millis(20),
        fixture.mux.reconcile(),
    )
    .await;
    assert!(gave_up.is_err());
    let gave_up = tokio::time::timeout(
        std::time::Duration::from_millis(20),
        fixture.mux.refresh_exits(),
    )
    .await;
    assert!(gave_up.is_err());
    fixture.host.stalled.store(false, Ordering::SeqCst);
    *fixture.host.reconciliation.lock().unwrap() =
        Some("reverie-0b9d6c1e|4242\nreverie-7f3e2d1c|4343\n".into());
    assert!(fixture.mux.reconcile().await.is_ok());
    *fixture.host.panes.lock().unwrap() = Some("reverie-0b9d6c1e|4242|1|0|\n".into());
    fixture.mux.refresh_exits().await;
    assert_eq!(fixture.mux.published().unwrap().exits.len(), 1);
}

mod viewer;

#[tokio::test]
async fn an_end_signals_through_the_host_removes_the_row_and_publishes_it_as_ended() {
    let fixture = fixture(Some(CREATED));
    let local = fixture.registration(LOCAL);
    let id = SessionId::parse(LOCAL).unwrap();
    let ends = fixture.mux.ends();

    assert!(fixture.mux.end(&id).await);
    assert_eq!(
        fixture.host.effects.lock().unwrap().as_slice(),
        [Effect::End {
            name: "reverie-0b9d6c1e".into(),
            only: None,
        }]
    );
    let published = fixture.mux.published().unwrap();
    assert!(published.sessions.iter().all(|s| s.registration != local));
    assert_eq!(published.ended, [local]);
    assert!(ends.has_changed().unwrap());
    assert!(!fixture.saved().await.contains(LOCAL));
    // Nothing is registered under the id any more.
    assert!(!fixture.mux.end(&id).await);
    assert_eq!(fixture.host.effects.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_end_the_owner_refuses_keeps_the_row_and_a_detach_kills_only_the_local_session() {
    let fixture = fixture(Some(CREATED));
    let id = SessionId::parse(LOCAL).unwrap();
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Ended(Ended::Refused));
    assert!(!fixture.mux.end(&id).await);
    assert!(fixture.mux.published().unwrap().ended.is_empty());
    fixture.registration(LOCAL);

    // A remote session another Office owns is detached by ending its local pane by name.
    let attached = r#"{"sessionId":"remote-1","muxName":"reverie-ae1","pid":77,"remote":{"host":"office.example.org","owned":false}}"#;
    registered(fixture.read(Read::MuxRegister { row: row(attached) }));
    let remote = SessionId::parse("remote-1").unwrap();
    assert!(fixture.mux.end(&remote).await);
    assert_eq!(
        fixture.host.effects.lock().unwrap().last(),
        Some(&Effect::Kill {
            name: "reverie-ae1".into()
        })
    );
    assert_eq!(fixture.mux.published().unwrap().ended.len(), 1);
}

#[tokio::test]
async fn stream_registration_requires_the_matching_stable_row() {
    let stored =
        r#"[{"sessionId":"synthetic-stream","muxName":"reverie-5a7e0001","pid":999999991}]"#;
    let fixture = fixture(Some(stored));
    let id = "synthetic-stream";
    let binding = SavedMuxSessions::read(fixture.file.parent().unwrap())
        .unwrap()
        .pane_binding(id)
        .unwrap();
    let registration = fixture.registration(id);
    assert_eq!(
        fixture.mux.registration_for_binding(id, &binding),
        Some(registration.clone())
    );
    let mutation = fixture.begin(id).unwrap();
    assert_eq!(fixture.mux.registration_for_binding(id, &binding), None);
    fixture.read(Read::MuxRelease { mutation }).unwrap();
    fixture
        .read(Read::MuxPut {
            registration,
            row: row(&fixture.row(id).replace("999999991", "999999992")),
        })
        .unwrap();
    assert_eq!(fixture.mux.registration_for_binding(id, &binding), None);
}

#[tokio::test]
async fn browser_replay_needs_the_same_registration_before_and_after_capture() {
    let id = "synthetic-replay";
    let name = "reverie-5a7e0001";
    let stored = format!(r#"[{{"sessionId":"{id}","muxName":"{name}","pid":999999991}}]"#);
    let fixture = fixture(Some(&stored));
    let original = fixture.registration(id);
    let replay = || Effect::Replay {
        name: name.into(),
        pane: None,
        history: None,
        registration: Some(original.clone()),
    };
    assert_eq!(fixture.mux.tmux(replay()).await, Ok(Outcome::Done(true)));

    let race = fixture.mux.clone();
    let changed = original.clone();
    let next = row(&fixture.row(id).replace("999999991", "999999992"));
    *fixture.host.during_effect.lock().unwrap() = Some(Box::new(move || {
        race.read(Read::MuxPut {
            registration: changed,
            row: next,
        })
        .unwrap()
        .unwrap();
    }));
    assert_eq!(fixture.mux.tmux(replay()).await, Err(Refusal::REPLACED));
    let _mutation = fixture.begin(id).unwrap();
    assert_eq!(fixture.mux.tmux(replay()).await, Err(Refusal::REPLACED));
    assert_eq!(fixture.host.effects.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn retired_fields_of_an_old_file_are_written_back_byte_for_byte() {
    let saved = "[\n  {\n    \"sessionId\": \"synthetic-saved\",\n    \"muxName\": \"reverie-5a7e0001\",\n    \"pid\": 999999991,\n    \"attached\": true,\n    \"respawnConfig\": {\n      \"enabled\": true,\n      \"idleTimeoutMs\": 1000\n    },\n    \"ralphEnabled\": true\n  }\n]";
    let fixture = fixture(Some(saved));
    let registration = fixture.registration("synthetic-saved");
    let detached = r#"{"sessionId":"synthetic-saved","muxName":"reverie-5a7e0001","pid":999999991,"attached":false,"respawnConfig":{"enabled":true,"idleTimeoutMs":1000},"ralphEnabled":true}"#;
    let put = |json: &str| {
        fixture.read(Read::MuxPut {
            registration: registration.clone(),
            row: row(json),
        })
    };
    assert_eq!(put(detached), Ok(Reply::MuxDone));
    assert_ne!(fixture.saved().await, saved);
    assert_eq!(put(&detached.replace("false", "true")), Ok(Reply::MuxDone));
    assert_eq!(fixture.saved().await, saved);
}
