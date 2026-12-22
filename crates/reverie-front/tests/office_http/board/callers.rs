//! Every caller the console admitted to the Board: agents by their grants and seats, the owner,
//! and the people and services it turned away, in the console's words.
use super::{Fixture, INVITED, PASSWORD, Running, account, issue, waiting::seed_polls};
use crate::Reply;
use reverie_store::board::Revision;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{ffi::OsStr, fs};

const ISSUES: &str = "/api/board/issues";
const IDENTITY: &str = "/api/board/identity";
const AGENT: &str = "x-reverie-parent-session";
const JSON: (&str, &str) = ("content-type", "application/json");
const TOKEN: &str = "synthetic-service-token";
/// The coordinator the owner seated in the fixture room. No grant is recorded for it.
const CASEY: &str = "session-casey";
/// A coordinator another agent seated. The seat gives it nothing on the Board.
const GUEST: &str = "session-guest";
/// A member with no recorded grant and no seat.
const ROBIN: &str = "session-robin";
/// The owner let this one prepare decisions and took its card editing away.
const LEE: &str = "session-lee";
/// A saved terminal that is nobody's employee.
const LOOSE: &str = "session-loose";
/// Two employee records name this one session.
const TWICE: &str = "session-twice";

fn seed(data: &Fixture) {
    let mut owner = account("owner", 1);
    let hash = format!("{:x}", Sha256::digest(TOKEN.as_bytes()));
    owner["services"] = json!([{"name": "watcher", "hash": hash}]);
    data.write("owner-auth.json", owner);
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("limited", 1),
    );
    data.roster(false);
    data.write("settings.json", json!({"structuredDecisionWrites":true}));
    data.write(
        "company.json",
        json!({"settings":[{"ownerName":"Pat"}], "employees":[
            {"id":"employee-casey","name":"Casey","sessionId":CASEY},
            {"id":"employee-guest","name":"Guest","sessionId":GUEST},
            {"id":"employee-robin","name":"Robin","sessionId":ROBIN},
            {"id":"employee-lee","name":"Lee","sessionId":LEE,
                "permissions":{"editBoardIssues":false,"manageDecisions":true}},
            {"id":"employee-one","name":"One","sessionId":TWICE},
            {"id":"employee-two","name":"Two","sessionId":TWICE},
        ]}),
    );
    let sessions: serde_json::Map<String, Value> = [CASEY, GUEST, ROBIN, LEE, LOOSE, TWICE]
        .iter()
        .map(|id| ((*id).to_owned(), json!({"id": id})))
        .collect();
    data.write("state.json", json!({"sessions": sessions}));
    data.write(
        "board.json",
        json!({
            "version":1, "rev":7, "issues":[
                issue("i-casey", "doing", "employee-casey"),
                issue("i-robin", "todo", "employee-robin"),
            ], "milestones":[], "wins":[], "blockers":[],
            "decisions":[{"id":"d-open","text":"Ship?","at":10}],
            "agents":{}, "marks":[], "plans":{}
        }),
    );
    seed_polls(data);
}

struct Office {
    data: Fixture,
    running: Running,
}

impl Office {
    async fn start(env: &[(&str, &str)]) -> Self {
        let data = Fixture::new();
        seed(&data);
        let env: Vec<(&str, &OsStr)> = env
            .iter()
            .map(|(name, value)| (*name, OsStr::new(value)))
            .collect();
        let running = Running::with_env(&data.0, false, &env).await;
        Self { data, running }
    }

    async fn get(&self, session: &str, path: &str) -> Reply {
        self.running
            .call("GET", path, "", &[(AGENT, session)])
            .await
    }

    async fn send(&self, session: &str, method: &str, path: &str, body: Value) -> Reply {
        let headers = [(AGENT, session), JSON];
        self.running
            .call(method, path, &body.to_string(), &headers)
            .await
    }

    fn board(&self) -> Value {
        serde_json::from_slice(&fs::read(self.data.0.join("board.json")).unwrap()).unwrap()
    }

    fn audits(&self) -> Vec<Value> {
        fs::read_to_string(self.data.0.join("chatrooms.json.audit.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// Each audit line's action, author and session, in the order they were written.
fn authors(office: &Office) -> Vec<(String, String, String)> {
    office
        .audits()
        .iter()
        .map(|line| {
            let text = |name: &str| line[name].as_str().unwrap_or_default().to_owned();
            (text("action"), text("by"), text("session"))
        })
        .collect()
}

/// The reply of a Board handler that refused: the console's plain envelope.
fn refused(reply: &Reply, status: u16, text: &str) {
    assert_eq!(reply.status, status, "{}", reply.json);
    assert_eq!(reply.json, json!({"success":false,"error":text}));
}

/// The reply of the console's request policy, which names an error code.
fn denied(reply: &Reply, status: u16, code: &str, text: &str) {
    assert_eq!(reply.status, status, "{}", reply.json);
    assert_eq!(
        reply.json,
        json!({"success":false,"error":text,"errorCode":code})
    );
}

#[tokio::test]
async fn an_agent_is_its_employee_by_the_exact_session_it_names() {
    let office = Office::start(&[]).await;
    let casey = office.get(CASEY, IDENTITY).await;
    assert_eq!(casey.status, 200, "{}", casey.json);
    assert_eq!(
        casey.json["data"],
        json!({"identity":{"kind":"agent","sessionId":CASEY,"employeeId":"employee-casey","name":"Casey"}})
    );
    // A saved terminal with no employee is still an agent, named by its session.
    let loose = office.get(LOOSE, IDENTITY).await;
    assert_eq!(
        loose.json["data"],
        json!({"identity":{"kind":"agent","sessionId":LOOSE,"name":LOOSE}})
    );
    // The policy resolves a prefix to the session; the Board takes only the whole name.
    {
        let hint = &CASEY[..10];
        refused(
            &office.get(hint, IDENTITY).await,
            403,
            "Unknown caller session",
        );
    }
    // A session nobody saved is no credential at all.
    let unknown = office.get("session-nobody", IDENTITY).await;
    denied(&unknown, 403, "FORBIDDEN", "Only the owner may do this");
    let nobody = office.running.call("GET", IDENTITY, "", &[]).await;
    denied(&nobody, 401, "UNAUTHORIZED", "Sign in as the owner");

    // The owner's browser that names a session is taken for that agent, as the handlers took it.
    let owner = office.running.login("owner", PASSWORD).await.cookie();
    let named = [("cookie", owner.as_str()), (AGENT, ROBIN)];
    let as_agent = office.running.call("GET", IDENTITY, "", &named).await;
    assert_eq!(
        as_agent.json["data"]["identity"]["employeeId"],
        "employee-robin"
    );
    let other = [("cookie", owner.as_str()), (AGENT, "other")];
    let reply = office.running.call("GET", IDENTITY, "", &other).await;
    refused(&reply, 403, "Unknown caller session");
    let plain = [("cookie", owner.as_str())];
    let reply = office.running.call("GET", IDENTITY, "", &plain).await;
    assert_eq!(
        reply.json["data"],
        json!({"identity":{"kind":"owner","name":"Pat"}})
    );
    office.running.stop().await;
}

#[tokio::test]
async fn an_agent_reads_the_cards_and_none_of_the_owners_views() {
    let office = Office::start(&[]).await;
    let before = fs::read(office.data.0.join("board.json")).unwrap();
    let mine = office
        .get(ROBIN, &format!("{ISSUES}?mine=true&fields=id"))
        .await;
    assert_eq!(mine.status, 200, "{}", mine.json);
    assert_eq!(
        mine.json["data"],
        json!({"rev":7,"issues":[{"id":"i-robin"}]})
    );
    let all = office.get(ROBIN, ISSUES).await;
    assert_eq!(all.json["data"]["issues"].as_array().unwrap().len(), 2);
    // `mine` is the caller's employee: a terminal without one has no cards of its own.
    assert_eq!(
        office
            .get(LOOSE, &format!("{ISSUES}?mine=true"))
            .await
            .status,
        400
    );
    let exact = office.get(ROBIN, &format!("{ISSUES}/i-casey")).await;
    assert_eq!(exact.json["data"]["item"]["owner"], "employee-casey");
    let context = office.get(ROBIN, "/api/board/issue-context").await;
    assert_eq!(context.status, 200, "{}", context.json);
    assert_eq!(context.json["data"]["roster"][0]["id"], "employee-casey");
    let decision = office.get(ROBIN, "/api/board/decisions/d-open").await;
    assert_eq!(decision.status, 200, "{}", decision.json);
    assert_eq!(decision.json["data"]["item"]["id"], "d-open");
    // The owner's key for answering a decision is not an agent's to read.
    assert_eq!(decision.json["data"].get("key"), None);

    // A focus note is read by any current employee; a poll's note by the room's seats.
    let focus = office.get(ROBIN, "/api/board/agents/employee-casey").await;
    assert_eq!(focus.status, 200, "{}", focus.json);
    let absent = office.get(ROBIN, "/api/board/agents/employee-nobody").await;
    assert_eq!(absent.status, 404, "{}", absent.json);
    let poll = "/api/board/polls/office/live/note";
    assert_eq!(office.get(CASEY, poll).await.status, 200);
    refused(
        &office.get(ROBIN, poll).await,
        403,
        "Current poll room membership required",
    );
    refused(
        &office.get(LOOSE, poll).await,
        403,
        "Current employee session required",
    );

    // What waits on the owner and the planning collections are the owner's reads.
    for path in [
        "/api/board/waiting",
        "/api/board/milestones",
        "/api/board/wins",
        "/api/board/blockers",
        "/api/board/marks",
    ] {
        let reply = office.get(CASEY, path).await;
        denied(&reply, 403, "FORBIDDEN", "Only the owner may do this");
    }
    assert_eq!(fs::read(office.data.0.join("board.json")).unwrap(), before);
    office.running.stop().await;
}

#[tokio::test]
async fn an_agent_changes_what_its_grants_and_seats_allow() {
    let office = Office::start(&[]).await;
    // A member files a card for triage, whatever status it asks for.
    let filed = office
        .send(
            ROBIN,
            "POST",
            ISSUES,
            json!({"title":"Look at this","status":"todo","ifRev":7}),
        )
        .await;
    assert_eq!(filed.status, 200, "{}", filed.json);
    assert_eq!(filed.json["data"]["rev"], 8);
    assert_eq!(filed.json["data"]["item"]["status"], "triage");
    assert_eq!(filed.json["data"]["item"]["requester"], "employee-robin");
    let planned = json!({"title":"Planned","status":"todo"});
    // It edits the card assigned to it and no other.
    let own = format!("{ISSUES}/i-robin");
    let started = office
        .send(ROBIN, "PATCH", &own, json!({"status":"doing"}))
        .await;
    assert_eq!(started.status, 200, "{}", started.json);
    refused(
        &office
            .send(
                ROBIN,
                "PATCH",
                &format!("{ISSUES}/i-casey"),
                json!({"status":"done"}),
            )
            .await,
        403,
        "A member edits only its own assigned issues",
    );
    refused(
        &office
            .send(
                ROBIN,
                "POST",
                "/api/board/milestones",
                json!({"title":"M1","due":"2026-12-18"}),
            )
            .await,
        403,
        "Board management permission required to add a milestone",
    );

    // The coordinator the owner seated plans, without any recorded grant.
    let lead = office.send(CASEY, "POST", ISSUES, planned.clone()).await;
    assert_eq!(lead.status, 200, "{}", lead.json);
    assert_eq!(lead.json["data"]["item"]["status"], "todo");
    let milestone = office
        .send(
            CASEY,
            "POST",
            "/api/board/milestones",
            json!({"title":"M1","due":"2026-12-18"}),
        )
        .await;
    assert_eq!(milestone.status, 200, "{}", milestone.json);
    // A coordinator seated by another agent gets nothing from the seat.
    refused(
        &office
            .send(
                GUEST,
                "POST",
                "/api/board/milestones",
                json!({"title":"M2","due":"2026-12-18"}),
            )
            .await,
        403,
        "Board management permission required to add a milestone",
    );

    assert_eq!(
        authors(&office),
        [
            (
                "board-issue-add".into(),
                "employee-robin".into(),
                ROBIN.into()
            ),
            (
                "board-issue-update".into(),
                "employee-robin".into(),
                ROBIN.into()
            ),
            (
                "board-issue-add".into(),
                "employee-casey".into(),
                CASEY.into()
            ),
            (
                "board-milestone-add".into(),
                "employee-casey".into(),
                CASEY.into()
            ),
        ]
    );
    assert_eq!(office.board()["rev"], 11);
    office.running.stop().await;
}

#[tokio::test]
async fn the_owners_recorded_grants_decide_before_any_seat_does() {
    let office = Office::start(&[]).await;
    refused(
        &office
            .send(
                ROBIN,
                "POST",
                "/api/board/decisions",
                json!({"text":"Go?","options":["Yes","No"]}),
            )
            .await,
        403,
        "Board decision permission required to add a decision",
    );
    refused(
        &office
            .send(LEE, "POST", ISSUES, json!({"title":"No"}))
            .await,
        403,
        "Board issue editing permission required",
    );
    let decision = office
        .send(LEE, "POST", "/api/board/decisions", json!({"id":"d-lee","text":"Go?","options":["Yes","No"],"recommendation":{"option":"yes","reason":"Ready"}}))
        .await;
    assert_eq!(decision.status, 200, "{}", decision.json);
    assert_eq!(
        decision.json["data"]["item"]["recommendation"],
        json!({"option":"Yes","reason":"Ready","by":"Lee"})
    );
    // Only the owner answers one: the policy stops an agent before the handler.
    let choose = office
        .send(
            LEE,
            "POST",
            "/api/board/decisions/d-lee/choose",
            json!({"option":"Yes"}),
        )
        .await;
    denied(&choose, 403, "FORBIDDEN", "Only the owner may do this");

    // A terminal that is not one employee's one session changes nothing.
    for session in [LOOSE, TWICE] {
        refused(
            &office
                .send(session, "POST", ISSUES, json!({"title":"No"}))
                .await,
            403,
            "Current employee session required",
        );
    }

    // A member sets its own focus, with no request body at all when it clears nothing.
    let focus = office
        .send(
            ROBIN,
            "PUT",
            "/api/board/agents/employee-robin",
            json!({"focus":"The parser"}),
        )
        .await;
    assert_eq!(focus.status, 200, "{}", focus.json);
    refused(
        &office
            .send(
                ROBIN,
                "PUT",
                "/api/board/agents/employee-casey",
                json!({"focus":"Not mine"}),
            )
            .await,
        403,
        "A member sets only its own focus",
    );

    assert_eq!(
        authors(&office),
        [
            (
                "board-decision-add".into(),
                "employee-lee".into(),
                LEE.into()
            ),
            (
                "board-agent-update".into(),
                "employee-robin".into(),
                ROBIN.into()
            ),
        ]
    );
    assert_eq!(office.board()["rev"], 9);
    office.running.stop().await;
}

#[tokio::test]
async fn a_grant_the_owner_withdraws_ends_with_the_next_request() {
    let office = Office::start(&[]).await;
    let planned = json!({"title":"Planned","status":"todo"});
    assert_eq!(
        office
            .send(CASEY, "POST", ISSUES, planned.clone())
            .await
            .status,
        200
    );
    let mut company: Value =
        serde_json::from_slice(&fs::read(office.data.0.join("company.json")).unwrap()).unwrap();
    company["employees"][0]["permissions"] = json!({"manageBoard":false});
    office.data.write("company.json", company.clone());
    refused(
        &office
            .send(
                CASEY,
                "POST",
                "/api/board/milestones",
                json!({"title":"M2","due":"2026-12-18"}),
            )
            .await,
        403,
        "Board management permission required to add a milestone",
    );
    // An employee moved to another terminal leaves the old one with nothing.
    company["employees"][0]["sessionId"] = json!("session-new");
    office.data.write("company.json", company);
    refused(
        &office
            .send(CASEY, "POST", ISSUES, json!({"title":"Old"}))
            .await,
        403,
        "Current employee session required",
    );
    // A terminal that was closed is no agent any more.
    office.data.write("state.json", json!({"sessions": {}}));
    let closed = office
        .send(ROBIN, "POST", ISSUES, json!({"title":"Gone"}))
        .await;
    denied(&closed, 403, "FORBIDDEN", "Only the owner may do this");
    assert_eq!(office.board()["rev"], 8);
    office.running.stop().await;
}

#[tokio::test]
async fn people_and_services_are_turned_away_as_the_console_turned_them_away() {
    let office = Office::start(&[]).await;
    let running = &office.running;
    let origin = format!("http://{}", running.authority);
    let body = json!({"title":"No"}).to_string();
    let before = fs::read(office.data.0.join("board.json")).unwrap();

    // An invited person's login reaches the channels only.
    let guest = running.login("limited", PASSWORD).await.cookie();
    let cookie = ("cookie", guest.as_str());
    let here = ("origin", origin.as_str());
    let limited = "This login has limited channel access";
    for path in [
        ISSUES,
        IDENTITY,
        "/api/board/waiting",
        "/api/board/decisions/d-open",
    ] {
        let reply = running.call("GET", path, "", &[cookie]).await;
        denied(&reply, 403, "FORBIDDEN", limited);
    }
    let reply = running
        .call("POST", ISSUES, &body, &[cookie, here, JSON])
        .await;
    denied(&reply, 403, "FORBIDDEN", limited);
    let reply = running.call("POST", ISSUES, &body, &[cookie, JSON]).await;
    denied(
        &reply,
        403,
        "FORBIDDEN",
        "Requests must come from this console",
    );
    let reply = running
        .call("GET", ISSUES, "", &[cookie, (AGENT, ROBIN)])
        .await;
    denied(
        &reply,
        403,
        "FORBIDDEN",
        "A human login cannot act as an agent or service",
    );

    // A named service reads no Board and changes none.
    let service = ("x-reverie-service-token", TOKEN);
    let reply = running.call("POST", ISSUES, &body, &[service, JSON]).await;
    denied(
        &reply,
        403,
        "FORBIDDEN",
        "Only the verified owner or a permitted employee may update the board",
    );
    let reply = running
        .call("POST", ISSUES, &body, &[service, (AGENT, ROBIN), JSON])
        .await;
    assert_eq!(reply.status, 403, "{}", reply.json);
    let reply = running.call("GET", ISSUES, "", &[service]).await;
    assert_eq!(reply.status, 403, "{}", reply.json);

    // The owner changes the Board from this console only.
    let owner = running.login("owner", PASSWORD).await.cookie();
    let cookie = ("cookie", owner.as_str());
    let reply = running.call("POST", ISSUES, &body, &[cookie, JSON]).await;
    denied(
        &reply,
        403,
        "FORBIDDEN",
        "Owner requests must come from this console",
    );
    assert_eq!(fs::read(office.data.0.join("board.json")).unwrap(), before);
    assert!(office.audits().is_empty());
    let reply = running
        .call("POST", ISSUES, &body, &[cookie, here, JSON])
        .await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    office.running.stop().await;
}

/// The console keeps one revision of the file and asks it, before each use, whether the file
/// is still the Board. That question is how it hears of a change this Office saved.
#[tokio::test]
async fn a_change_saved_here_is_seen_by_the_console_and_its_next_change_is_kept() {
    let office = Office::start(&[]).await;
    let file = office.data.0.join("board.json");
    let console = Revision::load(&file).unwrap().revision;
    assert!(console.current().unwrap());

    // A read, and a change this Office refused, leave the console's revision the Board.
    assert_eq!(office.get(ROBIN, ISSUES).await.status, 200);
    let refused = office
        .send(
            ROBIN,
            "POST",
            "/api/board/milestones",
            json!({"title":"M1","due":"2026-12-18"}),
        )
        .await;
    assert_eq!(refused.status, 403);
    assert!(console.current().unwrap());

    let filed = office
        .send(ROBIN, "POST", ISSUES, json!({"title":"From a laptop"}))
        .await;
    assert_eq!(filed.status, 200, "{}", filed.json);
    assert!(!console.current().unwrap());

    // The console loads the new Board, changes it, and publishes revision 9 over exactly it.
    let loaded = Revision::load(&file).unwrap();
    let mut board: Value = serde_json::from_str(&loaded.view.unwrap()).unwrap();
    assert_eq!(board["rev"], 8);
    board["rev"] = json!(9);
    board["wins"] = json!([{"id":"w-console","at":1,"who":"owner","text":"Console win"}]);
    let draft = reverie_contracts::board_state::Draft::parse(board.to_string()).unwrap();
    let console = loaded.revision.publish(&draft).unwrap();

    // This Office answers from the console's Board at once, and refuses the stale revision.
    let stale = office
        .send(ROBIN, "POST", ISSUES, json!({"title":"Late","ifRev":8}))
        .await;
    assert_eq!(stale.status, 409, "{}", stale.json);
    assert_eq!(
        stale.json["error"],
        "The board changed (rev 9, you sent 8); reload and try again"
    );
    assert!(console.current().unwrap());
    let next = office
        .send(ROBIN, "POST", ISSUES, json!({"title":"On top","ifRev":9}))
        .await;
    assert_eq!(next.status, 200, "{}", next.json);
    assert!(!console.current().unwrap());
    let saved = office.board();
    assert_eq!(saved["rev"], 10);
    assert_eq!(saved["wins"][0]["text"], "Console win");
    let titles: Vec<&str> = saved["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|issue| issue["title"].as_str())
        .collect();
    assert!(titles.contains(&"From a laptop") && titles.contains(&"On top"));
    office.running.stop().await;
}

#[tokio::test]
async fn an_office_of_laptops_takes_no_bare_session_name_on_the_board() {
    let office = Office::start(&[("REVERIE_RUNTIME_BACKEND", "boxed-docker-v1")]).await;
    let running = &office.running;
    for (method, path) in [("GET", ISSUES), ("GET", IDENTITY), ("POST", ISSUES)] {
        let headers = [(AGENT, CASEY), JSON];
        let raw = running.raw(method, path, b"{}", &headers).await;
        assert_eq!(raw.status, 403, "{method} {path}");
        assert_eq!(&raw.body[..], b"Docker worker identity required");
    }
    let forged = [("x-reverie-worker-identity", "synthetic"), (AGENT, CASEY)];
    let raw = running.raw("GET", ISSUES, b"", &forged).await;
    assert_eq!(raw.status, 403);
    assert_eq!(&raw.body[..], b"Docker worker identity refused");
    let owner = running.login("owner", PASSWORD).await.cookie();
    let reply = running
        .call("GET", ISSUES, "", &[("cookie", owner.as_str())])
        .await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    assert_eq!(office.board()["rev"], 7);
    office.running.stop().await;
}
