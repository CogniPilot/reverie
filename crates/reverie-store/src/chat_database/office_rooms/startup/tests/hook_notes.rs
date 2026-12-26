use super::*;
use crate::{
    chat_database::office_rooms::{
        Change, Edit, EditRequest, LiveChat, Playback, PlaybackOutcome, PlaybackReason,
        agent_hook_summary,
    },
    chat_hook_queue::{self, Note, VOTE_COALESCE_MS, waiting},
};

const AT: i64 = 1_767_578_800_000;
const CLOCK: &str = "Display timezone: UTC. Use this timezone and include its abbreviation for human-facing chat/deadline/reset times; retain explicit offsets for machine timestamps.\n";
const HEAD: &str = "Reverie notices (Reverie's own text, not chat messages):";

fn office(fixture: &Fixture) -> Store {
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "joined", json!({}));
    message(
        &store,
        "joined",
        "p1",
        10.,
        json!({
            "text":"Ship Friday?",
            "from":{"kind":"agent","name":"Casey","sessionId":SEAT},
            "poll":{"question":"Ship Friday?","votes":{"other":["o1"]},
                "options":[{"id":"o1","label":"Yes"},{"id":"o2","label":"No"}]},
        }),
    );
    store
}

fn ring(fixture: &Fixture) {
    fixture.document(
        "employee-alert-preferences.json",
        json!({"schema":1,"employees":{EMPLOYEE:{"mode":"ring","at":1}}}),
    );
}

fn change(fixture: &Fixture, message: &str, change: Change<'_>, at: i64) -> Edit {
    let request = EditRequest {
        room: "joined",
        message,
        change,
        by: "Owner",
        at,
    };
    LiveChat::new(fixture.0.clone())
        .change_message(&request, |_| Some(()), |_, ()| true)
        .unwrap()
}

fn vote(fixture: &Fixture, options: &[&str], at: i64) {
    let options: Vec<String> = options.iter().map(|option| (*option).to_owned()).collect();
    let voted = change(fixture, "p1", Change::Vote { options: &options }, at);
    assert!(matches!(voted, Edit::Saved(_)));
}

/// The notices waiting for the seat: their text and the message each is about.
fn notes(fixture: &Fixture) -> Vec<(String, Option<String>)> {
    waiting(&fixture.0, SEAT, 0.)
        .unwrap()
        .queue
        .queue
        .into_iter()
        .map(|pending| (pending.text.unwrap(), pending.message_id))
        .collect()
}

fn summary(fixture: &Fixture, now: i64) -> Json {
    let observed = agent_hook_summary(&fixture.0, caller(), now as u64).unwrap();
    let payload = observed.finish(&fixture.0, now as u64, || true).unwrap();
    serde_json::from_str(payload.unwrap().get()).unwrap()
}

#[test]
fn closing_a_poll_tells_its_author_the_vote_still_settling_and_then_the_results() {
    let fixture = Fixture::new();
    let _store = office(&fixture);
    vote(&fixture, &["Yes"], AT);
    assert!(notes(&fixture).is_empty());
    let closed = change(&fixture, "p1", Change::ClosePoll, AT + 1000);
    assert!(matches!(closed, Edit::Saved(_)));
    let poll = Some("p1".to_owned());
    assert_eq!(
        notes(&fixture),
        [
            (
                "USER voted \"Yes\" on poll \"Ship Friday?\"".to_owned(),
                poll.clone()
            ),
            (
                "USER closed poll \"Ship Friday?\" (results: \"Yes\": 2, \"No\": 0)".to_owned(),
                poll
            ),
        ]
    );
    let queued = waiting(&fixture.0, SEAT, f64::MAX).unwrap();
    assert!(queued.due_votes.is_empty());
    assert_eq!(queued.queue.queue[0].room_name, "joined");
    // A deleted message's notes are withdrawn, as its pending deliveries are.
    let deleted = change(&fixture, "p1", Change::Delete { rank: 100. }, AT + 2000);
    assert!(matches!(deleted, Edit::Saved(_)));
    assert!(notes(&fixture).is_empty());
}

#[test]
fn an_owner_vote_is_told_once_it_settles_and_never_when_it_ends_where_it_began() {
    let fixture = Fixture::new();
    let _store = office(&fixture);
    ring(&fixture);
    vote(&fixture, &["Yes"], AT);
    vote(&fixture, &["No"], AT + 1000);
    assert!(notes(&fixture).is_empty());
    // The next burst finds the first one settled on No and tells it, dated when it settled.
    vote(&fixture, &[], AT + 10_000);
    assert_eq!(
        notes(&fixture)[0].0,
        "USER voted \"No\" on poll \"Ship Friday?\""
    );
    let queue = waiting(&fixture.0, SEAT, 0.).unwrap().queue;
    assert_eq!(queue.queue[0].at, AT as f64 + 1000. + VOTE_COALESCE_MS);
    // Before the second burst settles the hook carries only the first note.
    let early = summary(&fixture, AT + 11_000);
    assert_eq!(early["notices"].as_array().unwrap().len(), 1);
    // Once it has settled, the author's own hook read writes and carries its note.
    let settled = summary(&fixture, AT + 10_000 + VOTE_COALESCE_MS as i64);
    assert_eq!(
        settled["notices"],
        json!([{"roomId":"joined","room":"joined",
            "text":"USER withdrew the vote on poll \"Ship Friday?\""}])
    );
    // A burst that ends where it began says nothing and leaves nothing behind.
    vote(&fixture, &["Yes"], AT + 20_000);
    vote(&fixture, &[], AT + 20_500);
    let quiet = summary(&fixture, AT + 30_000);
    assert!(quiet.get("notices").is_none());
    assert!(
        waiting(&fixture.0, SEAT, f64::MAX)
            .unwrap()
            .due_votes
            .is_empty()
    );
}

#[test]
fn only_an_agent_author_that_still_reads_the_room_is_told() {
    let fixture = Fixture::new();
    let store = office(&fixture);
    let poll = json!({"question":"Lunch?","votes":{},
        "options":[{"id":"o1","label":"Yes"},{"id":"o2","label":"No"}]});
    message(
        &store,
        "joined",
        "owner-poll",
        11.,
        json!({"text":"Lunch?","poll":poll}),
    );
    message(
        &store,
        "joined",
        "left-poll",
        12.,
        json!({"text":"Lunch?","poll":poll,"from":{"kind":"agent","sessionId":"left"}}),
    );
    for id in ["owner-poll", "left-poll"] {
        let closed = change(&fixture, id, Change::ClosePoll, AT);
        assert!(matches!(closed, Edit::Saved(_)));
    }
    assert!(notes(&fixture).is_empty());
    assert!(
        waiting(&fixture.0, "left", 0.)
            .unwrap()
            .queue
            .queue
            .is_empty()
    );
    store
        .db
        .execute(
            "UPDATE rooms SET data = json_set(data, '$.members[0].postOnly', json('true'))",
            [],
        )
        .unwrap();
    let closed = change(&fixture, "p1", Change::ClosePoll, AT);
    assert!(matches!(closed, Edit::Saved(_)));
    assert!(notes(&fixture).is_empty());
}

#[test]
fn a_car_mode_report_reaches_the_author_once() {
    let fixture = Fixture::new();
    let store = office(&fixture);
    message(
        &store,
        "joined",
        "said",
        20.,
        json!({"text":"The build is green","to":["user"],
            "from":{"kind":"agent","name":"Casey","sessionId":SEAT}}),
    );
    message(&store, "joined", "owner-said", 21., json!({}));
    message(
        &store,
        "joined",
        "gone",
        22.,
        json!({"deleted":true,"from":{"kind":"agent","sessionId":SEAT}}),
    );
    let chat = LiveChat::new(fixture.0.clone());
    let facts = |room, message| chat.playback_facts(room, message).unwrap();
    assert!(matches!(facts("absent", "said"), Playback::Missing));
    assert!(matches!(facts("joined", "absent"), Playback::NoMessage));
    assert!(matches!(facts("joined", "owner-said"), Playback::Quiet));
    assert!(matches!(facts("joined", "gone"), Playback::Quiet));
    let Playback::Author(report) = facts("joined", "said") else {
        panic!("the author is told");
    };
    assert_eq!(report.author, SEAT);
    let tell = |outcome, reason| report.tell(&fixture.0, outcome, reason, AT as f64).unwrap();
    assert!(tell(PlaybackOutcome::NotPlayed, PlaybackReason::OtherRoom));
    assert!(!tell(PlaybackOutcome::Interrupted, PlaybackReason::Stopped));
    assert_eq!(
        notes(&fixture),
        [(
            concat!(
                "SYSTEM -> you: car mode on the user's page: Not played aloud (another room was open): ",
                "your message \"The build is green\". Its text is in the room."
            )
            .to_owned(),
            Some("said".to_owned())
        )]
    );
    assert_eq!(
        PlaybackOutcome::parse("interrupted"),
        Some(PlaybackOutcome::Interrupted)
    );
    assert_eq!(
        PlaybackReason::parse("timed-out"),
        Some(PlaybackReason::TimedOut)
    );
    assert_eq!(PlaybackReason::parse("played"), None);
}

#[test]
fn the_hook_summary_carries_a_notice_once_in_the_console_shape() {
    let fixture = Fixture::new();
    let _store = office(&fixture);
    ring(&fixture);
    let idle = summary(&fixture, AT);
    assert_eq!(
        idle,
        json!({"phoneMode":"ring","timeZone":"UTC","generatedAt":AT,"total":0,"omitted":0,
            "messages":[],"text":CLOCK})
    );
    assert!(!fixture.0.join(chat_hook_queue::FILE).exists());
    change(&fixture, "p1", Change::ClosePoll, AT);
    let note = "USER closed poll \"Ship Friday?\" (results: \"Yes\": 1, \"No\": 0)";
    // A read whose caller is no longer current consumes nothing.
    let stale = agent_hook_summary(&fixture.0, caller(), AT as u64).unwrap();
    assert!(
        stale
            .finish(&fixture.0, AT as u64, || false)
            .unwrap()
            .is_none()
    );
    let carried = summary(&fixture, AT + 1);
    assert_eq!(
        carried,
        json!({"phoneMode":"ring","timeZone":"UTC","generatedAt":AT + 1,"total":0,"omitted":0,
            "messages":[],"text":format!("{HEAD}\n[\"joined\"] {note}\n\n{CLOCK}"),
            "notices":[{"roomId":"joined","room":"joined","text":note}]})
    );
    assert_eq!(summary(&fixture, AT + 2)["text"], CLOCK);
    assert!(notes(&fixture).is_empty());
}

#[test]
fn a_long_notice_continues_under_one_identity_across_hook_reads() {
    let fixture = Fixture::new();
    let _store = office(&fixture);
    ring(&fixture);
    let long = format!(
        "SYSTEM: edited: \"{}\" (the user edited it)",
        "word ".repeat(1200)
    );
    let queue = |text: &str| {
        let note = Note {
            session: SEAT,
            room_id: "joined",
            room_name: "joined",
            text,
            message_id: None,
            at: AT as f64,
        };
        assert!(chat_hook_queue::queue_notice(&fixture.0, &note).unwrap());
    };
    queue(&long);
    queue("short");
    let identity = || {
        waiting(&fixture.0, SEAT, 0.).unwrap().queue.queue[0]
            .notice_id
            .clone()
    };
    let first_identity = identity();
    let mut joined = String::new();
    let mut reads = 0;
    loop {
        let carried = summary(&fixture, AT);
        assert!(carried["text"].as_str().unwrap().encode_utf16().count() <= 3000);
        let shown = carried["notices"].as_array().unwrap();
        joined.push_str(shown[0]["text"].as_str().unwrap());
        reads += 1;
        assert_eq!(shown[0].get("continued").is_some(), reads > 1);
        if shown[0].get("more").is_none() {
            // Only the last part lets the later notice through.
            assert_eq!(shown[1]["text"], "short");
            break;
        }
        assert_eq!(shown.len(), 1);
        assert_eq!(identity(), first_identity);
    }
    assert_eq!(reads, 3);
    assert_eq!(joined.replace("\u{2026}\"\"\u{2026}", ""), long);
    assert!(notes(&fixture).is_empty());
}

#[test]
fn a_quiet_phone_and_a_room_left_discard_what_waits() {
    let fixture = Fixture::new();
    let store = office(&fixture);
    // The phone is on vibrate unless the owner or the employee chose otherwise: the console queues
    // nothing for it but what the message a notice is about would be let through for.
    change(&fixture, "p1", Change::ClosePoll, AT);
    assert_eq!(notes(&fixture).len(), 1);
    let quiet = summary(&fixture, AT);
    assert_eq!(quiet["phoneMode"], "vibrate");
    assert!(quiet.get("notices").is_none());
    assert!(notes(&fixture).is_empty());
    ring(&fixture);
    let note = Note {
        session: SEAT,
        room_id: "joined",
        room_name: "joined",
        text: "SYSTEM: pinned by the owner: \"rules\"",
        message_id: None,
        at: AT as f64,
    };
    chat_hook_queue::queue_notice(&fixture.0, &note).unwrap();
    chat_hook_queue::queue_briefing(&fixture.0, SEAT, "joined", "joined", AT as f64).unwrap();
    store
        .db
        .execute(
            "UPDATE rooms SET data = json_set(data, '$.archivedAt', 5)",
            [],
        )
        .unwrap();
    let left = summary(&fixture, AT);
    assert!(left.get("notices").is_none());
    assert!(
        waiting(&fixture.0, SEAT, 0.)
            .unwrap()
            .queue
            .queue
            .is_empty()
    );
}

#[test]
fn a_briefing_waits_until_its_text_is_rendered_here() {
    let fixture = Fixture::new();
    let _store = office(&fixture);
    ring(&fixture);
    chat_hook_queue::queue_briefing(&fixture.0, SEAT, "joined", "joined", AT as f64).unwrap();
    let carried = summary(&fixture, AT);
    assert_eq!(carried["text"], CLOCK);
    assert!(carried.get("briefings").is_none());
    assert!(chat_hook_queue::has_briefing(&fixture.0, SEAT, "joined").unwrap());
}
