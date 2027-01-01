use super::*;
use crate::test_process::fixture_directory;
use reverie_contracts::terminal_lane_v1::{Ended, Mutation, PaneLiveness, RequestId};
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
    inner: Mutex<Vec<InnerEnd>>,
    outcome: Mutex<Option<Outcome>>,
    outcomes: Mutex<VecDeque<Outcome>>,
    during_effect: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    local_hook_evidence: Mutex<Option<ProviderHookBinding>>,
    /// Reads never answer, as tmux under load may not before a caller gives up.
    stalled: std::sync::atomic::AtomicBool,
    /// What the Docker viewer proof reads.
    pub(in crate::office_terminals) viewer: Mutex<FakeViewer>,
}

impl Host for Arc<FakeHost> {
    fn end_inner(&self, command: InnerEnd) {
        self.inner.lock().unwrap().push(command);
    }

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

    fn end_selected<'a>(
        &'a self,
        name: &'a str,
        selection: tmux_observation::RegisteredEnd,
        current: &'a (dyn Fn() -> bool + Sync),
    ) -> Effecting<'a> {
        use tmux_observation::RegisteredEnd;
        Box::pin(async move {
            if !current() {
                return Outcome::Ended(Ended::Unverified);
            }
            let name = name.to_owned();
            let effect = match selection {
                RegisteredEnd::Session(_) => Effect::End { name, only: None },
                RegisteredEnd::Pane(pid) => Effect::End {
                    name,
                    only: Some(pid),
                },
                RegisteredEnd::Viewer(_) => Effect::Kill { name },
            };
            self.tmux(effect).await
        })
    }

    fn tmux(&self, effect: Effect) -> Effecting<'_> {
        Box::pin(async move {
            let default = match effect {
                Effect::End { .. } => Outcome::Ended(Ended::Ended),
                _ => Outcome::Done(true),
            };
            self.effects.lock().unwrap().push(effect);
            if let Some(during) = self.during_effect.lock().unwrap().take() {
                during();
            }
            if let Some(outcome) = self.outcomes.lock().unwrap().pop_front() {
                return outcome;
            }
            self.outcome.lock().unwrap().take().unwrap_or(default)
        })
    }

    fn local_hooks<'a>(
        &'a self,
        _binding: &'a SavedPaneBinding,
        _generation: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<ProviderHookBinding>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(during) = self.during_effect.lock().unwrap().take() {
                during();
            }
            self.local_hook_evidence.lock().unwrap().take()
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
        let mut status = self.mux.notices();
        let settled = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.wait_for_publication(&mut status),
        )
        .await;
        assert_eq!(
            settled.ok(),
            Some(Flushed::Saved),
            "last mux publication status: {:?}",
            *status.borrow()
        );
        std::fs::read_to_string(&self.file).unwrap()
    }

    async fn wait_for_publication(
        &self,
        status: &mut watch::Receiver<(Option<Status>, bool)>,
    ) -> Flushed {
        loop {
            let result = self.mux.flush().await;
            if result != Flushed::Deferred {
                return result;
            }
            // The publisher retries definite failures. Wait for new evidence
            // while leaving uncertain outcomes visible to the assertion.
            status.changed().await.expect("metadata publisher is alive");
        }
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
async fn a_deferred_save_and_its_recovery_refresh_the_page_without_a_registry_change() {
    let fixture = fixture(None);
    let publisher = &fixture.mux.0.publisher;
    // Refuse the malformed document before replacing the saved file.
    publisher.request(Some("{".into()));
    assert_eq!(fixture.mux.flush().await, Flushed::Deferred);
    let deferred = fixture.published.load(Ordering::SeqCst);
    publisher.request(Some(CREATED.into()));
    assert_eq!(fixture.saved().await, CREATED);
    let resumed = fixture.published.load(Ordering::SeqCst);
    assert!(deferred > 0, "the page missed the automatic retry");
    assert!(
        resumed > deferred,
        "the page still reports a retry after the save"
    );
}

#[tokio::test]
async fn a_claimed_respawn_keeps_the_original_row() {
    let fixture = fixture(None);
    let json = r#"{"sessionId":"11111111-aaaa","muxName":"reverie-11111111","pid":10,"mode":"claude","attached":false}"#;
    let created = registered(fixture.read(Read::MuxRegister { row: row(json) }));
    assert_eq!(generation(&created), 1);
    let respawn = fixture.begin("11111111-aaaa").unwrap();
    assert_eq!(fixture.begin("11111111-aaaa"), Err(Refusal::OWNED));
    assert_eq!(
        fixture.mux.published().unwrap().mutations,
        std::slice::from_ref(&respawn)
    );
    let respawned = {
        let mut registry = fixture.mux.registry();
        let original = registry.sessions.mutation_target(&respawn).unwrap();
        assert_eq!(
            registry.sessions.respawned(&respawn, &original, 11),
            Err(Refusal::REPLACED)
        );
        registry
            .sessions
            .begin_respawn(&respawn, &original)
            .unwrap();
        assert_eq!(
            registry.sessions.begin_respawn(&respawn, &original),
            Err(Refusal::REPLACED)
        );
        let registration = registry
            .sessions
            .respawned(&respawn, &original, 11)
            .unwrap();
        fixture.mux.save(&registry);
        registration
    };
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
    let late = fixture.read(Read::MuxCreatePublish {
        mutation: claim.clone(),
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
async fn candidate_end_publishes_only_after_confirmed_native_exit() {
    use reverie_contracts::terminal_lane_v1::EndScope;

    let fixture = fixture(Some(CREATED));
    let mutation = fixture.begin(LOCAL).unwrap();
    let publish = || Read::MuxEndPublish {
        mutation: mutation.clone(),
    };
    let stop = || Effect::EndClaimed {
        mutation: mutation.clone(),
        scope: EndScope::Pane,
    };
    assert_eq!(fixture.read(publish()), Err(Refusal::REPLACED));
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Ended(Ended::Unconfirmed));
    assert_eq!(
        fixture.mux.tmux(stop()).await,
        Ok(Outcome::Ended(Ended::Unconfirmed))
    );
    assert_eq!(fixture.read(publish()), Err(Refusal::REPLACED));
    assert_eq!(fixture.mux.tmux(stop()).await, Err(Refusal::REPLACED));
    assert_eq!(
        fixture.host.effects.lock().unwrap().as_slice(),
        [Effect::End {
            name: "reverie-0b9d6c1e".into(),
            only: Some(4242),
        }]
    );
    fixture.registration(LOCAL);
    fixture.read(Read::MuxRelease { mutation }).unwrap();
    let confirmed = fixture.begin(LOCAL).unwrap();
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Ended(Ended::Ended));
    assert_eq!(
        fixture
            .mux
            .tmux(Effect::EndClaimed {
                mutation: confirmed.clone(),
                scope: EndScope::Pane
            })
            .await,
        Ok(Outcome::Ended(Ended::Ended)),
    );
    let publish = || Read::MuxEndPublish {
        mutation: confirmed.clone(),
    };
    assert_eq!(fixture.read(publish()), Ok(Reply::MuxDone));
    assert_eq!(fixture.read(publish()), Err(Refusal::REPLACED));
    assert!(!fixture.saved().await.contains(LOCAL));
}

#[tokio::test]
async fn claimed_end_cannot_retire_a_replacement_after_dispatch() {
    use reverie_contracts::terminal_lane_v1::EndScope;

    let fixture = fixture(Some(CREATED));
    let mutation = fixture.begin(LOCAL).unwrap();
    let mux = fixture.mux.clone();
    *fixture.host.during_effect.lock().unwrap() = Some(Box::new(move || {
        let replacement = row(
            r#"{"sessionId":"0b9d6c1e-6c0f-4f38-9d2e-1f0a1b2c3d4e","muxName":"reverie-0b9d6c1e","pid":7222}"#,
        );
        assert!(matches!(
            mux.read(Read::MuxRegister { row: replacement }),
            Some(Ok(Reply::MuxRegistered { .. }))
        ));
    }));
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Ended(Ended::Ended));
    assert_eq!(
        fixture
            .mux
            .tmux(Effect::EndClaimed {
                mutation: mutation.clone(),
                scope: EndScope::Session
            })
            .await,
        Err(Refusal::REPLACED)
    );
    assert_eq!(
        fixture.read(Read::MuxEndPublish { mutation }),
        Err(Refusal::REPLACED)
    );
    let published = fixture.mux.published().unwrap();
    assert!(published.ended.is_empty());
    assert!(fixture.row(LOCAL).contains(r#""pid":7222"#));
}

#[tokio::test]
async fn uncertain_session_end_never_publishes_or_erases_the_original_registration() {
    use reverie_contracts::terminal_lane_v1::EndScope;
    for status in [Ended::Unverified, Ended::Unconfirmed] {
        let fixture = fixture(Some(CREATED));
        let original = fixture.registration(LOCAL);
        let ends = fixture.mux.ends();
        let mutation = fixture.begin(LOCAL).unwrap();
        let stop = || Effect::EndClaimed {
            mutation: mutation.clone(),
            scope: EndScope::Session,
        };
        *fixture.host.outcome.lock().unwrap() = Some(Outcome::Ended(status));
        assert_eq!(fixture.mux.tmux(stop()).await, Ok(Outcome::Ended(status)));
        assert_eq!(
            fixture.read(Read::MuxEndPublish {
                mutation: mutation.clone()
            }),
            Err(Refusal::REPLACED)
        );
        assert_eq!(fixture.mux.tmux(stop()).await, Err(Refusal::REPLACED));
        assert_eq!(fixture.host.effects.lock().unwrap().len(), 1);
        fixture.read(Read::MuxRelease { mutation }).unwrap();
        assert_eq!(fixture.registration(LOCAL), original);
        assert!(fixture.mux.published().unwrap().ended.is_empty());
        assert!(!ends.has_changed().unwrap());
    }
}

#[tokio::test]
async fn console_recovery_cannot_abandon_an_in_flight_front_end() {
    let fixture = fixture(Some(CREATED));
    let id = SessionId::parse(LOCAL).unwrap();
    let registration = fixture.registration(LOCAL);
    let mux = fixture.mux.clone();
    let session_id = id.clone();
    *fixture.host.during_effect.lock().unwrap() = Some(Box::new(move || {
        let begin = || {
            mux.read(Read::MuxBegin {
                session_id: session_id.clone(),
            })
        };
        assert_eq!(begin(), Some(Err(Refusal::OWNED)));
        // The console got a conflict without a local ticket and assumes its
        // original begin reply was lost. The front is still awaiting tmux.
        let abandoned = mux.read(Read::MuxAbandon {
            session_id: session_id.clone(),
        });
        assert_eq!(begin(), Some(Err(Refusal::OWNED)));
        assert_eq!(abandoned, Some(Err(Refusal::OWNED)));
        let mutation = mux.published().unwrap().mutations[0].clone();
        assert_eq!(
            mux.read(Read::MuxRelease { mutation }),
            Some(Ok(Reply::MuxDone))
        );
        assert_eq!(begin(), Some(Err(Refusal::OWNED)));
    }));
    assert!(fixture.mux.end(&id).await);
    assert_eq!(fixture.host.effects.lock().unwrap().len(), 1);
    assert_eq!(fixture.mux.published().unwrap().ended, [registration]);
    assert!(!fixture.saved().await.contains(LOCAL));
    assert!(fixture.begin(LOCAL).is_ok());
}

#[tokio::test]
async fn front_deletion_requires_an_end_reply_for_a_local_session() {
    for answer in [
        Outcome::Done(false),
        Outcome::Done(true),
        Outcome::Ended(Ended::Unconfirmed),
    ] {
        let fixture = fixture(Some(CREATED));
        let original = fixture.registration(LOCAL);
        *fixture.host.outcome.lock().unwrap() = Some(answer);
        assert!(!fixture.mux.end(&SessionId::parse(LOCAL).unwrap()).await);
        assert_eq!(fixture.registration(LOCAL), original);
        assert!(fixture.mux.published().unwrap().ended.is_empty());
        assert!(fixture.saved().await.contains(LOCAL));
    }
}

#[tokio::test]
async fn only_a_confirmed_published_removal_can_issue_one_inner_stop() {
    let mut saved: serde_json::Value = serde_json::from_str(CREATED).unwrap();
    let key = "1".repeat(32);
    saved[1]["docker"]["engine"] = "docker".into();
    saved[1][DOCKER_PANE] = key.clone().into();
    let fixture = fixture(Some(&saved.to_string()));
    let id = SessionId::parse(BOXED).unwrap();
    let expected = end::inner(&record(&row(&fixture.row(BOXED))).unwrap()).unwrap();
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Ended(Ended::Unconfirmed));
    assert!(!fixture.mux.end(&id).await);
    assert!(fixture.host.inner.lock().unwrap().is_empty());
    let registration = fixture.registration(BOXED);
    saved[1][DOCKER_PANE] = "b".repeat(32).into();
    fixture
        .read(Read::MuxPut {
            registration,
            row: row(&saved[1].to_string()),
        })
        .unwrap();
    assert_eq!(
        record(&row(&fixture.row(BOXED))).unwrap().text(DOCKER_PANE),
        Some(key)
    );
    assert!(fixture.mux.end(&id).await);
    assert!(!fixture.mux.end(&id).await);
    assert_eq!(fixture.host.inner.lock().unwrap().as_slice(), [expected]);
}

#[tokio::test]
async fn compatibility_registration_or_an_edited_placement_cannot_grant_an_inner_stop() {
    let mut saved: serde_json::Value = serde_json::from_str(CREATED).unwrap();
    saved[1]["docker"]["engine"] = "docker".into();
    saved[1][DOCKER_PANE] = "1".repeat(32).into();
    let id = SessionId::parse(BOXED).unwrap();
    let new = fixture(None);
    new.read(Read::MuxRegister {
        row: row(&saved[1].to_string()),
    })
    .unwrap();
    assert!(new.mux.end(&id).await);
    assert!(new.host.inner.lock().unwrap().is_empty());
    let old = fixture(Some(&saved.to_string()));
    saved[1]["docker"]["containerName"] = "other".into();
    old.read(Read::MuxPut {
        registration: old.registration(BOXED),
        row: row(&saved[1].to_string()),
    })
    .unwrap();
    assert!(old.mux.end(&id).await);
    assert!(old.host.inner.lock().unwrap().is_empty());
}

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
async fn registered_liveness_reports_the_original_pane_only() {
    let id = "synthetic-observation";
    let name = "reverie-5a7e0001";
    let stored =
        format!(r#"[{{"sessionId":"{id}","muxName":"{name}","pid":999999991,"discovered":true}}]"#);
    let fixture = fixture(Some(&stored));
    let registration = fixture.registration(id);
    let read = || Effect::RegisteredLiveness {
        name: name.into(),
        registration: registration.clone(),
    };
    for (report, expected) in [
        (
            format!("0 999999991 {name}"),
            PaneLiveness::Live { pid: 999999991 },
        ),
        (format!("0 999999992 {name}"), PaneLiveness::Unreadable),
        (format!("1 999999992 {name}"), PaneLiveness::Unreadable),
        (format!("1 999999991 {name}"), PaneLiveness::Dead),
        (format!("0 999999991 {name}-2"), PaneLiveness::Missing),
        (
            format!("0 999999991 {name}\n0 999999992 {name}"),
            PaneLiveness::Ambiguous,
        ),
    ] {
        *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(Some(Part {
            part: report,
            rest: None,
        })));
        assert_eq!(
            fixture.mux.tmux(read()).await,
            Ok(Outcome::RegisteredLiveness(expected))
        );
    }
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(None));
    assert_eq!(
        fixture.mux.tmux(read()).await,
        Ok(Outcome::RegisteredLiveness(PaneLiveness::Unreadable))
    );
}

#[tokio::test]
async fn wait_pane_death_caches_only_the_original_registration() {
    let id = "synthetic-wait";
    let name = "reverie-5a7e0001";
    let stored = format!(r#"[{{"sessionId":"{id}","muxName":"{name}","pid":999999991}}]"#);
    let fixture = fixture(Some(&stored));
    let original = fixture.registration(id);
    let read = |registration: Registration| Effect::WaitPaneDead {
        name: name.into(),
        registration,
    };
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(Some(Part {
        part: format!("1 999999991 {name}"),
        rest: None,
    })));
    assert_eq!(
        fixture.mux.tmux(read(original.clone())).await,
        Ok(Outcome::Done(true))
    );
    assert_eq!(
        fixture.mux.tmux(read(original.clone())).await,
        Ok(Outcome::Done(true))
    );
    assert_eq!(fixture.host.effects.lock().unwrap().len(), 1);

    let replacement = row(&fixture.row(id));
    fixture
        .mux
        .read(Read::MuxRemove {
            registration: original.clone(),
        })
        .unwrap()
        .unwrap();
    fixture
        .mux
        .read(Read::MuxRegister { row: replacement })
        .unwrap()
        .unwrap();
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(Some(Part {
        part: format!("0 999999991 {name}"),
        rest: None,
    })));
    assert_eq!(
        fixture.mux.tmux(read(original)).await,
        Err(Refusal::REPLACED)
    );
    assert_eq!(
        fixture.mux.tmux(read(fixture.registration(id))).await,
        Ok(Outcome::Done(false))
    );
    assert_eq!(fixture.host.effects.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn registered_liveness_refuses_a_change_during_the_host_read() {
    let id = "synthetic-observation";
    let name = "reverie-5a7e0001";
    let stored = format!(r#"[{{"sessionId":"{id}","muxName":"{name}","pid":999999991}}]"#);
    let fixture = fixture(Some(&stored));
    let registration = fixture.registration(id);
    let read = || Effect::RegisteredLiveness {
        name: name.into(),
        registration: registration.clone(),
    };
    let concurrent = fixture.mux.clone();
    let original = registration.clone();
    let replacement = row(&fixture.row(id));
    *fixture.host.during_effect.lock().unwrap() = Some(Box::new(move || {
        concurrent
            .read(Read::MuxRemove {
                registration: original,
            })
            .unwrap()
            .unwrap();
        concurrent
            .read(Read::MuxRegister { row: replacement })
            .unwrap()
            .unwrap();
    }));
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(Some(Part {
        part: format!("0 999999991 {name}"),
        rest: None,
    })));
    assert_eq!(fixture.mux.tmux(read()).await, Err(Refusal::REPLACED));
    assert_eq!(fixture.mux.tmux(read()).await, Err(Refusal::REPLACED));
    assert_eq!(
        fixture.host.effects.lock().unwrap().as_slice(),
        [Effect::Liveness]
    );
}

fn mouse_report(text: &str) -> Outcome {
    Outcome::Text(Some(Part {
        part: text.into(),
        rest: None,
    }))
}

#[tokio::test]
async fn mouse_mode_retries_a_failed_write_and_updates_after_layout_changes() {
    let name = "reverie-5a7e0001";
    let stored =
        format!(r#"[{{"sessionId":"synthetic-mouse","muxName":"{name}","pid":999999991}}]"#);
    let fixture = fixture(Some(&stored));
    let solo = "%1:0:999999991:80:24";
    let split = "%1:0:999999991:40:24\n%2:1:999999992:40:24";
    let mut applied = Default::default();
    let read = || Effect::Panes { name: name.into() };
    let write = |on| Effect::Mouse {
        name: name.into(),
        on,
    };
    for (report, accepted, expected) in [
        (split, false, vec![read(), write(true)]),
        (split, true, vec![read(), write(true)]),
        (split, true, vec![read()]),
        ("", true, vec![read()]),
        (solo, true, vec![read(), write(false)]),
    ] {
        let outcomes = if expected.len() == 2 {
            VecDeque::from([mouse_report(report), Outcome::Done(accepted)])
        } else {
            VecDeque::from([mouse_report(report)])
        };
        *fixture.host.outcomes.lock().unwrap() = outcomes;
        fixture.mux.refresh_mouse_mode(&mut applied).await;
        assert_eq!(*fixture.host.effects.lock().unwrap(), expected);
        fixture.host.effects.lock().unwrap().clear();
    }
}

#[tokio::test]
async fn mouse_mode_does_not_apply_a_layout_read_before_the_pane_was_replaced() {
    let id = "synthetic-mouse";
    let name = "reverie-5a7e0001";
    let stored = format!(r#"[{{"sessionId":"{id}","muxName":"{name}","pid":999999991}}]"#);
    let fixture = fixture(Some(&stored));
    let original = fixture.registration(id);
    let replacement = row(&fixture.row(id));
    let concurrent = fixture.mux.clone();
    *fixture.host.during_effect.lock().unwrap() = Some(Box::new(move || {
        concurrent
            .read(Read::MuxRemove {
                registration: original,
            })
            .unwrap()
            .unwrap();
        concurrent
            .read(Read::MuxRegister { row: replacement })
            .unwrap()
            .unwrap();
    }));
    let report = "%1:0:999999991:40:24\n%2:1:999999992:40:24";
    *fixture.host.outcome.lock().unwrap() = Some(mouse_report(report));
    let mut applied = Default::default();
    fixture.mux.refresh_mouse_mode(&mut applied).await;
    assert!(applied.is_empty());
    assert_eq!(
        *fixture.host.effects.lock().unwrap(),
        vec![Effect::Panes { name: name.into() }],
    );

    *fixture.host.outcome.lock().unwrap() = Some(mouse_report(report));
    fixture.mux.refresh_mouse_mode(&mut applied).await;
    assert_eq!(
        fixture.host.effects.lock().unwrap().last(),
        Some(&Effect::Mouse {
            name: name.into(),
            on: true
        }),
    );
}

#[tokio::test]
async fn provider_observation_stops_on_an_original_dead_pane() {
    let id = "synthetic-provider";
    let name = "reverie-5a7e0001";
    let stored = format!(r#"[{{"sessionId":"{id}","muxName":"{name}","pid":999999991}}]"#);
    let fixture = fixture(Some(&stored));
    let read = || Effect::ProviderObservation {
        name: name.into(),
        registration: fixture.registration(id),
        capture_screen: true,
    };
    for (pid, seen) in [
        (999999991, PaneLiveness::Dead),
        (999999992, PaneLiveness::Unreadable),
    ] {
        *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(Some(Part {
            part: format!("1 {pid} {name}"),
            rest: None,
        })));
        assert_eq!(
            fixture.mux.tmux(read()).await,
            Ok(Outcome::ProviderObservation {
                before: seen,
                after: seen,
                screen: None
            }),
        );
    }
    assert_eq!(
        fixture.host.effects.lock().unwrap().as_slice(),
        [Effect::Liveness, Effect::Liveness]
    );
}

#[tokio::test]
async fn provider_observation_requires_a_second_live_report_even_without_screen() {
    let id = "synthetic-provider";
    let name = "reverie-5a7e0001";
    let stored = format!(r#"[{{"sessionId":"{id}","muxName":"{name}","pid":999999991}}]"#);
    let fixture = fixture(Some(&stored));
    *fixture.host.outcome.lock().unwrap() = Some(Outcome::Text(Some(Part {
        part: format!("0 999999991 {name}"),
        rest: None,
    })));
    let read = Effect::ProviderObservation {
        name: name.into(),
        registration: fixture.registration(id),
        capture_screen: false,
    };
    assert_eq!(
        fixture.mux.tmux(read).await,
        Ok(Outcome::ProviderObservation {
            before: PaneLiveness::Live { pid: 999999991 },
            after: PaneLiveness::Unreadable,
            screen: None,
        }),
    );
    assert_eq!(
        fixture.host.effects.lock().unwrap().as_slice(),
        [Effect::Liveness, Effect::Liveness]
    );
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

async fn observe_hooks(fixture: &Fixture, registration: &Registration) -> Result<Outcome, Refusal> {
    fixture
        .mux
        .tmux(Effect::ObserveLocalHooks {
            registration: registration.clone(),
            generation: "provider-generation".into(),
        })
        .await
}

async fn publish_hooks(
    mux: &Mux,
    registration: &Registration,
    ticket: RequestId,
) -> Result<Outcome, Refusal> {
    mux.tmux(Effect::PublishLocalHooks {
        registration: registration.clone(),
        ticket,
    })
    .await
}

fn hook_evidence(fixture: &Fixture) {
    *fixture.host.local_hook_evidence.lock().unwrap() = Some(
        ProviderHookBinding::from_observation(&[42; 32], "provider-generation"),
    );
}

#[tokio::test]
async fn local_hook_observation_is_published_once_and_compatibility_rows_cannot_overwrite_it() {
    let fixture = fixture(Some(CREATED));
    let original = fixture.registration(LOCAL);
    hook_evidence(&fixture);
    let Outcome::LocalHookObservation(Some(ticket)) =
        observe_hooks(&fixture, &original).await.unwrap()
    else {
        panic!("missing hook observation");
    };
    assert!(!fixture.row(LOCAL).contains("localProviderHooks"));
    assert_eq!(
        publish_hooks(&fixture.mux, &original, ticket).await,
        Ok(Outcome::Done(true))
    );
    assert_eq!(
        publish_hooks(&fixture.mux, &original, ticket).await,
        Err(Refusal::REPLACED)
    );
    let saved = fixture.saved().await;
    assert!(saved.contains("localProviderHooks"));

    let mut edited: serde_json::Value = serde_json::from_str(&fixture.row(LOCAL)).unwrap();
    edited["name"] = serde_json::json!("renamed");
    edited["localProviderHooks"] = serde_json::json!({"pane":"foreign","generation":"foreign"});
    fixture
        .read(Read::MuxPut {
            registration: original.clone(),
            row: row(&edited.to_string()),
        })
        .unwrap();
    let saved = fixture.saved().await;
    assert!(saved.contains("renamed"));
    assert!(saved.contains("localProviderHooks"));
    assert!(!saved.contains("foreign"));
    fixture
        .mux
        .tmux(Effect::ClearLocalHooks {
            registration: original,
        })
        .await
        .unwrap();
    assert!(!fixture.saved().await.contains("localProviderHooks"));
}

#[tokio::test]
async fn local_hook_observation_cannot_follow_a_registration_replacement() {
    let fixture = fixture(Some(CREATED));
    let original = fixture.registration(LOCAL);
    hook_evidence(&fixture);
    let mux = fixture.mux.clone();
    let original_row = row(&fixture.row(LOCAL));
    *fixture.host.during_effect.lock().unwrap() = Some(Box::new(move || {
        mux.read(Read::MuxRegister { row: original_row })
            .unwrap()
            .unwrap();
    }));
    assert_eq!(
        observe_hooks(&fixture, &original).await,
        Err(Refusal::REPLACED)
    );
    assert_ne!(fixture.registration(LOCAL), original);
    assert!(!fixture.row(LOCAL).contains("localProviderHooks"));
}

#[tokio::test]
async fn local_hook_clear_invalidates_an_observed_ticket_before_publication() {
    let fixture = fixture(Some(CREATED));
    let original = fixture.registration(LOCAL);
    hook_evidence(&fixture);
    let Outcome::LocalHookObservation(Some(ticket)) =
        observe_hooks(&fixture, &original).await.unwrap()
    else {
        panic!("missing hook observation");
    };
    fixture
        .mux
        .tmux(Effect::ClearLocalHooks {
            registration: original.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        publish_hooks(&fixture.mux, &original, ticket).await,
        Err(Refusal::REPLACED)
    );
    assert_eq!(
        observe_hooks(&fixture, &fixture.registration(BOXED)).await,
        Err(Refusal::REPLACED)
    );
    assert!(!fixture.row(LOCAL).contains("localProviderHooks"));
}
