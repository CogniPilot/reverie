//! The console's `experts-api` cases for the routes the Office owns, over a real socket.
use super::{Fixture, INVITED, PASSWORD, Reply, Running, account};
use reverie_store::chat_database::{Store, WindowInput, WindowRoom};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const EXPERTS: &str = "/api/experts";
const SETTINGS: &str = "/api/experts-settings";
const LIMITS: &str = "/api/experts-settings/hiring-limits";
const PERMISSION: &str = "/api/company/employees/e1/hiring-permission";
const DELEGATE: &str = "11111111-1111-4111-8111-111111111111";
const OTHER_AGENT: &str = "22222222-2222-4222-8222-222222222222";
const DAMAGED: &str = "experts.json is damaged; fix or move it aside (nothing was changed)";
const LIMITED: &str = "This login has limited channel access";
const OWNER_ONLY: &str = "Only the owner may do this";

fn alpha() -> Value {
    json!({
        "id": "alpha", "name": "Alpha", "icon": "A", "role": "Compiler reviewer",
        "persona": "A careful reviewer of compiler changes.",
        "expertise": ["parsing", "code generation"], "kind": "expert",
        "defaults": {"mode": "claude"}, "rooms": []
    })
}

fn beta() -> Value {
    json!({
        "name": "Beta", "icon": "B", "role": "Test writer",
        "persona": "Writes small, focused tests.", "expertise": ["testing"],
        "kind": "implementer", "defaults": {"mode": "claude", "effort": "medium"}
    })
}

fn with(mut body: Value, changes: Value) -> Value {
    for (key, value) in changes.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

fn private(path: &Path, text: &str) {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn rooms(data: &Fixture, ids: &[&str]) {
    let mut store = Store::open(&data.0.join("chat.db")).unwrap();
    let live: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    let wires: Vec<String> = ids
        .iter()
        .map(|id| json!({"id": id, "name": id, "createdAt": 100}).to_string())
        .collect();
    let selected = live
        .iter()
        .zip(&wires)
        .map(|(id, data)| WindowRoom {
            id,
            data,
            week: None,
            messages: Vec::new(),
            visible: None,
        })
        .collect();
    let input = WindowInput {
        live: &live,
        limit: 1_000,
        selected,
    };
    store.sync_window(input, None).unwrap();
}

struct Office {
    data: Fixture,
    running: Running,
    owner: String,
    origin: String,
}

impl Office {
    /// An Office with the console's two seed templates and two files its seeding skips.
    async fn seeded() -> Self {
        Self::start(|data| {
            let seed = data.0.join("expert-seed");
            data.write("expert-seed/alpha.json", alpha());
            data.write("expert-seed/beta.json", beta());
            private(&seed.join("broken.json"), "{ not json");
            data.write(
                "expert-seed/leaky.json",
                with(
                    beta(),
                    json!({"persona": format!("key {}", "k".repeat(40))}),
                ),
            );
            Some(seed)
        })
        .await
    }

    async fn start(prepare: impl FnOnce(&Fixture) -> Option<PathBuf>) -> Self {
        Self::start_in(prepare, &[]).await
    }

    /// An Office started with more of the console's environment.
    async fn start_in(
        prepare: impl FnOnce(&Fixture) -> Option<PathBuf>,
        more: &[(&str, &str)],
    ) -> Self {
        let data = Fixture::new();
        data.write("owner-auth.json", account("owner", 1));
        data.write(
            &format!("people/{INVITED}/owner-auth.json"),
            account("invited", 1),
        );
        data.roster(false);
        let seed = prepare(&data);
        let mut env: Vec<(&str, &std::ffi::OsStr)> = seed
            .iter()
            .map(|seed| ("REVERIE_EXPERTS_SEED_DIR", seed.as_os_str()))
            .collect();
        env.extend(
            more.iter()
                .map(|(name, value)| (*name, std::ffi::OsStr::new(value))),
        );
        let running = Running::with_env(&data.0, false, &env).await;
        let owner = running.login("owner", PASSWORD).await.cookie();
        let origin = format!("http://{}", running.authority);
        Self {
            data,
            running,
            owner,
            origin,
        }
    }

    fn file(&self) -> PathBuf {
        self.data.0.join("experts.json")
    }

    fn text(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }

    fn state(&self) -> Value {
        serde_json::from_str(&self.text()).unwrap()
    }

    fn audits(&self) -> Vec<Value> {
        fs::read_to_string(self.data.0.join("admin-audit.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn get(&self, path: &str) -> Reply {
        self.running
            .call("GET", path, "", &[("cookie", &self.owner)])
            .await
    }

    async fn send(&self, method: &str, path: &str, body: &Value) -> Reply {
        self.send_with(method, path, body, &[]).await
    }

    async fn send_with(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        extra: &[(&str, &str)],
    ) -> Reply {
        let mut headers = vec![
            ("cookie", self.owner.as_str()),
            ("origin", self.origin.as_str()),
            ("content-type", "application/json"),
        ];
        headers.extend_from_slice(extra);
        let body = body.to_string();
        self.running.call(method, path, &body, &headers).await
    }

    async fn settings(&self) -> Value {
        self.get(EXPERTS).await.json["data"]["settings"].clone()
    }
}

fn refused(reply: &Reply, status: u16, code: &str, error: &str) {
    assert_eq!(reply.status, status, "{}", reply.json);
    assert_eq!(
        reply.json,
        json!({"success": false, "error": error, "errorCode": code})
    );
}

#[tokio::test]
async fn the_first_read_seeds_the_file_and_no_stranger_or_invited_person_reads_it() {
    let office = Office::seeded().await;
    let anonymous = office.running.call("GET", EXPERTS, "", &[]).await;
    refused(&anonymous, 401, "UNAUTHORIZED", "Sign in as the owner");
    let guest = office.running.login("invited", PASSWORD).await.cookie();
    let limited = office
        .running
        .call("GET", EXPERTS, "", &[("cookie", &guest)])
        .await;
    refused(&limited, 403, "FORBIDDEN", LIMITED);
    assert!(!office.file().exists());

    let listed = office.get(EXPERTS).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    assert_eq!(listed.json["success"], true);
    let data = &listed.json["data"];
    let ids: Vec<&str> = data["experts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|expert| expert["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["alpha", "beta"]);
    assert_eq!(data["hires"], json!([]));
    assert_eq!(data["storageUncertain"], false);
    assert_eq!(
        data["settings"],
        json!({
            "hireDelegates": [], "hireEmployeeDelegates": [], "maxHiresPerDay": 2, "maxActive": 5,
            "requireBudgetStopForDelegates": false, "budgetStopGraceMinutes": 10
        })
    );
    assert_eq!(
        data["limits"],
        json!({"hiresLast24h": 0, "maxHiresPerDay": 2, "active": 0, "maxActive": 5})
    );
    let mode = fs::metadata(office.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(office.text().starts_with(
        "{\n  \"version\": 2,\n  \"templates\": [\n    {\n      \"id\": \"alpha\",\n"
    ));

    let one = office.get("/api/experts/beta").await;
    let expert = &one.json["data"]["expert"];
    assert_eq!(expert["name"], "Beta");
    assert_eq!(expert["kind"], "implementer");
    assert_eq!(expert["expertise"], json!(["testing"]));
    assert_eq!(one.json["data"]["hires"], json!([]));
    let nobody = office.get("/api/experts/nobody").await;
    refused(&nobody, 404, "NOT_FOUND", "No such expert template");
    assert!(office.audits().is_empty());
}

#[tokio::test]
async fn an_office_without_a_seed_starts_empty_and_writes_nothing() {
    let office = Office::start(|_| None).await;
    let listed = office.get(EXPERTS).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    assert_eq!(listed.json["data"]["experts"], json!([]));
    assert!(!office.file().exists());
}

#[tokio::test]
async fn the_owner_creates_updates_and_deletes_a_template_with_an_audit_line_each() {
    let office = Office::seeded().await;
    let gamma = with(beta(), json!({"name": "Gamma"}));
    let headers = [
        ("cookie", office.owner.as_str()),
        ("origin", office.origin.as_str()),
        ("content-type", "application/json; charset=utf-8"),
    ];
    let body = r#"{"rooms":[],"name":" Gamma ","icon":"B","role":"Test writer","persona":"Writes small, focused tests.","expertise":["testing"],"kind":"implementer","defaults":{"effort":"medium","mode":"claude"}}"#;
    let created = office
        .running
        .raw("PUT", "/api/experts/gamma", body.as_bytes(), &headers)
        .await;
    assert_eq!(created.status, 200);
    let created = String::from_utf8(created.body.to_vec()).unwrap();
    let first: Value = serde_json::from_str(&created).unwrap();
    let at = first["data"]["expert"]["createdAt"].as_u64().unwrap();
    // The console's reply, key for key: the id first, then the schema's order.
    assert_eq!(
        created,
        format!(
            concat!(
                r#"{{"success":true,"data":{{"expert":{{"id":"gamma","name":"Gamma","icon":"B","role":"Test writer","#,
                r#""persona":"Writes small, focused tests.","expertise":["testing"],"kind":"implementer","#,
                r#""defaults":{{"mode":"claude","effort":"medium"}},"rooms":[],"createdAt":{0},"updatedAt":{0}}}}}}}"#
            ),
            at
        )
    );
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let lead = with(gamma, json!({"role": "Lead test writer"}));
    let updated = office.send("PUT", "/api/experts/gamma", &lead).await;
    assert_eq!(updated.status, 200, "{}", updated.json);
    let expert = &updated.json["data"]["expert"];
    assert_eq!(expert["role"], "Lead test writer");
    assert_eq!(expert["createdAt"], at);
    assert!(expert["updatedAt"].as_u64().unwrap() > at);
    let saved = office.state();
    let stored = saved["templates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["id"] == "gamma")
        .unwrap();
    assert_eq!(stored, expert);

    let removed = office
        .send("DELETE", "/api/experts/gamma", &json!({}))
        .await;
    assert_eq!(removed.json, json!({"success": true, "data": {}}));
    let ids: Vec<Value> = office.state()["templates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["id"].clone())
        .collect();
    assert_eq!(ids, ["alpha", "beta"]);
    let audits = office.audits();
    let lines: Vec<(&str, &str, &str)> = audits
        .iter()
        .map(|line| {
            let field = |name: &str| line[name].as_str().unwrap();
            (field("admin"), field("action"), field("target"))
        })
        .collect();
    assert_eq!(
        lines,
        [
            ("owner", "expert_template_set", "gamma"),
            ("owner", "expert_template_set", "gamma"),
            ("owner", "expert_template_delete", "gamma"),
        ]
    );
    assert_eq!(audits[0]["detail"]["created"], true);
    assert_eq!(audits[1]["detail"]["created"], false);
    assert_eq!(
        audits[0]["detail"]["personaSha256"],
        "b69d4453d4635fb51a35bd63a62b648a7a3858a6d4b444f4f3ecd40e85e92fd8"
    );
    assert!(!format!("{audits:?}").contains("Writes small"));
    let again = office
        .send("DELETE", "/api/experts/gamma", &json!({}))
        .await;
    refused(&again, 404, "NOT_FOUND", "No such expert template");
    assert_eq!(office.audits().len(), 3);
}

/// Every route the console keeps to the owner: a request for it, and the console's refusal.
fn owner_only() -> Vec<(&'static str, &'static str, Value, &'static str)> {
    let changed = with(alpha(), json!({"role": "Changed"}));
    let delta = with(beta(), json!({"name": "Delta"}));
    let settings = json!({"hireDelegates": [OTHER_AGENT], "maxActive": 50});
    let limits = json!({
        "expected": {"maxHiresPerDay": 2, "maxActive": 5},
        "limits": {"maxHiresPerDay": 4, "maxActive": 8}
    });
    let grant = json!({"expectedSessionId": DELEGATE, "expected": false, "enabled": true});
    let template = "Only the owner creates or changes an expert template";
    let permission = "Only the owner changes employee hiring permissions";
    vec![
        ("PUT", "/api/experts/alpha", changed, template),
        ("PUT", "/api/experts/delta", delta, template),
        (
            "DELETE",
            "/api/experts/beta",
            Value::Null,
            "Only the owner removes an expert template",
        ),
        (
            "PUT",
            SETTINGS,
            settings,
            "Only the owner changes the experts settings",
        ),
        (
            "PATCH",
            LIMITS,
            limits,
            "Only the owner changes company hiring limits",
        ),
        ("PUT", PERMISSION, grant, permission),
        ("GET", PERMISSION, Value::Null, permission),
    ]
}

#[tokio::test]
async fn an_agent_header_changes_nothing_whatever_its_value() {
    let office = Office::seeded().await;
    office.get(EXPERTS).await;
    let before = office.text();
    // Any value of the agent header, an empty one too, with the owner's own cookie beside it.
    for value in [DELEGATE, "garbage", ""] {
        for (method, path, body, error) in owner_only() {
            let agent = [("x-reverie-parent-session", value)];
            let reply = office.send_with(method, path, &body, &agent).await;
            refused(&reply, 403, "FORBIDDEN", error);
        }
    }
    assert_eq!(office.text(), before);
    assert!(office.audits().is_empty());
}

#[tokio::test]
async fn another_person_or_a_request_from_elsewhere_changes_nothing() {
    let office = Office::seeded().await;
    office.get(EXPERTS).await;
    let before = office.text();
    let guest = office.running.login("invited", PASSWORD).await.cookie();
    let json = ("content-type", "application/json");
    let origin = ("origin", office.origin.as_str());
    let owner = ("cookie", office.owner.as_str());
    let foreign = ("origin", "http://elsewhere.example");
    for (method, path, body, _) in owner_only() {
        let body = body.to_string();
        let running = &office.running;
        let limited = [("cookie", guest.as_str()), origin, json];
        let limited = running.call(method, path, &body, &limited).await;
        // An invited person's login reaches the channels only, whatever the route.
        refused(&limited, 403, "FORBIDDEN", LIMITED);
        if method == "GET" {
            continue;
        }
        // Without this console as the origin, or without a sign-in, nothing is read or changed.
        let elsewhere = running.call(method, path, &body, &[owner, json]).await;
        let error = "Owner requests must come from this console";
        refused(&elsewhere, 403, "FORBIDDEN", error);
        let anonymous = running.call(method, path, &body, &[origin, json]).await;
        refused(&anonymous, 401, "UNAUTHORIZED", "Sign in as the owner");
        let foreign = [owner, json, foreign];
        let foreign = running.call(method, path, &body, &foreign).await;
        assert_eq!(foreign.status, 403, "{method} {path}");
    }
    assert_eq!(office.text(), before);
    assert!(office.audits().is_empty());
}

#[tokio::test]
async fn a_template_is_refused_in_the_console_words_and_leaves_the_file_alone() {
    let office = Office::start(|data| {
        rooms(data, &["side"]);
        data.write("expert-seed/alpha.json", alpha());
        Some(data.0.join("expert-seed"))
    })
    .await;
    office.get(EXPERTS).await;
    let before = office.text();
    let secret = "looks like a credential; templates hold names only, never secrets";
    let marker = ["-----BEGIN", "PRIVATE KEY-----"].join(" ");
    let cases = [
        (
            json!({"persona": format!("Use key sk-{}", "x".repeat(30))}),
            format!("persona: {secret}"),
        ),
        (
            json!({"persona": format!("token ghp_{}", "A1".repeat(15))}),
            format!("persona: {secret}"),
        ),
        (json!({"persona": marker}), format!("persona: {secret}")),
        (
            json!({"expertise": [format!("{}_{}", "Q".repeat(20), "z9".repeat(12))]}),
            format!("expertise[0]: {secret}"),
        ),
        (
            json!({"data_dir": "../memory"}),
            r#"body: Unrecognized key: "data_dir""#.into(),
        ),
        (
            json!({"initial_self": {"consciousness": "x", "directives": []}}),
            r#"body: Unrecognized key: "initial_self""#.into(),
        ),
        (
            json!({"persona": "p".repeat(4001)}),
            "persona: Too big: expected string to have <=4000 characters".into(),
        ),
        (
            json!({"defaults": {"mode": "no-such-cli"}}),
            "defaults.mode: Unknown CLI mode".into(),
        ),
        (
            json!({"defaults": {"mode": "claude", "apiKey": "value"}}),
            r#"defaults: Unrecognized key: "apiKey""#.into(),
        ),
        (
            json!({"id": "beta"}),
            "The id in the body differs from the path".into(),
        ),
        (
            json!({"rooms": ["side", "no-such-room"]}),
            r#"rooms: no room with id "no-such-room""#.into(),
        ),
    ];
    for (change, error) in cases {
        let reply = office
            .send("PUT", "/api/experts/alpha", &with(alpha(), change))
            .await;
        refused(&reply, 400, "INVALID_INPUT", &error);
        assert!(!reply.json.to_string().contains("xxxxxxxxxx"));
    }
    let named = with(alpha(), json!({"id": "Alpha"}));
    let reply = office.send("PUT", "/api/experts/Alpha", &named).await;
    let id = "An expert id is lowercase letters, digits, - or _ (64 at most)";
    refused(&reply, 400, "INVALID_INPUT", id);
    // A body the console's parser would not hand to the route.
    for body in ["{ not json", "", r#"{"__proto__":{"a":1},"name":"x"}"#] {
        let headers = [
            ("cookie", office.owner.as_str()),
            ("origin", office.origin.as_str()),
            ("content-type", "application/json"),
        ];
        let reply = office
            .running
            .call("PUT", "/api/experts/alpha", body, &headers)
            .await;
        assert_eq!(reply.status, 400, "{body}");
        let reply = office
            .running
            .call("PUT", "/api/experts/alpha", body, &headers[..2])
            .await;
        assert_eq!(reply.status, 415, "{body}");
    }
    assert_eq!(office.text(), before);
    assert!(office.audits().is_empty());

    let roomed = with(alpha(), json!({"rooms": ["side"]}));
    let saved = office.send("PUT", "/api/experts/alpha", &roomed).await;
    assert_eq!(saved.status, 200, "{}", saved.json);
    assert_eq!(saved.json["data"]["expert"]["rooms"], json!(["side"]));
    assert_eq!(office.state()["templates"][0]["rooms"], json!(["side"]));
}

#[tokio::test]
async fn settings_are_read_changed_and_written_back_whole() {
    let office = Office::seeded().await;
    let before = office.settings().await;
    let next = with(
        before.clone(),
        json!({"maxActive": 6, "hireDelegates": [DELEGATE]}),
    );
    let put = office.send("PUT", SETTINGS, &next).await;
    assert_eq!(put.status, 200, "{}", put.json);
    assert_eq!(put.json["data"]["settings"], next);
    assert_eq!(office.settings().await, next);
    assert_eq!(office.state()["settings"], next);
    let audits = office.audits();
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0]["action"], "expert_settings");
    assert_eq!(audits[0]["target"], "experts-settings");
    assert_eq!(audits[0]["detail"], next);

    let stale = json!({
        "expected": {"maxHiresPerDay": 2, "maxActive": 5},
        "limits": {"maxHiresPerDay": 4, "maxActive": 8}
    });
    let reply = office.send("PATCH", LIMITS, &stale).await;
    refused(
        &reply,
        409,
        "CONFLICT",
        "Hiring limits changed; refresh before saving",
    );
    let current = with(
        stale.clone(),
        json!({"expected": {"maxHiresPerDay": 2, "maxActive": 6}}),
    );
    let changed = office.send("PATCH", LIMITS, &current).await;
    assert_eq!(changed.status, 200, "{}", changed.json);
    let expected = with(next, json!({"maxHiresPerDay": 4, "maxActive": 8}));
    assert_eq!(changed.json["data"]["settings"], expected);
    assert_eq!(office.settings().await, expected);
    let again = office.send("PATCH", LIMITS, &current).await;
    refused(
        &again,
        409,
        "CONFLICT",
        "Hiring limits changed; refresh before saving",
    );
    let audits = office.audits();
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[1]["action"], "expert_hiring_limits");
    assert_eq!(audits[1].get("target"), None);
    assert_eq!(
        audits[1]["detail"],
        json!({"maxHiresPerDay": 4, "maxActive": 8})
    );
    assert_eq!(
        office.get(EXPERTS).await.json["data"]["limits"],
        json!({"hiresLast24h": 0, "maxHiresPerDay": 4, "active": 0, "maxActive": 8})
    );
}

#[tokio::test]
async fn settings_and_limits_refuse_what_the_console_refuses() {
    let office = Office::seeded().await;
    office.get(EXPERTS).await;
    let saved = office.text();
    for (method, path, body, error) in [
        (
            "PUT",
            SETTINGS,
            json!({"maxActive": 51}),
            "maxActive: Too big: expected number to be <=50",
        ),
        (
            "PUT",
            SETTINGS,
            json!({"foo": 1}),
            r#"body: Unrecognized key: "foo""#,
        ),
        (
            "PUT",
            SETTINGS,
            json!({"hireDelegates": [format!("ghp_{}", "A1".repeat(10))]}),
            "hireDelegates[0]: looks like a credential",
        ),
        (
            "PUT",
            SETTINGS,
            json!([]),
            "body: Invalid input: expected object, received array",
        ),
        (
            "PATCH",
            LIMITS,
            json!({}),
            "Invalid input: expected object, received undefined",
        ),
        (
            "PATCH",
            LIMITS,
            json!({
                "expected": {"maxHiresPerDay": 2, "maxActive": 5},
                "limits": {"maxHiresPerDay": 21, "maxActive": 8}
            }),
            "Too big: expected number to be <=20",
        ),
    ] {
        let reply = office.send(method, path, &body).await;
        refused(&reply, 400, "INVALID_INPUT", error);
    }
    assert_eq!(office.text(), saved);
    assert!(office.audits().is_empty());
}

/// An Office with one employee at a session, one without, and one of another owner.
async fn staffed() -> Office {
    Office::start(|data| {
        data.write(
            "company.json",
            json!({"employees": [
                {"id": "e1", "name": "Grant target", "sessionId": DELEGATE},
                {"id": "resting", "name": "No session"},
                {"id": "theirs", "name": "Another owner's", "owner": INVITED, "sessionId": OTHER_AGENT}
            ]}),
        );
        data.write(
            "experts.json",
            json!({"version": 2, "templates": [], "hires": [],
                "settings": {"hireDelegates": [OTHER_AGENT, DELEGATE], "maxActive": 7}}),
        );
        None
    })
    .await
}

#[tokio::test]
async fn an_employee_without_one_current_session_has_no_grant_to_read_or_change() {
    let office = staffed().await;
    let before = office.text();
    for missing in ["resting", "theirs", "nobody"] {
        let path = format!("/api/company/employees/{missing}/hiring-permission");
        let reply = office.get(&path).await;
        refused(
            &reply,
            409,
            "CONFLICT",
            "Current employee session is unavailable",
        );
        let reply = office.send("PUT", &path, &json!({})).await;
        refused(
            &reply,
            409,
            "CONFLICT",
            "Current employee session is unavailable",
        );
    }
    assert_eq!(office.text(), before);
    assert!(office.audits().is_empty());
}

#[tokio::test]
async fn one_employee_hiring_grant_changes_from_the_state_the_owner_read() {
    let office = staffed().await;
    let url = PERMISSION;
    let read = office.get(url).await;
    assert_eq!(
        read.json,
        json!({"success": true, "data": {
            "employeeId": "e1", "sessionId": DELEGATE, "enabled": true, "source": "legacy-session"
        }})
    );
    let body = json!({"expectedSessionId": DELEGATE, "expected": true, "enabled": true});
    let invalid = office
        .send("PUT", url, &json!({"expectedSessionId": DELEGATE}))
        .await;
    refused(
        &invalid,
        400,
        "INVALID_INPUT",
        "Invalid input: expected boolean, received undefined",
    );
    let stale = with(body.clone(), json!({"expectedSessionId": OTHER_AGENT}));
    let reply = office.send("PUT", url, &stale).await;
    refused(
        &reply,
        409,
        "CONFLICT",
        "Employee session changed; refresh permission",
    );
    let unexpected = with(body.clone(), json!({"expected": false}));
    let reply = office.send("PUT", url, &unexpected).await;
    refused(
        &reply,
        409,
        "CONFLICT",
        "Hiring permission changed; refresh before saving",
    );
    assert!(office.audits().is_empty());

    let saved = office.send("PUT", url, &body).await;
    assert_eq!(
        saved.json,
        json!({"success": true, "data": {
            "employeeId": "e1", "sessionId": DELEGATE, "enabled": true, "source": "employee"
        }})
    );
    // The grant now follows the employee, and only this session's older grant was replaced.
    let settings = office.settings().await;
    assert_eq!(settings["hireDelegates"], json!([OTHER_AGENT]));
    assert_eq!(settings["hireEmployeeDelegates"], json!(["e1"]));
    assert_eq!(settings["maxActive"], 7);
    assert_eq!(office.get(url).await.json["data"]["source"], "employee");
    let audits = office.audits();
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0]["action"], "employee_hiring_permission");
    assert_eq!(audits[0]["target"], "e1");
    assert_eq!(
        audits[0]["detail"],
        json!({"sessionId": DELEGATE, "enabled": true})
    );

    let off = json!({"expectedSessionId": DELEGATE, "expected": true, "enabled": false});
    let removed = office.send("PUT", url, &off).await;
    assert_eq!(removed.json["data"]["source"], "none");
    assert_eq!(removed.json["data"]["enabled"], false);
    assert_eq!(office.settings().await["hireEmployeeDelegates"], json!([]));
    let reply = office.send("PUT", url, &off).await;
    refused(
        &reply,
        409,
        "CONFLICT",
        "Hiring permission changed; refresh before saving",
    );
}

fn hire(id: &str, session: &str, status: &str, owner: Option<&str>) -> Value {
    let mut hire = json!({
        "id": id, "templateId": "alpha", "sessionId": session, "employeeId": format!("e-{id}"),
        "by": "owner", "reason": "review the parser", "hiredAt": 5, "status": status,
        "startup": {"phase": "legacy"}
    });
    if let Some(owner) = owner {
        hire["owner"] = json!(owner);
    }
    hire
}

#[tokio::test]
async fn hires_are_listed_with_their_saved_session_and_keep_their_template() {
    let office = Office::start(|data| {
        let template = with(alpha(), json!({"createdAt": 1, "updatedAt": 2}));
        data.write(
            "experts.json",
            json!({"version": 2, "templates": [template], "settings": {}, "hires": [
                hire("h1", "saved", "active", None),
                hire("h2", "ended", "active", None),
                hire("h3", "saved", "retired", None),
                hire("h4", "saved", "active", Some(INVITED)),
            ]}),
        );
        data.write(
            "state.json",
            json!({"sessions": {"saved": {"id": "saved"}}}),
        );
        None
    })
    .await;
    let before = office.text();
    let listed = office.get(EXPERTS).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    let hires = listed.json["data"]["hires"].as_array().unwrap();
    let shown: Vec<(&str, Option<bool>)> = hires
        .iter()
        .map(|hire| (hire["id"].as_str().unwrap(), hire["sessionLive"].as_bool()))
        .collect();
    assert_eq!(
        shown,
        [("h1", Some(true)), ("h2", Some(false)), ("h3", None)]
    );
    // Another owner's hire is not shown, and it still counts against the caps.
    assert_eq!(
        listed.json["data"]["limits"],
        json!({"hiresLast24h": 0, "maxHiresPerDay": 2, "active": 3, "maxActive": 5})
    );
    let detail = office.get("/api/experts/alpha").await;
    assert_eq!(detail.json["data"]["hires"].as_array().unwrap().len(), 3);
    assert_eq!(detail.json["data"]["hires"][0].get("sessionLive"), None);

    let removed = office
        .send("DELETE", "/api/experts/alpha", &json!({}))
        .await;
    refused(
        &removed,
        409,
        "CONFLICT",
        "Retire the active hires of this template first",
    );
    assert_eq!(office.text(), before);
    // A template change keeps every hire as it was.
    let changed = with(alpha(), json!({"role": "Lead reviewer"}));
    let saved = office.send("PUT", "/api/experts/alpha", &changed).await;
    assert_eq!(saved.status, 200, "{}", saved.json);
    assert_eq!(saved.json["data"]["expert"]["createdAt"], 1);
    let state = office.state();
    assert_eq!(state["hires"].as_array().unwrap().len(), 4);
    assert_eq!(
        state["hires"][3],
        hire("h4", "saved", "active", Some(INVITED))
    );
    assert_eq!(state["hireRequests"], json!([]));
}

#[tokio::test]
async fn a_damaged_file_is_reported_and_never_overwritten() {
    for damaged in [
        "{ not json",
        r#"{"version":2,"templates":[],"settings":{},"hires":[],"extra":1}"#,
    ] {
        let office = Office::start(|data| {
            private(&data.0.join("experts.json"), damaged);
            data.write("expert-seed/alpha.json", alpha());
            data.write(
                "company.json",
                json!({"employees": [{"id": "e1", "name": "E", "sessionId": DELEGATE}]}),
            );
            Some(data.0.join("expert-seed"))
        })
        .await;
        let permission = "/api/company/employees/e1/hiring-permission";
        for path in [EXPERTS, "/api/experts/alpha", permission] {
            refused(&office.get(path).await, 503, "OPERATION_FAILED", DAMAGED);
        }
        let limits = json!({
            "expected": {"maxHiresPerDay": 2, "maxActive": 5},
            "limits": {"maxHiresPerDay": 4, "maxActive": 8}
        });
        let grant = json!({"expectedSessionId": DELEGATE, "expected": false, "enabled": true});
        for (method, path, body) in [
            ("PUT", "/api/experts/alpha", alpha()),
            ("DELETE", "/api/experts/alpha", json!({})),
            ("PUT", SETTINGS, json!({})),
            ("PATCH", LIMITS, limits),
            ("PUT", permission, grant),
        ] {
            let reply = office.send(method, path, &body).await;
            refused(&reply, 503, "OPERATION_FAILED", DAMAGED);
        }
        assert_eq!(office.text(), damaged);
        assert!(office.audits().is_empty());
    }
}

#[tokio::test]
async fn a_custom_cli_mode_is_refused_until_this_office_can_check_it() {
    let office = Office::start(|data| {
        data.write("clis.json", json!({"clis": {"ours": {"command": "ours"}}}));
        None
    })
    .await;
    let custom = with(beta(), json!({"defaults": {"mode": "ours"}}));
    let reply = office.send("PUT", "/api/experts/ours", &custom).await;
    let error = "defaults.mode: This Office cannot check a custom CLI mode yet";
    refused(&reply, 400, "INVALID_INPUT", error);
    assert!(!office.file().exists());
    let stored = json!({"version": 2, "settings": {}, "hires": [], "templates": [
        with(custom, json!({"id": "ours", "createdAt": 1, "updatedAt": 1}))
    ]})
    .to_string();
    private(&office.file(), &stored);
    let unqualified =
        "experts.json names a custom CLI mode this Office cannot check yet (nothing was changed)";
    refused(
        &office.get(EXPERTS).await,
        503,
        "OPERATION_FAILED",
        unqualified,
    );
    let reply = office.send("PUT", "/api/experts/beta", &beta()).await;
    refused(&reply, 503, "OPERATION_FAILED", unqualified);
    assert_eq!(office.text(), stored);
}

/// An Office with one saved session of the owner's company and one of another owner.
async fn with_saved_sessions(more: &[(&str, &str)]) -> Office {
    Office::start_in(
        |data| {
            data.write(
                "state.json",
                json!({"sessions": {
                    DELEGATE: {"id": DELEGATE},
                    OTHER_AGENT: {"id": OTHER_AGENT, "owner": "someone"},
                }}),
            );
            let seed = data.0.join("expert-seed");
            data.write("expert-seed/alpha.json", alpha());
            Some(seed)
        },
        more,
    )
    .await
}

#[tokio::test]
async fn an_agent_reads_the_templates_and_changes_nothing() {
    let office = with_saved_sessions(&[]).await;
    let running = &office.running;
    // Outside the laptop runtime the console takes the header as a hint: a session it knows.
    for hint in [DELEGATE, &DELEGATE[..8], &format!(" {DELEGATE} ")] {
        let agent = [("x-reverie-parent-session", hint)];
        let listed = running.call("GET", EXPERTS, "", &agent).await;
        assert_eq!(listed.status, 200, "{hint}: {}", listed.json);
        assert_eq!(listed.json["data"]["experts"][0]["id"], "alpha");
        assert_eq!(listed.json["data"]["settings"]["maxActive"], 5);
        let one = running.call("GET", "/api/experts/alpha", "", &agent).await;
        assert_eq!(one.json["data"]["expert"]["name"], "Alpha", "{hint}");
        let missing = running.call("GET", "/api/experts/nobody", "", &agent).await;
        refused(&missing, 404, "NOT_FOUND", "No such expert template");
    }
    // A session nobody saved, one of another owner, or a prefix too short to name one.
    for hint in ["garbage", "", OTHER_AGENT, &DELEGATE[..7]] {
        let agent = [("x-reverie-parent-session", hint)];
        let reply = running.call("GET", EXPERTS, "", &agent).await;
        refused(&reply, 403, "FORBIDDEN", OWNER_ONLY);
    }
    let before = office.text();
    let json = ("content-type", "application/json");
    let agent = ("x-reverie-parent-session", DELEGATE);
    for (method, path, body, _) in owner_only() {
        let body = body.to_string();
        for headers in [
            vec![agent, json],
            vec![agent, json, ("origin", &office.origin)],
        ] {
            let reply = running.call(method, path, &body, &headers).await;
            refused(&reply, 403, "FORBIDDEN", OWNER_ONLY);
        }
    }
    assert_eq!(office.text(), before);
    assert!(office.audits().is_empty());
}

#[tokio::test]
async fn a_named_service_reads_the_templates_and_changes_nothing() {
    const TOKEN: &str = "synthetic-service-token";
    let office = Office::start(|data| {
        let mut owner = account("owner", 1);
        let hash = format!("{:x}", Sha256::digest(TOKEN.as_bytes()));
        owner["services"] = json!([{"name": "watcher", "hash": hash}]);
        data.write("owner-auth.json", owner);
        let seed = data.0.join("expert-seed");
        data.write("expert-seed/alpha.json", alpha());
        Some(seed)
    })
    .await;
    let running = &office.running;
    let service = ("x-reverie-service-token", TOKEN);
    let listed = running.call("GET", EXPERTS, "", &[service]).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    assert_eq!(listed.json["data"]["experts"][0]["id"], "alpha");
    // A token the account does not name is no credential at all.
    let unknown = [("x-reverie-service-token", "not-a-service")];
    let reply = running.call("GET", EXPERTS, "", &unknown).await;
    refused(&reply, 401, "UNAUTHORIZED", "Sign in as the owner");
    let before = office.text();
    let json = ("content-type", "application/json");
    for (method, path, body, _) in owner_only() {
        let reply = running
            .call(method, path, &body.to_string(), &[service, json])
            .await;
        refused(&reply, 403, "FORBIDDEN", OWNER_ONLY);
    }
    assert_eq!(office.text(), before);
}

#[tokio::test]
async fn a_machine_credential_this_office_did_not_issue_is_refused_before_anything_else() {
    let office = with_saved_sessions(&[]).await;
    let headers = [
        ("x-reverie-worker-identity", "synthetic"),
        ("x-reverie-parent-session", DELEGATE),
    ];
    for (method, path) in [("GET", EXPERTS), ("PUT", SETTINGS)] {
        let raw = office.running.raw(method, path, b"{}", &headers).await;
        assert_eq!(raw.status, 403, "{method} {path}");
        assert_eq!(&raw.body[..], b"Docker worker identity refused");
    }
    assert!(!office.file().exists());
}

#[tokio::test]
async fn the_consoles_own_password_for_agents_is_not_checked_here_so_they_are_turned_away() {
    let office = with_saved_sessions(&[("REVERIE_PASSWORD", "synthetic-only")]).await;
    let running = &office.running;
    for header in ["x-reverie-parent-session", "x-reverie-service-token"] {
        let raw = running
            .raw("GET", EXPERTS, b"", &[(header, DELEGATE)])
            .await;
        assert_eq!(raw.status, 401, "{header}");
        assert_eq!(&raw.body[..], b"Unauthorized");
        assert_eq!(raw.headers["www-authenticate"], "Basic realm=\"Reverie\"");
    }
    let anonymous = running.call("GET", EXPERTS, "", &[]).await;
    refused(&anonymous, 401, "UNAUTHORIZED", "Owner sign-in required");
    // The owner's sign-in is the browser's one login in that mode too.
    assert_eq!(office.get(EXPERTS).await.status, 200);
}

#[tokio::test]
async fn separate_workspace_mode_is_refused_whole() {
    let office = with_saved_sessions(&[("REVERIE_MULTIUSER", "1")]).await;
    let error = "Expert templates are unavailable in separate-workspace mode";
    refused(&office.get(EXPERTS).await, 409, "CONFLICT", error);
    let reply = office.send("PUT", "/api/experts/beta", &beta()).await;
    refused(&reply, 409, "CONFLICT", error);
    assert!(!office.file().exists());
}

#[tokio::test]
async fn a_restricted_owner_and_a_mixed_invited_login_get_the_console_refusals() {
    let office = Office::start(|data| {
        let mut owner = account("owner", 1);
        owner["mustChange"] = json!(true);
        data.write("owner-auth.json", owner);
        None
    })
    .await;
    let reply = office.get(EXPERTS).await;
    let error = "Change the one-time password first";
    refused(&reply, 403, "PASSWORD_CHANGE_REQUIRED", error);
    let guest = office.running.login("invited", PASSWORD).await.cookie();
    let mixed = [
        ("cookie", guest.as_str()),
        ("x-reverie-parent-session", DELEGATE),
    ];
    let reply = office.running.call("GET", EXPERTS, "", &mixed).await;
    let error = "A human login cannot act as an agent or service";
    refused(&reply, 403, "FORBIDDEN", error);
}

#[tokio::test]
async fn a_custom_cli_mode_the_console_accepted_in_this_registry_is_accepted_here() {
    let office = Office::start(|data| {
        data.write(
            "clis.json",
            json!({"clis": {"ours": {"command": "ours"}, "broken": {}}}),
        );
        None
    })
    .await;
    let registry = fs::read(office.data.0.join("clis.json")).unwrap();
    let digest = format!("{:x}", Sha256::digest(&registry));
    office.data.write(
        "cli-modes.json",
        json!({"version": 1, "registry": digest, "custom": ["ours"]}),
    );
    let custom = with(beta(), json!({"defaults": {"mode": "ours"}}));
    let saved = office.send("PUT", "/api/experts/ours", &custom).await;
    assert_eq!(saved.status, 200, "{}", saved.json);
    assert_eq!(saved.json["data"]["expert"]["defaults"]["mode"], "ours");
    assert_eq!(office.get(EXPERTS).await.status, 200);
    // The console dropped the other entry: it is an unknown mode there and here.
    let dropped = with(beta(), json!({"defaults": {"mode": "broken"}}));
    let reply = office.send("PUT", "/api/experts/broken", &dropped).await;
    refused(
        &reply,
        400,
        "INVALID_INPUT",
        "defaults.mode: Unknown CLI mode",
    );
}

#[tokio::test]
async fn an_office_of_laptops_takes_no_bare_session_name_for_an_agent() {
    // The backend is selected, so the console demands the laptop's machine credential.
    let office = with_saved_sessions(&[("REVERIE_RUNTIME_BACKEND", "boxed-docker-v1")]).await;
    let running = &office.running;
    let agent = [("x-reverie-parent-session", DELEGATE)];
    for (method, path) in [("GET", EXPERTS), ("PUT", SETTINGS)] {
        let raw = running.raw(method, path, b"{}", &agent).await;
        assert_eq!(raw.status, 403, "{method} {path}");
        assert_eq!(&raw.body[..], b"Docker worker identity required");
    }
    let forged = [("x-reverie-worker-identity", "synthetic")];
    let raw = running.raw("GET", EXPERTS, b"", &forged).await;
    assert_eq!(raw.status, 403);
    assert_eq!(&raw.body[..], b"Docker worker identity refused");
    assert_eq!(office.get(EXPERTS).await.status, 200);
}
