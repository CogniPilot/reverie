use super::*;
use crate::chat_database::office_rooms::{
    ConsoleMoment, ConsoleWindow, console_room, console_rooms,
};

mod history;

const ALPHA: &str = "0000002d-0035-4000-8000-000000000047";
const BRAVO: &str = "00000038-0043-4000-8000-000000000060";

fn opened(limit: f64) -> ConsoleWindow {
    ConsoleWindow {
        since: None,
        limit: Some(limit),
    }
}

fn view(fixture: &Fixture, id: &str, window: ConsoleWindow) -> Json {
    let view = console_room(&fixture.0, id, window, at(None))
        .unwrap()
        .unwrap();
    serde_json::from_str(view.get()).unwrap()
}

fn listed(fixture: &Fixture) -> Vec<Json> {
    console_rooms(&fixture.0, at(None))
        .unwrap()
        .rooms
        .iter()
        .map(|room| serde_json::from_str(room.get()).unwrap())
        .collect()
}

fn said(store: &Store, room: &str, id: &str, at: f64, text: &str) {
    let from = json!({"kind":"agent","sessionId":ALPHA,"name":"alpha"});
    message(store, room, id, at, json!({"text":text,"from":from}));
}

fn counts(view: &Json) -> [u64; 2] {
    [
        view["unread"].as_u64().unwrap(),
        view["mentions"].as_u64().unwrap(),
    ]
}

fn ids(messages: &Json) -> Vec<&str> {
    messages
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect()
}

#[test]
fn a_room_view_carries_the_settings_seats_message_tail_and_counts_of_the_console() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(
        &store,
        "plans",
        json!({
            "name":"Plans","createdAt":100,"topic":"Next week","workspace":"Lab","position":2,
            "wake":"mentions","visibility":"public","userReadAt":10,
            "members":[
                {"sessionId":ALPHA,"role":"coordinator","goal":"lead","lastName":" Alpha\u{200b} One ","notify":"mentions"},
                {"sessionId":BRAVO,"role":"agent","goal":""},
            ],
        }),
    );
    said(&store, "plans", "first", 10., "before the cursor");
    message(
        &store,
        "plans",
        "second",
        20.,
        json!({
            "text":"kept","phoneWakes":[ALPHA],
            "from":{"kind":"agent","sessionId":BRAVO,"name":"bravo","employeeId":"e-bravo"},
            "attachments":[{"id":"f1","name":"a.txt","path":"/files/f1-a.txt"}],
        }),
    );
    message(
        &store,
        "plans",
        "third",
        30.,
        json!({
            "text":"gone",
            "from":{"kind":"agent","sessionId":ALPHA,"name":"alpha"},
            "deleted":{"at":31,"by":"Owner","attachments":[{"id":"f2","path":"/files/f2"}]},
        }),
    );
    assert_eq!(
        view(&fixture, "plans", opened(200.)),
        json!({
            "id":"plans","name":"Plans","createdAt":100,"coordinatorId":ALPHA,
            "members":[
                {"sessionId":ALPHA,"role":"coordinator","goal":"lead","lastName":" Alpha\u{200b} One ",
                 "notify":"mentions","name":"Alpha One","alertMode":ring(),"hue":46},
                {"sessionId":BRAVO,"role":"agent","goal":"","name":"00000038","alertMode":ring(),"hue":15},
            ],
            "messages":[
                {"roomId":"plans","id":"first","at":10,"text":"before the cursor","to":"all",
                 "from":{"kind":"agent","sessionId":ALPHA,"name":"alpha"}},
                {"roomId":"plans","id":"second","at":20,"text":"kept","to":"all",
                 "from":{"kind":"agent","sessionId":BRAVO,"name":"bravo","employeeId":"e-bravo"},
                 "attachments":[{"id":"f1","name":"a.txt","path":"/files/f1-a.txt"}]},
                {"roomId":"plans","id":"third","at":30,"text":"gone","to":"all",
                 "from":{"kind":"agent","sessionId":ALPHA,"name":"alpha"},
                 "deleted":{"at":31,"by":"Owner"}},
            ],
            "messageCount":3,"lastMessageAt":30,
            "workspace":"Lab","topic":"Next week","wake":"mentions","visibility":"public",
            "position":2,"userReadAt":10,"unread":1,"mentions":0,
        })
    );
    assert!(
        console_room(&fixture.0, "missing", opened(200.), at(None))
            .unwrap()
            .is_none()
    );
}

#[test]
fn the_message_tail_follows_since_and_limit_as_the_console_window_does() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "plans", json!({}));
    for at in 1..=5 {
        said(&store, "plans", &format!("m{at}"), f64::from(at), "line");
    }
    let tail = |since, limit| {
        let window = ConsoleWindow { since, limit };
        let view = view(&fixture, "plans", window);
        assert_eq!(view["messageCount"], 5);
        assert_eq!(view["lastMessageAt"], 5);
        ids(&view["messages"])
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(tail(None, Some(2.)), ["m4", "m5"]);
    assert_eq!(tail(Some(3.), Some(200.)), ["m4", "m5"]);
    assert_eq!(tail(Some(1.), Some(2.)), ["m4", "m5"]);
    assert_eq!(tail(None, None), ["m1", "m2", "m3", "m4", "m5"]);
    assert!(tail(None, Some(0.)).is_empty());
    assert!(tail(Some(5.), Some(200.)).is_empty());
}

#[test]
fn unread_counts_what_others_wrote_after_the_cursor_and_mentions_what_names_the_owner() {
    let fixture = Fixture::new();
    fixture.document("company.json", json!({"settings":[{"ownerName":"Pat"}]}));
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "plain", json!({}));
    said(&store, "plain", "p1", 1., "plain one");
    said(&store, "plain", "p2", 2., "plain two");
    said(&store, "plain", "p3", 3., "@Pat this one is for you");
    assert_eq!(counts(&view(&fixture, "plain", opened(1.))), [3, 1]);

    room(&store, "named", json!({}));
    let naming = [
        "@user please look",
        "ping @OWNER",
        "thanks @pat.",
        "@everyone standup",
    ];
    for (at, text) in naming.iter().enumerate() {
        said(&store, "named", &format!("n{at}"), at as f64 + 1., text);
    }
    assert_eq!(counts(&view(&fixture, "named", opened(1.))), [4, 4]);

    room(&store, "quiet", json!({}));
    let quiet = [
        "mail pat@user.io",
        "ask @users",
        "@patrick is away",
        "@allies",
        "email me@here.com",
        "no names at all",
        "heads up @all",
        "@here now",
    ];
    for (at, text) in quiet.iter().enumerate() {
        said(&store, "quiet", &format!("q{at}"), at as f64 + 1., text);
    }
    assert_eq!(counts(&view(&fixture, "quiet", opened(1.))), [8, 0]);
}

#[test]
fn unread_skips_the_owner_system_lines_and_tombstones_and_counts_addressed_messages() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "plans", json!({"userReadAt":5}));
    let agent = json!({"kind":"agent","sessionId":ALPHA,"name":"alpha"});
    said(&store, "plans", "read", 5., "@user already read");
    message(&store, "plans", "mine", 6., json!({"text":"from me"}));
    message(
        &store,
        "plans",
        "system",
        7.,
        json!({"text":"@user joined","from":{"kind":"system","name":"system"}}),
    );
    message(
        &store,
        "plans",
        "deleted",
        8.,
        json!({"text":"@user gone","from":agent,"deleted":{"at":9}}),
    );
    message(
        &store,
        "plans",
        "addressed",
        10.,
        json!({"text":"kept from before","from":agent,"to":["user"]}),
    );
    message(
        &store,
        "plans",
        "aside",
        11.,
        json!({"text":"@user not room-wide","from":agent,"to":[BRAVO]}),
    );
    message(
        &store,
        "plans",
        "guest",
        12.,
        json!({"text":"hello","from":{"kind":"human","name":"Guest","humanId":"p-1"}}),
    );
    assert_eq!(counts(&view(&fixture, "plans", opened(1.))), [3, 1]);
}

#[test]
fn the_owners_conversation_counts_every_message_and_one_between_agents_counts_nothing() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(
        &store,
        "mine",
        json!({"name":"","kind":"dm","dm":["user",ALPHA],"members":[{"sessionId":ALPHA}]}),
    );
    room(
        &store,
        "theirs",
        json!({"name":"","kind":"dm","dm":[ALPHA,BRAVO],
            "members":[{"sessionId":ALPHA},{"sessionId":BRAVO}]}),
    );
    said(&store, "mine", "psst", 1., "psst");
    said(&store, "theirs", "chatter", 1., "private chatter @user");
    let mine = view(&fixture, "mine", opened(200.));
    assert_eq!(counts(&mine), [1, 1]);
    assert_eq!(mine["dm"], json!(["user", ALPHA]));
    assert_eq!(mine["kind"], "dm");
    assert_eq!(mine["canClearHistory"], true);
    assert_eq!(mine["historyAfter"], -1);
    assert_eq!(mine["historyViewerId"], "owner");
    let theirs = view(&fixture, "theirs", opened(200.));
    assert_eq!(counts(&theirs), [0, 0]);
    assert_eq!(ids(&theirs["messages"]), ["chatter"]);
    for field in ["canClearHistory", "historyAfter", "historyViewerId"] {
        assert!(theirs.get(field).is_none());
    }
}

#[test]
fn a_cleared_conversation_shows_and_counts_only_what_came_after_the_cutoff() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(
        &store,
        "mine",
        json!({"name":"","kind":"dm","dm":["user",ALPHA],"members":[{"sessionId":ALPHA}],
            "ownerHistoryAfter":{"owner":20,"p-1":-1}}),
    );
    for at in [10., 20., 30., 40.] {
        said(&store, "mine", &format!("m{at}"), at, "line");
    }
    let cleared = view(&fixture, "mine", opened(200.));
    assert_eq!(ids(&cleared["messages"]), ["m30", "m40"]);
    assert_eq!(cleared["messageCount"], 2);
    assert_eq!(cleared["historyAfter"], 20);
    assert_eq!(counts(&cleared), [2, 2]);
    // A caller's `since` never reaches behind the cutoff, and can ask for less.
    let window = |since| ConsoleWindow {
        since: Some(since),
        limit: Some(200.),
    };
    assert_eq!(
        ids(&view(&fixture, "mine", window(0.))["messages"]),
        ["m30", "m40"]
    );
    assert_eq!(
        ids(&view(&fixture, "mine", window(30.))["messages"]),
        ["m40"]
    );
    store
        .db
        .execute(
            "UPDATE rooms SET data = json_set(data, '$.ownerHistoryAfter.owner', 40) WHERE id = 'mine'",
            [],
        )
        .unwrap();
    let empty = view(&fixture, "mine", opened(200.));
    assert_eq!(empty["messages"], json!([]));
    assert_eq!(empty["messageCount"], 0);
    assert!(empty.get("lastMessageAt").is_none());
    assert_eq!(counts(&empty), [0, 0]);
    assert_eq!(listed(&fixture)[0]["lastMessage"], Json::Null);
}

#[test]
fn the_room_list_carries_each_newest_message_and_the_owners_names() {
    let fixture = Fixture::new();
    fixture.document(
        "company.json",
        json!({"settings":[{"ownerName":"  Pat  "}]}),
    );
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "later", json!({"name":"Later","createdAt":200}));
    room(
        &store,
        "plans",
        json!({"name":"Plans","createdAt":100,"workspace":"Reverie","category":"Build"}),
    );
    room(
        &store,
        "kept",
        json!({"name":"Kept","createdAt":300,"archivedAt":42}),
    );
    room(
        &store,
        "foreign",
        json!({"name":"Foreign","createdAt":50,"owner":"another"}),
    );
    said(&store, "plans", "older", 1., "older");
    said(&store, "plans", "newest", 2., "@pat newest");
    let directory = console_rooms(&fixture.0, at(None)).unwrap();
    assert_eq!(
        directory
            .owner_names
            .iter()
            .map(|name| name.get())
            .collect::<Vec<_>>(),
        [r#""Pat""#]
    );
    let rooms = listed(&fixture);
    let names: Vec<_> = rooms.iter().map(|room| &room["name"]).collect();
    assert_eq!(names, ["Plans", "Later", "Kept"]);
    let plans = &rooms[0];
    assert!(plans.get("messages").is_none());
    assert_eq!(plans["lastMessage"]["id"], "newest");
    assert_eq!(plans["messageCount"], 2);
    assert_eq!(plans["lastMessageAt"], 2);
    assert_eq!(counts(plans), [2, 1]);
    assert_eq!(
        [&plans["workspace"], &plans["category"]],
        ["Reverie", "Build"]
    );
    assert_eq!(rooms[1]["lastMessage"], Json::Null);
    assert_eq!(rooms[2]["archivedAt"], 42);
    assert!(
        console_room(&fixture.0, "foreign", opened(1.), at(None))
            .unwrap()
            .is_none()
    );
}

#[test]
fn room_reads_find_nothing_before_the_first_chat_database() {
    let fixture = Fixture::new();
    assert!(
        console_rooms(&fixture.0, at(None))
            .unwrap()
            .rooms
            .is_empty()
    );
    assert!(
        console_room(&fixture.0, "plans", opened(1.), at(None))
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_seat_shows_the_name_mode_and_liveness_of_its_registered_session() {
    let fixture = Fixture::new();
    fixture.document(
        "mux-sessions.json",
        json!([
            {"sessionId":ALPHA,"muxName":"reverie-a","pid":11,"name":" Tab\u{200b} Alpha ","mode":"claude"},
            {"sessionId":BRAVO,"muxName":"reverie-b","pid":12,"mode":"codex"},
            {"sessionId":"foreign","muxName":"reverie-c","pid":13,"name":"Other","owner":"another"},
        ]),
    );
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(
        &store,
        "plans",
        json!({"members":[
            {"sessionId":ALPHA,"lastName":"Kept"},
            {"sessionId":BRAVO,"lastName":"Bravo Kept"},
            {"sessionId":"foreign","lastName":"Seat"},
            {"sessionId":"departed"},
        ]}),
    );
    let seats = |panes: Option<&str>| {
        let view = console_room(&fixture.0, "plans", opened(1.), at(panes))
            .unwrap()
            .unwrap();
        let mut view: Json = serde_json::from_str(view.get()).unwrap();
        view["members"].take()
    };
    // A live pane under the registered process, and a dead one.
    assert_eq!(
        seats(Some("0 11 reverie-a\n1 12 reverie-b\n0 13 reverie-c")),
        json!([
            {"sessionId":ALPHA,"lastName":"Kept","name":"Tab Alpha","mode":"claude","alertMode":ring(),"alive":true,"hue":46},
            {"sessionId":BRAVO,"lastName":"Bravo Kept","name":"reverie-b","mode":"codex","alertMode":ring(),"alive":false,"hue":15},
            // Another console owner's session and one the registry does not hold are not this Office's to describe.
            {"sessionId":"foreign","lastName":"Seat","name":"Seat","alertMode":ring(),"hue":accent("foreign")},
            {"sessionId":"departed","name":"departed","alertMode":ring(),"hue":accent("departed")},
        ])
    );
    // Another process in the pane, or no pane at all, is not the registered session.
    let replaced = seats(Some("0 99 reverie-a"));
    assert_eq!(
        [&replaced[0]["alive"], &replaced[1]["alive"]],
        [false, false]
    );
    // Without a pane listing, or with one that names the pane twice, liveness is left unsaid.
    for panes in [None, Some("0 11 reverie-a\n0 11 reverie-a")] {
        let unknown = seats(panes);
        assert!(unknown[0].get("alive").is_none());
        assert_eq!(
            [&unknown[0]["name"], &unknown[0]["mode"]],
            ["Tab Alpha", "claude"]
        );
    }
    let listed = console_rooms(&fixture.0, at(Some("0 11 reverie-a"))).unwrap();
    let listed: Json = serde_json::from_str(listed.rooms[0].get()).unwrap();
    assert_eq!(listed["members"][0]["alive"], true);
}

fn accent(session: &str) -> u16 {
    reverie_core::chat_room::accent_hue(&session.encode_utf16().collect::<Vec<_>>())
}

const NOW: f64 = 1_000.;

fn at(panes: Option<&str>) -> ConsoleMoment<'_> {
    ConsoleMoment { now: NOW, panes }
}

/// The phone mode of a session that is no employee's.
fn ring() -> Json {
    json!({"source":"default","mode":"ring"})
}

#[test]
fn a_seat_shows_the_pronouns_and_phone_mode_of_the_one_employee_its_session_is() {
    let fixture = Fixture::new();
    fixture.document(
        "company.json",
        json!({"employees":[
            {"id":"e-alpha","sessionId":ALPHA,"name":"Alpha","pronouns":"she/her"},
            {"id":"e-bravo","sessionId":BRAVO,"name":"Bravo","pronouns":""},
            {"id":"e-carol","sessionId":"carol","name":"Carol"},
            {"id":"e-twin-1","sessionId":"twin","name":"Twin","pronouns":"he/him"},
            {"id":"e-twin-2","sessionId":"twin","name":"Twin"},
            {"id":"e-other","sessionId":"foreign","owner":"another","pronouns":"they/them"},
            {"id":"e-idle","name":"Idle"},
        ]}),
    );
    fixture.document(
        "employee-alert-modes.json",
        json!({"e-alpha":{"mode":"silent","until":5_000,"since":500}}),
    );
    fixture.document(
        "employee-alert-preferences.json",
        json!({"schema":1,"employees":{"e-bravo":{"mode":"ring","at":10}}}),
    );
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    let seats = [ALPHA, BRAVO, "carol", "twin", "foreign", "loose"]
        .map(|session| json!({"sessionId":session}));
    room(&store, "plans", json!({"members":seats}));
    let members = view(&fixture, "plans", opened(1.))["members"].take();
    let shown: Vec<_> = members
        .as_array()
        .unwrap()
        .iter()
        .map(|member| [&member["alertMode"], &member["pronouns"]])
        .collect();
    let vibrate = json!({"source":"default","mode":"vibrate"});
    let none = Json::Null;
    assert_eq!(
        shown,
        [
            // A timed choice names when it ends and what follows it.
            [
                &json!({"source":"lease","mode":"silent","until":5_000,"then":"vibrate"}),
                &json!("she/her")
            ],
            [&json!({"source":"preference","mode":"ring"}), &none],
            [&vibrate, &none],
            // Two records claim the session, and another console owner's record is
            // not this Office's: neither binds an employee.
            [&ring(), &none],
            [&ring(), &none],
            [&ring(), &none],
        ]
    );
    assert!(members[1].get("pronouns").is_none());
}

#[test]
fn a_seat_shows_its_employees_cards_in_progress_the_soonest_end_first() {
    let fixture = Fixture::new();
    fixture.document(
        "company.json",
        json!({"employees":[
            {"id":"e-alpha","sessionId":ALPHA,"name":"Alpha"},
            {"id":"e-bravo","sessionId":BRAVO,"name":"Bravo"},
        ]}),
    );
    let card = |id: &str, owner: &str, status: &str, fields: Json| {
        let mut card =
            json!({"id":id,"owner":owner,"status":status,"title":id,"createdAt":1,"updatedAt":2});
        card.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        card
    };
    fixture.document(
        "board.json",
        json!({"version":1,"rev":2,"issues":[
            card("i-open", "e-alpha", "doing", json!({})),
            card("i-late", "e-alpha", "doing", json!({"end":30})),
            card("i-b", "e-alpha", "doing", json!({"end":10})),
            card("i-a", "e-alpha", "doing", json!({"end":10,"title":"t".repeat(121)})),
            card("i-open-2", "e-alpha", "doing", json!({})),
            card("i-queued", "e-alpha", "todo", json!({})),
            card("i-done", "e-bravo", "done", json!({})),
            card("i-other", "e-nobody", "doing", json!({})),
        ],"milestones":[],"wins":[],"blockers":[],"decisions":[],"agents":{},"marks":[],"plans":{}}),
    );
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    let seats = json!([{"sessionId":ALPHA},{"sessionId":BRAVO}]);
    room(&store, "plans", json!({"members":seats}));
    room(&store, "kept", json!({"members":seats,"archivedAt":5}));
    let members = view(&fixture, "plans", opened(1.))["members"].take();
    assert_eq!(
        members[0]["focus"],
        json!([
            {"id":"i-a","title":format!("{}…", "t".repeat(119)),"end":10},
            {"id":"i-b","title":"i-b","end":10},
            {"id":"i-late","title":"i-late","end":30},
        ])
    );
    assert_eq!(members[0]["focusMore"], 2);
    // An employee with nothing in progress, and every seat of an archived room, shows no cards.
    assert!(members[1].get("focus").is_none());
    assert!(members[1].get("focusMore").is_none());
    let archived = view(&fixture, "kept", opened(1.))["members"].take();
    assert!(archived[0].get("focus").is_none());
}
