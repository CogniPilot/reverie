//! The owner's changes, as the console's routes make them.
use super::super::{Limits, PermissionChange};
use super::*;

const BODY: &str = r#"{"name":"Beta","icon":"B","role":"Test writer","persona":"Writes small, focused tests.","expertise":["testing"],"kind":"implementer","defaults":{"mode":"claude","effort":"medium"}}"#;
const HIRES: &str = concat!(
    r#"{"version":2,"templates":[{"name":"Alpha","icon":"A","role":"R","persona":"P","expertise":[],"#,
    r#""kind":"expert","defaults":{"mode":"claude"},"rooms":[],"id":"alpha","createdAt":1,"updatedAt":2}],"#,
    r#""settings":{"maxActive":7,"hireDelegates":["s-legacy","s-other"],"hireEmployeeDelegates":["e-old"]},"hires":["#,
    r#"{"id":"h1","templateId":"alpha","sessionId":"live","employeeId":"e1","by":"owner","reason":"r","hiredAt":5,"status":"active","startup":{"phase":"legacy"}},"#,
    r#"{"id":"h2","templateId":"alpha","sessionId":"gone","employeeId":"e2","by":"owner","reason":"r","hiredAt":6,"status":"active","startup":{"phase":"legacy"}},"#,
    r#"{"id":"h3","templateId":"alpha","sessionId":"live","employeeId":"e3","by":"owner","reason":"r","hiredAt":7,"status":"retired","startup":{"phase":"legacy"}},"#,
    r#"{"id":"h4","templateId":"alpha","sessionId":"live","employeeId":"e4","owner":"someone","by":"owner","reason":"r","hiredAt":8,"status":"active","startup":{"phase":"legacy"}},"#,
    r#"{"id":"h5","templateId":"other","sessionId":"live","employeeId":"e5","by":"owner","reason":"r","hiredAt":9,"status":"retired","startup":{"phase":"legacy"}}"#,
    r#"]}"#
);

fn any_room(_: &[u16]) -> Result<bool, Refusal> {
    Ok(true)
}

fn message<T>(outcome: Result<T, Refusal>) -> (u16, String) {
    let refusal = outcome.err().expect("a refusal");
    (refusal.status, refusal.message)
}

#[test]
fn a_template_is_created_then_changed_with_its_first_time_kept() {
    let mut state = State::empty(Modes::shipped());
    let created = state
        .put_template("gamma", Some(&json(BODY)), 1000.0, any_room)
        .unwrap();
    assert!(created.created);
    // The saved template leads with its id, as the console builds it.
    assert_eq!(
        compact(&created.expert),
        concat!(
            r#"{"id":"gamma","name":"Beta","icon":"B","role":"Test writer","persona":"Writes small, focused tests.","#,
            r#""expertise":["testing"],"kind":"implementer","defaults":{"mode":"claude","effort":"medium"},"rooms":[],"#,
            r#""createdAt":1000,"updatedAt":1000}"#
        )
    );
    // sha256 of the persona, never the persona.
    assert_eq!(
        created.persona_sha256,
        "b69d4453d4635fb51a35bd63a62b648a7a3858a6d4b444f4f3ecd40e85e92fd8"
    );
    let body = BODY.replace("Test writer", "Lead test writer");
    let changed = state
        .put_template("gamma", Some(&json(&body)), 2000.0, any_room)
        .unwrap();
    assert!(!changed.created);
    assert_eq!(state.templates().len(), 1);
    assert_eq!(state.template("gamma"), Some(&changed.expert));
    let text = compact(&changed.expert);
    assert!(text.contains(r#""role":"Lead test writer""#));
    assert!(text.ends_with(r#""createdAt":1000,"updatedAt":2000}"#));
    assert!(state.accepted());
}

#[test]
fn a_template_names_only_rooms_that_exist_and_at_most_a_hundred_are_kept() {
    let mut state = State::empty(Modes::shipped());
    let rooms = BODY.replace(r#""kind""#, r#""rooms":[" known ","gone\n\tnow"],"kind""#);
    let asked = std::cell::RefCell::new(Vec::new());
    let outcome = state.put_template("gamma", Some(&json(&rooms)), 1.0, |room| {
        asked.borrow_mut().push(String::from_utf16_lossy(room));
        Ok(room == "known".encode_utf16().collect::<Vec<_>>())
    });
    assert_eq!(
        message(outcome),
        (400, r#"rooms: no room with id "gone now""#.into())
    );
    assert_eq!(*asked.borrow(), ["known", "gone\n\tnow"]);
    // The body is refused before any room is looked up.
    let invalid = rooms.replace("Beta", "");
    let outcome = state.put_template("gamma", Some(&json(&invalid)), 1.0, |_| {
        panic!("a refused body reached the room check")
    });
    assert_eq!(
        message(outcome).1,
        "name: Too small: expected string to have >=1 characters"
    );
    let unavailable = state.put_template("gamma", Some(&json(&rooms)), 1.0, |_| {
        Err(Refusal::new(503, "rooms are unavailable"))
    });
    assert_eq!(message(unavailable), (503, "rooms are unavailable".into()));
    assert!(state.templates().is_empty());

    for index in 0..100 {
        let id = format!("t{index}");
        state
            .put_template(&id, Some(&json(BODY)), 1.0, any_room)
            .unwrap();
    }
    let full = state.put_template("one-more", Some(&json(BODY)), 1.0, any_room);
    assert_eq!(message(full), (409, "At most 100 expert templates".into()));
    assert!(
        state
            .put_template("t7", Some(&json(BODY)), 2.0, any_room)
            .is_ok()
    );
    assert_eq!(state.templates().len(), 100);
}

#[test]
fn a_template_with_an_active_hire_stays_until_the_hire_is_retired() {
    let mut state = state(HIRES);
    assert_eq!(
        message(state.remove_template("nobody")),
        (404, "No such expert template".into())
    );
    assert_eq!(
        message(state.remove_template("alpha")),
        (409, "Retire the active hires of this template first".into())
    );
    assert_eq!(state.templates().len(), 1);
    let retired = HIRES.replace(r#""status":"active""#, r#""status":"retired""#);
    let mut state = super::state(&retired);
    state.remove_template("alpha").unwrap();
    assert!(state.templates().is_empty());
    assert_eq!(state.hires().len(), 5);
}

#[test]
fn the_list_shows_the_owner_its_own_hires_and_the_caps() {
    let state = state(HIRES);
    let live = |session: &[u16]| session == "live".encode_utf16().collect::<Vec<_>>();
    let Value::Object(list) = state.listing(86_400_006.0, live) else {
        panic!("the list is an object");
    };
    let keys: Vec<String> = list
        .entries()
        .iter()
        .map(|(key, _)| String::from_utf16_lossy(key))
        .collect();
    assert_eq!(
        keys,
        ["experts", "hires", "settings", "storageUncertain", "limits"]
    );
    assert_eq!(
        list.get("experts"),
        Some(&Value::Array(state.templates().to_vec()))
    );
    assert_eq!(list.get("settings"), Some(state.settings()));
    assert_eq!(list.get("storageUncertain"), Some(&Value::Bool(false)));
    // A hire another owner made is not shown, but it counts against the caps.
    assert_eq!(
        compact(list.get("limits").unwrap()),
        r#"{"hiresLast24h":3,"maxHiresPerDay":2,"active":3,"maxActive":7}"#
    );
    let Some(Value::Array(hires)) = list.get("hires") else {
        panic!("the hires are a list");
    };
    let shown: Vec<String> = hires.iter().map(compact).collect();
    assert_eq!(shown.len(), 4);
    assert!(shown[0].ends_with(r#""startup":{"phase":"legacy"},"sessionLive":true}"#));
    assert!(shown[1].ends_with(r#""startup":{"phase":"legacy"},"sessionLive":false}"#));
    // A retired hire says nothing about its session.
    assert!(shown[2].ends_with(r#""status":"retired","startup":{"phase":"legacy"}}"#));
    assert!(shown[3].contains(r#""id":"h5""#));

    let detail = compact(&state.detail("alpha").unwrap());
    assert!(detail.starts_with(r#"{"expert":{"name":"Alpha","#));
    for (id, listed) in [
        ("h1", true),
        ("h2", true),
        ("h3", true),
        ("h4", false),
        ("h5", false),
    ] {
        assert_eq!(detail.contains(&format!(r#""id":"{id}""#)), listed, "{id}");
    }
    assert!(!detail.contains("sessionLive"));
    assert!(state.detail("nobody").is_none());
}

#[test]
fn settings_refuse_text_that_looks_like_a_credential() {
    let token = format!("ghp_{}", "A1".repeat(10));
    let body = json(&format!(r#"{{"hireDelegates":["ok","{token}"]}}"#));
    assert_eq!(
        message(Settings::from_owner(Some(&body)).map(|_| ())),
        (400, "hireDelegates[1]: looks like a credential".into())
    );
    let mut state = state(HIRES);
    let settings =
        Settings::from_owner(Some(&json(r#"{"maxActive":9,"noticeRoomId":" room "}"#))).unwrap();
    let saved = state.replace_settings(&settings);
    assert_eq!(&saved, state.settings());
    assert_eq!(
        compact(&saved),
        concat!(
            r#"{"hireDelegates":[],"hireEmployeeDelegates":[],"maxHiresPerDay":2,"maxActive":9,"#,
            r#""noticeRoomId":"room","requireBudgetStopForDelegates":false,"budgetStopGraceMinutes":10}"#
        )
    );
}

#[test]
fn hiring_limits_change_only_from_the_caps_the_caller_read() {
    let mut state = state(HIRES);
    let body = r#"{"limits":{"maxActive":8,"maxHiresPerDay":4},"expected":{"maxHiresPerDay":2,"maxActive":7}}"#;
    let selected = Limits::parse(Some(&json(body))).unwrap();
    assert_eq!(
        compact(&selected.detail()),
        r#"{"maxHiresPerDay":4,"maxActive":8}"#
    );
    let settings = state.change_limits(&selected).unwrap();
    assert_eq!(
        compact(&settings),
        concat!(
            r#"{"hireDelegates":["s-legacy","s-other"],"hireEmployeeDelegates":["e-old"],"maxHiresPerDay":4,"#,
            r#""maxActive":8,"requireBudgetStopForDelegates":false,"budgetStopGraceMinutes":10}"#
        )
    );
    assert_eq!(
        message(state.change_limits(&selected)),
        (409, "Hiring limits changed; refresh before saving".into())
    );
    // zod's first message, with no field name, as the console's body parser reports it.
    for (body, refusal) in [
        ("{}", "Invalid input: expected object, received undefined"),
        ("null", "Invalid input: expected object, received null"),
        (
            r#"{"expected":{"maxHiresPerDay":2,"maxActive":5,"x":1},"limits":{"maxHiresPerDay":2,"maxActive":5},"y":2}"#,
            r#"Unrecognized key: "x""#,
        ),
        (
            r#"{"expected":{"maxHiresPerDay":2.5,"maxActive":5},"limits":{"maxHiresPerDay":2,"maxActive":5}}"#,
            "Invalid input: expected int, received number",
        ),
        (
            r#"{"expected":{"maxHiresPerDay":2,"maxActive":5},"limits":{"maxHiresPerDay":21,"maxActive":5}}"#,
            "Too big: expected number to be <=20",
        ),
    ] {
        assert_eq!(
            message(Limits::parse(Some(&json(body))).map(|_| ())),
            (400, refusal.into()),
            "{body}"
        );
    }
    assert_eq!(
        message(Limits::parse(None).map(|_| ())).1,
        "Invalid input: expected object, received undefined"
    );
}

#[test]
fn an_employee_grant_replaces_the_older_grant_to_its_session() {
    let mut state = state(HIRES);
    assert_eq!(state.hiring_permission("e-new", "s-none"), (false, "none"));
    assert_eq!(
        state.hiring_permission("e-new", "s-legacy"),
        (true, "legacy-session")
    );
    assert_eq!(
        state.hiring_permission("e-old", "s-legacy"),
        (true, "employee")
    );
    let change = |expected: bool, enabled: bool| {
        let body = format!(
            r#"{{"enabled":{enabled},"expected":{expected},"expectedSessionId":"s-legacy"}}"#
        );
        PermissionChange::parse(Some(&json(&body))).unwrap()
    };
    assert!(change(true, true).expects("s-legacy"));
    assert!(!change(true, true).expects("s-other"));
    assert_eq!(
        message(state.set_hiring_permission("e-new", "s-legacy", &change(false, true))),
        (
            409,
            "Hiring permission changed; refresh before saving".into()
        )
    );
    state
        .set_hiring_permission("e-new", "s-legacy", &change(true, true))
        .unwrap();
    let delegates = |state: &State| {
        let Value::Object(settings) = state.settings() else {
            panic!("settings are an object");
        };
        format!(
            "{} {}",
            compact(settings.get("hireDelegates").unwrap()),
            compact(settings.get("hireEmployeeDelegates").unwrap())
        )
    };
    assert_eq!(delegates(&state), r#"["s-other"] ["e-old","e-new"]"#);
    assert_eq!(
        state.hiring_permission("e-new", "s-legacy"),
        (true, "employee")
    );
    state
        .set_hiring_permission("e-new", "s-legacy", &change(true, false))
        .unwrap();
    assert_eq!(delegates(&state), r#"["s-other"] ["e-old"]"#);
    assert!(state.accepted());

    for (body, refusal) in [
        (
            r#"{"enabled":true,"expected":false,"expectedSessionId":""}"#,
            "Too small: expected string to have >=1 characters",
        ),
        (
            r#"{"expectedSessionId":"s"}"#,
            "Invalid input: expected boolean, received undefined",
        ),
        (
            r#"{"enabled":true,"expected":false,"expectedSessionId":"s","q":1}"#,
            r#"Unrecognized key: "q""#,
        ),
    ] {
        assert_eq!(
            message(PermissionChange::parse(Some(&json(body))).map(|_| ())),
            (400, refusal.into())
        );
    }
}

#[test]
fn a_twenty_first_delegate_is_refused_in_the_settings_wording() {
    let ids = |prefix: &str, count: usize| {
        let ids: Vec<String> = (0..count)
            .map(|index| format!(r#""{prefix}{index}""#))
            .collect();
        ids.join(",")
    };
    let full = format!(
        r#"{{"version":2,"templates":[],"settings":{{"hireDelegates":[{}],"hireEmployeeDelegates":[{}]}},"hires":[]}}"#,
        ids("s", 10),
        ids("e", 10)
    );
    let mut state = state(&full);
    let body = json(r#"{"enabled":true,"expected":false,"expectedSessionId":"s-new"}"#);
    let change = PermissionChange::parse(Some(&body)).unwrap();
    assert_eq!(
        message(state.set_hiring_permission("e-new", "s-new", &change)),
        (
            400,
            "body: Choose at most 20 hiring delegates across employee and legacy session permissions".into()
        )
    );
    assert_eq!(document(&state), document(&super::state(&full)));
}
