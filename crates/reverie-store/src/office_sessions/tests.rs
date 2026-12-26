use super::*;
use crate::worker_storage::instruction_temporary_name;
use reverie_contracts::js_json;
use serde_json::{Value as Json, json};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

struct Office(PathBuf);

impl Office {
    fn new() -> Self {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, value: Json) {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(self.0.join(name))
            .unwrap();
        writeln!(file, "{value}").unwrap();
    }

    fn list(&self, panes: &[PaneRow]) -> Vec<Json> {
        let mut exits = PaneExits::default();
        exits.observe(panes, 900.0);
        let seen = Observation {
            panes,
            exits: &exits,
            now: 1000.0,
            worker_socket: false,
        };
        SavedOfficeSessions::read(&self.0)
            .unwrap()
            .listing(&seen)
            .into_iter()
            .map(|row| {
                let mut wire = String::new();
                js_json::stringify(&Value::Object(row), &mut wire);
                serde_json::from_str(&wire).unwrap()
            })
            .collect()
    }
}

impl Drop for Office {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pane(name: &str, pid: i32) -> PaneRow {
    PaneRow {
        session_name: name.into(),
        pid: Some(pid),
        dead: Some(false),
        exit_status: None,
        exit_signal: None,
    }
}

#[test]
fn a_session_is_listed_from_its_saved_settings_and_its_pane() {
    let office = Office::new();
    office.write(
        "mux-sessions.json",
        json!([
            {"sessionId":"aaaaaaaa-1","muxName":"reverie-aaaaaaaa","pid":41,"createdAt":5,
             "workingDir":"/work/a","mode":"claude","name":"terminal name",
             "statusLine":{"path":"/run/status"}},
            {"sessionId":"bbbbbbbb-1","muxName":"reverie-bbbbbbbb","pid":42,"mode":"shell"},
        ]),
    );
    office.write(
        "state.json",
        json!({"sessions":{"aaaaaaaa-1":{
            "id":"aaaaaaaa-1","pid":999,"status":"busy","name":"Ada","nameSource":"manual",
            "createdAt":3,"lastActivityAt":77,"parentSessionId":"parent",
            "subscriptionProfile":{"id":"p1","label":"Plan","provider":"anthropic"},
            "autoCompactEnabled":true,"autoCompactThreshold":90000,"color":"blue","pinned":true,
            "pinnedAt":12,"totalCost":1.5,"inputTokens":10,"outputTokens":5,"niceValue":4,
            "effort":"high","model":"opus","advisorModel":"claude-opus-5-5",
            "customModel":{"endpointId":"e1","modelId":"m1","label":"Local"},
            "__customModel":{"endpointId":"e1","modelId":"m1","label":"Local",
                "envKeys":["SECRET_KEY"],"configDir":"/private"},
            "__envOverrides":{"CLAUDE_CONFIG_DIR":"/private/login"},
            "displayModel":{"model":"m1","source":"custom"},
            "codexConfig":{"resumeSessionId":"thread"},"openCodeConfig":{"model":"x"},
            "claudeSessionChain":["first","second"],"lastSubmitAt":88,
            "cliVersion":"1.2.3","ralphEnabled":true,"currentTaskId":"task","respawnEnabled":true,
            "isWorking":true,"attachmentHistory":[{"id":"x","externalPath":"/private/file"}],
        }}}),
    );
    let rows = office.list(&[pane("reverie-bbbbbbbb", 52), pane("reverie-aaaaaaaa", 51)]);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        serde_json::from_str::<Json>(
            r#"{
            "id":"aaaaaaaa-1","pid":51,"status":"idle","workingDir":"/work/a",
            "parentSessionId":"parent","createdAt":5,"lastActivityAt":77,"name":"Ada",
            "nameSource":"manual","mode":"claude",
            "subscriptionProfile":{"id":"p1","label":"Plan","provider":"anthropic"},
            "runtimeThreads":{},"autoClearEnabled":false,"autoClearThreshold":140000,
            "autoCompactEnabled":true,"autoCompactThreshold":90000,"autoCompactPrompt":"",
            "autoResumeEnabled":false,"statusLineExporter":{"path":"/run/status"},
            "imageWatcherEnabled":false,"pinned":true,"pinnedAt":12,"totalCost":1.5,
            "inputTokens":10,"outputTokens":5,"niceEnabled":false,"niceValue":4,"color":"blue",
            "flickerFilterEnabled":false,"openCodeConfig":{"model":"x"},"effort":"high",
            "model":"opus","advisorModel":"claude-opus-5-5",
            "customModel":{"endpointId":"e1","modelId":"m1","label":"Local"},
            "displayModel":{"model":"m1","source":"custom"},"lastSubmitAt":88,
            "claudeSessionChain":["first","second"],"claudeSessionId":"second",
            "runtimeHealth":"unknown","runtimeHealthScope":"provider",
            "workerViewerReconnect":false,"viewerInputHeld":false,
            "viewerInspectionRequested":false,"viewerHealth":"connected",
            "providerDispatchHeld":false,"providerDispatchHoldKind":null,
            "providerInputHeld":false,"providerPresence":null,
            "tokens":{"input":10,"output":5,"total":15},
            "autoClear":{"enabled":false,"threshold":140000},
            "nice":{"enabled":false,"niceValue":4}
        }"#
        )
        .unwrap()
    );
    // A terminal the Office never saved a session for still lists, with the console's defaults.
    assert_eq!(rows[1]["id"], "bbbbbbbb-1");
    assert_eq!(rows[1]["name"], "reverie-bbbbbbbb");
    assert_eq!(rows[1]["mode"], "shell");
    assert_eq!(rows[1]["pid"], 52);
    assert_eq!(rows[1]["createdAt"], 1000);
    assert_eq!(rows[1]["claudeSessionId"], "bbbbbbbb-1");
    assert_eq!(rows[1]["color"], "default");
}

#[test]
fn only_a_session_with_a_reported_pane_is_listed_and_a_retired_plan_source_never_is() {
    let office = Office::new();
    let docker = json!({
        "hostId":"boxed-runtime","engine":"docker","owned":false,"continuation":{"operationId":"op"}
    });
    office.write(
        "mux-sessions.json",
        json!([
            {"sessionId":"aaaaaaaa-1","muxName":"reverie-aaaaaaaa","pid":41},
            {"sessionId":"bbbbbbbb-1","muxName":"reverie-bbbbbbbb","pid":42,"docker":docker},
            {"sessionId":"cccccccc-1","muxName":"reverie-cccccccc","pid":43,"docker":docker},
            {"sessionId":"dddddddd-1","muxName":"reverie-dddddddd","pid":44},
        ]),
    );
    office.write(
        "state.json",
        json!({"sessions":{
            "bbbbbbbb-1":{"id":"bbbbbbbb-1","nativePlanRetiredBy":"move","status":"stopped",
                "pid":null,"providerDispatchHeld":true,"terminalInputHeld":true,"docker":docker},
            "cccccccc-1":{"id":"cccccccc-1","viewerInputHeld":true,"terminalInputHeld":true,
                "providerDispatchHeld":true,"docker":docker},
        }}),
    );
    office.write(
        "chatrooms.json.retired.json",
        json!([{"sessionId":"dddddddd-1","name":"Old","successorId":"cccccccc-1","at":1,"rooms":[]}]),
    );
    let dead = PaneRow {
        dead: Some(true),
        exit_status: Some(2.0),
        ..pane("reverie-dddddddd", 64)
    };
    let rows = office.list(&[
        pane("reverie-bbbbbbbb", 62),
        pane("reverie-cccccccc", 63),
        dead,
    ]);
    let ids = rows.iter().map(|row| &row["id"]).collect::<Vec<_>>();
    assert_eq!(ids, ["cccccccc-1", "dddddddd-1"]);
    let boxed = &rows[0];
    assert_eq!(boxed["docker"], docker);
    assert_eq!(boxed["runtimeHealthScope"], "terminal");
    assert_eq!(boxed["workerViewerReconnect"], true);
    assert_eq!(boxed["viewerInputHeld"], true);
    assert_eq!(boxed["viewerHealth"], "disconnected");
    assert_eq!(boxed["dockerProviderViewCurrent"], false);
    assert_eq!(boxed["terminalInputHeld"], true);
    assert_eq!(boxed["providerDispatchHeld"], true);
    assert_eq!(boxed["providerDispatchHoldKind"], "intrinsic");
    assert_eq!(boxed["providerInputHeld"], true);
    let exited = &rows[1];
    assert_eq!(exited["pid"], 64);
    assert_eq!(exited["paneExit"], json!({"status":2,"at":900}));
    assert_eq!(exited["runtimeHealth"], "dead");
    assert_eq!(exited["viewerHealth"], "unknown");
    assert_eq!(exited["retired"], true);
    assert!(boxed.get("retired").is_none() && boxed.get("paneExit").is_none());
}

#[test]
fn a_saved_launch_denial_holds_input_until_the_owner_reconciles_it() {
    let office = Office::new();
    office.write(
        "mux-sessions.json",
        json!([
            {"sessionId":"aaaaaaaa-1","muxName":"reverie-aaaaaaaa","pid":41},
            {"sessionId":"bbbbbbbb-1","muxName":"reverie-bbbbbbbb","pid":42},
        ]),
    );
    let panes = [pane("reverie-aaaaaaaa", 41), pane("reverie-bbbbbbbb", 42)];
    let state = |history: Json| {
        json!({
            "sessions":{"aaaaaaaa-1":{"id":"aaaaaaaa-1"},"bbbbbbbb-1":{"id":"bbbbbbbb-1"}},
            "__providerLaunchIntentsV1":history,
        })
    };
    office.write(
        "state.json",
        state(json!({"version":1,"kind":"unconfirmed","rows":{}})),
    );
    for row in office.list(&panes) {
        assert_eq!(row["providerDispatchHoldKind"], "loaded-intent", "{row}");
        assert_eq!(row["providerInputHeld"], true);
    }
    // A history this Office cannot read denies every session, as it does for one session.
    office.write("state.json", state(json!({"version":2})));
    for row in office.list(&panes) {
        assert_eq!(row["providerDispatchHeld"], true, "{row}");
    }
    office.write(
        "state.json",
        state(json!({"version":1,"kind":"observed","rows":{}})),
    );
    for row in office.list(&panes) {
        assert_eq!(row["providerDispatchHeld"], false, "{row}");
        assert_eq!(row["providerDispatchHoldKind"], Json::Null);
    }
}

#[test]
fn a_seat_takes_its_name_and_chat_delivery_from_the_saved_documents() {
    let office = Office::new();
    office.write(
        "mux-sessions.json",
        json!([
            {"sessionId":"aaaaaaaa-1","muxName":"reverie-aaaaaaaa","pid":41,"mode":"codex",
             "name":"terminal name"},
            {"sessionId":"bbbbbbbb-1","muxName":"reverie-bbbbbbbb","pid":42,"mode":"shell"},
            {"sessionId":"cccccccc-1","muxName":"reverie-cccccccc","pid":43,"mode":"local"},
            {"sessionId":"dddddddd-1","muxName":"reverie-dddddddd","pid":44,"mode":"poller"},
            {"sessionId":"eeeeeeee-1","muxName":"reverie-eeeeeeee","pid":45,"mode":"hands"},
            {"sessionId":"restored-ffffffff","muxName":"reverie-ffffffff","pid":46,
             "discovered":true},
            {"sessionId":"gone","muxName":"reverie-0000","pid":0},
        ]),
    );
    office.write(
        "state.json",
        json!({"sessions":{
            "aaaaaaaa-1":{"id":"aaaaaaaa-1","name":"Ada"},
            "bbbbbbbb-1":{"id":"bbbbbbbb-1","name":""},
            "saved-only":{"id":"saved-only","name":"Kept"},
        }}),
    );
    let seat = |id: &str| SavedOfficeSessions::read(&office.0).unwrap().seat(id);
    let ada = seat("aaaaaaaa-1").unwrap();
    assert_eq!((ada.name.as_str(), ada.mode.as_str()), ("Ada", "codex"));
    assert_eq!(
        (ada.binding.mux_name.as_str(), ada.binding.pid),
        ("reverie-aaaaaaaa", 41)
    );
    assert!(ada.chat.accepts_chat());
    let shell = seat("bbbbbbbb-1").unwrap();
    assert_eq!(shell.name, "reverie-bbbbbbbb");
    assert_eq!(shell.chat, ChatDelivery::None);
    // A custom mode takes chat only once the owner's registry says so.
    assert_eq!(seat("cccccccc-1").unwrap().chat, ChatDelivery::None);
    office.write(
        "clis.json",
        json!({"clis":{
            "local":{"kind":"agent","acceptsChat":true},
            "poller":{"kind":"agent","capabilities":{"chatDelivery":"poll"}},
            "codex":{"kind":"shell","acceptsChat":false},
        }}),
    );
    assert_eq!(seat("cccccccc-1").unwrap().chat, ChatDelivery::Typed);
    assert!(seat("dddddddd-1").unwrap().chat.polls_chat());
    assert!(seat("eeeeeeee-1").unwrap().chat.polls_chat());
    assert!(seat("aaaaaaaa-1").unwrap().chat.accepts_chat());
    for absent in ["restored-ffffffff", "gone", "saved-only", "unknown"] {
        assert!(seat(absent).is_none(), "{absent}");
    }
    let name = |id: &str| session_name(&office.0, id).unwrap();
    assert_eq!(name("aaaaaaaa-1").as_deref(), Some("Ada"));
    assert_eq!(name("bbbbbbbb-1").as_deref(), Some("reverie-bbbbbbbb"));
    assert_eq!(name("saved-only").as_deref(), Some("Kept"));
    assert_eq!(name("unknown"), None);
    let sessions = SavedOfficeSessions::read(&office.0).unwrap();
    assert_eq!(sessions.name("aaaaaaaa-1").as_deref(), Some("Ada"));
}
