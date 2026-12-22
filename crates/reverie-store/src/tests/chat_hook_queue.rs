use super::{Point, StoreError, Tree, faults, fs};
use crate::chat_hook_queue::{
    FILE, Note, OwnerVote, VOTE_COALESCE_MS, drop_message, drop_room, forget, has_briefing,
    queue_briefing, queue_notice, update, waiting,
};
use reverie_contracts::chat_hook::MAX_NOTICE_UNITS;
use std::os::unix::fs::PermissionsExt;

const NOW: f64 = 1_000_000.;

fn note<'a>(session: &'a str, room: &'a str, text: &'a str) -> Note<'a> {
    Note {
        session,
        room_id: room,
        room_name: "Plans",
        text,
        message_id: None,
        at: NOW,
    }
}

fn texts(tree: &Tree, session: &str) -> Vec<String> {
    let waiting = waiting(&tree.root, session, NOW).unwrap();
    waiting
        .queue
        .owed_notices()
        .iter()
        .map(|owed| String::from_utf16_lossy(&owed.text))
        .collect()
}

fn vote(initial: &[&str]) -> OwnerVote {
    OwnerVote {
        room_id: "room".into(),
        author: "a".into(),
        initial: initial.iter().map(|id| (*id).to_owned()).collect(),
        due: 0.,
    }
}

#[test]
fn a_notice_is_kept_in_a_private_document_until_its_session_reads_it() {
    let tree = Tree::new();
    assert_eq!(waiting(&tree.root, "a", NOW).unwrap().queue.queue.len(), 0);
    assert!(!tree.root.join(FILE).exists());
    assert!(
        queue_notice(
            &tree.root,
            &note("a", "room", "USER closed poll \"Lunch?\"")
        )
        .unwrap()
    );
    assert!(
        queue_notice(
            &tree.root,
            &Note {
                message_id: Some("m"),
                ..note("b", "room", "for b")
            }
        )
        .unwrap()
    );
    let file = tree.root.join(FILE);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(fs::read(&file).unwrap().ends_with(b"}\n"));
    // Another process reading the same root sees the same queue: nothing lives in memory.
    assert_eq!(texts(&tree, "a"), ["USER closed poll \"Lunch?\""]);
    assert_eq!(texts(&tree, "b"), ["for b"]);
    assert!(texts(&tree, "c").is_empty());
    let first = waiting(&tree.root, "a", NOW).unwrap().queue.queue[0].clone();
    assert_eq!(first.notice_id.as_ref().map(String::len), Some(36));
    assert_ne!(
        first.notice_id,
        waiting(&tree.root, "b", NOW).unwrap().queue.queue[0].notice_id
    );
}

#[test]
fn an_oversized_notice_and_an_unchanged_queue_write_nothing() {
    let tree = Tree::new();
    let long = "x".repeat(MAX_NOTICE_UNITS + 1);
    assert!(!queue_notice(&tree.root, &note("a", "room", &long)).unwrap());
    drop_room(&tree.root, "room", None).unwrap();
    assert!(!tree.root.join(FILE).exists());
    queue_notice(&tree.root, &note("a", "room", "kept")).unwrap();
    let before = fs::metadata(tree.root.join(FILE)).unwrap();
    drop_message(&tree.root, "room", "unknown").unwrap();
    forget(&tree.root, "nobody").unwrap();
    let after = fs::metadata(tree.root.join(FILE)).unwrap();
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&before),
        std::os::unix::fs::MetadataExt::ino(&after)
    );
}

#[test]
fn a_refused_publication_keeps_the_queue_that_was_there() {
    let tree = Tree::new();
    queue_notice(&tree.root, &note("a", "room", "first")).unwrap();
    let before = fs::read(tree.root.join(FILE)).unwrap();
    faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            if point == Point::BeforeRename {
                return Err(StoreError::io(std::io::Error::other(
                    "fixture refuses rename",
                )));
            }
            Ok(())
        }));
    });
    let refused = queue_notice(&tree.root, &note("a", "room", "second"));
    faults::reset();
    assert!(refused.is_err());
    assert_eq!(fs::read(tree.root.join(FILE)).unwrap(), before);
    assert_eq!(texts(&tree, "a"), ["first"]);
    queue_notice(&tree.root, &note("a", "room", "second")).unwrap();
    assert_eq!(texts(&tree, "a"), ["first", "second"]);
}

#[test]
fn an_unreadable_document_is_refused_and_left_as_found() {
    let tree = Tree::new();
    let file = tree.root.join(FILE);
    for wire in [
        r#"{"schema":2}"#,
        r#"{"schema":1,"later":true}"#,
        r#"{"schema":1,"sessions":{"a":{"queue":[{"roomId":"r","roomName":"R","at":1}]}}}"#,
    ] {
        fs::write(&file, wire).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(waiting(&tree.root, "a", NOW).is_err());
        assert!(queue_notice(&tree.root, &note("a", "room", "text")).is_err());
        assert_eq!(fs::read(&file).unwrap(), wire.as_bytes());
    }
}

#[test]
fn a_room_a_message_and_a_session_withdraw_what_waits_for_them() {
    let tree = Tree::new();
    for session in ["a", "b"] {
        queue_notice(&tree.root, &note(session, "room", "room note")).unwrap();
        queue_notice(
            &tree.root,
            &Note {
                message_id: Some("m"),
                ..note(session, "room", "about m")
            },
        )
        .unwrap();
        queue_notice(&tree.root, &note(session, "other", "other room")).unwrap();
        assert!(queue_briefing(&tree.root, session, "room", "Plans", NOW).unwrap());
    }
    assert!(has_briefing(&tree.root, "a", "room").unwrap());
    assert!(!has_briefing(&tree.root, "a", "other").unwrap());
    drop_message(&tree.root, "room", "m").unwrap();
    assert_eq!(texts(&tree, "a"), ["room note", "other room"]);
    drop_room(&tree.root, "room", Some("a")).unwrap();
    assert_eq!(texts(&tree, "a"), ["other room"]);
    assert!(!has_briefing(&tree.root, "a", "room").unwrap());
    assert_eq!(texts(&tree, "b"), ["room note", "other room"]);
    drop_room(&tree.root, "room", None).unwrap();
    assert_eq!(texts(&tree, "b"), ["other room"]);
    forget(&tree.root, "b").unwrap();
    assert!(texts(&tree, "b").is_empty());
    forget(&tree.root, "a").unwrap();
    // Nothing waits any more, and the document says so in one line.
    assert_eq!(fs::read(tree.root.join(FILE)).unwrap(), b"{\"schema\":1}\n");
}

#[test]
fn owner_votes_settle_once_and_the_next_burst_starts_where_they_settled() {
    let tree = Tree::new();
    let voted = |before: &[&str], at: f64| {
        update(&tree.root, |state| {
            Ok(state.owner_voted("poll", vote(before), at))
        })
        .unwrap()
    };
    assert_eq!(voted(&[], NOW), None);
    // A change inside the window keeps the first choice and waits again.
    assert_eq!(voted(&["a"], NOW + 1000.), None);
    assert!(
        waiting(&tree.root, "a", NOW + 3999.)
            .unwrap()
            .due_votes
            .is_empty()
    );
    let due = waiting(&tree.root, "a", NOW + 1000. + VOTE_COALESCE_MS)
        .unwrap()
        .due_votes;
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].0, "poll");
    assert!(due[0].1.initial.is_empty());
    assert!(
        waiting(&tree.root, "b", NOW + 9000.)
            .unwrap()
            .due_votes
            .is_empty()
    );
    // A vote after the window returns the settled burst and starts the next from `before`.
    let settled = voted(&["b"], NOW + 9000.).unwrap();
    assert!(settled.initial.is_empty());
    assert_eq!(settled.due, NOW + 1000. + VOTE_COALESCE_MS);
    let next = update(&tree.root, |state| Ok(state.take_vote("poll")))
        .unwrap()
        .unwrap();
    assert_eq!(next.initial, ["b"]);
    assert_eq!(next.due, NOW + 9000. + VOTE_COALESCE_MS);
    assert_eq!(
        update(&tree.root, |state| Ok(state.take_vote("poll"))).unwrap(),
        None
    );
    // A settled vote is forgotten only as it was read.
    voted(&[], NOW);
    let seen = waiting(&tree.root, "a", NOW + VOTE_COALESCE_MS)
        .unwrap()
        .due_votes[0]
        .1
        .clone();
    voted(&["a"], NOW + 500.);
    assert!(!update(&tree.root, |state| Ok(state.settle_vote("poll", &seen))).unwrap());
    let seen = waiting(&tree.root, "a", NOW + 9000.).unwrap().due_votes[0]
        .1
        .clone();
    assert!(update(&tree.root, |state| Ok(state.settle_vote("poll", &seen))).unwrap());
    assert!(
        waiting(&tree.root, "a", NOW + 9000.)
            .unwrap()
            .due_votes
            .is_empty()
    );
}

#[test]
fn a_car_mode_report_is_told_once_per_message_across_restarts() {
    let tree = Tree::new();
    let tell =
        |message: &str| update(&tree.root, |state| Ok(state.tell_playback(message))).unwrap();
    assert!(tell("m1"));
    assert!(!tell("m1"));
    assert!(tell("m2"));
    let wire = fs::read_to_string(tree.root.join(FILE)).unwrap();
    assert_eq!(wire, "{\"schema\":1,\"playbackTold\":[\"m1\",\"m2\"]}\n");
    // Deleting a message or forgetting a session does not let it be told again.
    drop_message(&tree.root, "room", "m1").unwrap();
    assert!(!tell("m1"));
}
