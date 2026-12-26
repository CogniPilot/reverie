use super::*;
use serde_json::{Value, json};
use std::future::ready;

const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BOX: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Fixture {
    cursor: String,
    config: String,
    created: bool,
    running: bool,
    stopped: bool,
    actions: Vec<&'static str>,
    lose: Option<&'static str>,
    deny_publication: bool,
}

impl Fixture {
    fn new() -> Self {
        let image = format!("sha256:{}", "c".repeat(64));
        let manifest = "d".repeat(64);
        let original = "e".repeat(64);
        let home = "/fixture/worker";
        Self {
            cursor: json!({
                "sourceStop":{"phase":"closed", "sourceContainerId":original},
                "seed":{"moveId":"move",
                    "source":{"binding":{"containerId":original},
                        "record":{"employeeId":"employee","destination":{"containerId":original,"home":{"source":home}}}},
                    "target":{"workerImage":{"imageId":image,"clientManifestDigest":manifest}}}
            })
            .to_string(),
            config: json!({"Image":image,"Labels":{
                "reverie.box.plan-source.box":BOX,
                "reverie.box.plan-source.move":"move",
                "reverie.box.plan-source.employee":"employee",
                "reverie.box.plan-source.container":original,
                "org.reverie.worker-client.manifest":manifest,
            },"HostConfig":{"Mounts":[{"Target":"/home/agent","Source":home}]}}).to_string(),
            created: false,
            running: false,
            stopped: false,
            actions: Vec::new(),
            lose: None,
            deny_publication: false,
        }
    }

    async fn run(&mut self, action: Action) -> Result<bool, &'static str> {
        let journal = ReaderJournal::parse(&self.cursor, BOX, &self.config).unwrap();
        drive(action, journal, |effect| ready(self.reply(effect))).await
    }

    fn phase(&self) -> Value {
        let cursor: Value = serde_json::from_str(&self.cursor).unwrap();
        cursor["sourceReader"]["phase"].clone()
    }

    fn reply(&mut self, effect: Effect) -> std::result::Result<Option<String>, &'static str> {
        match effect {
            Effect::Create(name) => {
                assert!(name.starts_with("reverie-boxed-"));
                assert_eq!(self.phase(), "create-issued");
                self.created = true;
                self.result("create", Some(ID.to_owned()))
            }
            Effect::ReadCommand(args) => {
                assert_eq!(&args[..2], ["container", "ls"]);
                Ok(Some(if self.created { ID } else { "" }.to_owned()))
            }
            Effect::Command(args) => self.command(&args),
            Effect::Inspect(id) => {
                assert_eq!(id.as_str(), ID);
                Ok(Some(self.state()))
            }
            Effect::Init(id) => {
                assert_eq!(id.as_str(), ID);
                Ok(Some(r#"{"startTicks":"71"}"#.to_owned()))
            }
            Effect::CheckHome | Effect::CheckAccount => Ok(None),
            Effect::Publish(change) => {
                if self.deny_publication {
                    return Err("journal refused");
                }
                let current: Value = serde_json::from_str(&self.cursor).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&change.before).unwrap(),
                    current
                );
                self.cursor = change.after;
                Ok(None)
            }
        }
    }

    fn command(&mut self, args: &[String]) -> std::result::Result<Option<String>, &'static str> {
        match args {
            [kind, action, id] if kind == "container" && action == "start" => {
                assert_eq!(id, ID);
                assert_eq!(self.phase(), "start-issued");
                self.running = true;
                self.result("start", None)
            }
            [kind, action, time, value, id] if kind == "container" && action == "stop" => {
                assert_eq!([time, value, id], ["--time", "2", ID]);
                assert_eq!(self.phase(), "close-issued");
                self.running = false;
                self.stopped = true;
                self.result("stop", None)
            }
            _ => panic!("unexpected command {args:?}"),
        }
    }

    fn result(
        &mut self,
        action: &'static str,
        reply: Option<String>,
    ) -> std::result::Result<Option<String>, &'static str> {
        self.actions.push(action);
        if self.lose == Some(action) {
            self.lose = None;
            return Err("reply lost");
        }
        Ok(reply)
    }

    fn state(&self) -> String {
        assert!(self.created);
        let status = match (self.running, self.stopped) {
            (true, _) => "running",
            (_, true) => "exited",
            _ => "created",
        };
        json!({
            "Running": self.running, "Paused": false, "Dead": false, "Restarting": false,
            "Status": status, "Pid": if self.running { 91 } else { 0 },
        })
        .to_string()
    }
}

#[tokio::test]
async fn lost_create_start_and_stop_replies_observe_the_original_helper() {
    let mut fixture = Fixture::new();
    for (action, phase) in [("create", "create-issued"), ("start", "start-issued")] {
        fixture.lose = Some(action);
        assert!(matches!(
            fixture.run(Action::Open).await,
            Err(Failure::Effect("reply lost"))
        ));
        assert_eq!(fixture.phase(), phase);
    }
    assert!(fixture.run(Action::Open).await.unwrap());
    assert_eq!(fixture.phase(), "running");
    fixture.lose = Some("stop");
    assert!(matches!(
        fixture.run(Action::Close).await,
        Err(Failure::Effect("reply lost"))
    ));
    assert_eq!(fixture.phase(), "close-issued");
    assert!(!fixture.run(Action::Open).await.unwrap());
    assert!(!fixture.run(Action::Close).await.unwrap());
    assert_eq!(fixture.phase(), "closed");
    assert_eq!(fixture.actions, ["create", "start", "stop"]);
}

#[tokio::test]
async fn create_and_stop_require_their_own_acknowledged_cursor_edits() {
    let mut fixture = Fixture::new();
    fixture.deny_publication = true;
    assert!(matches!(
        fixture.run(Action::Open).await,
        Err(Failure::Effect("journal refused"))
    ));
    assert!(fixture.actions.is_empty());
    fixture.deny_publication = false;
    assert!(fixture.run(Action::Open).await.unwrap());
    fixture.deny_publication = true;
    assert!(matches!(
        fixture.run(Action::Close).await,
        Err(Failure::Effect("journal refused"))
    ));
    assert!(fixture.running);
    assert_eq!(fixture.actions, ["create", "start"]);
}
