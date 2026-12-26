use super::*;
use crate::chat_database::office_rooms::{ConsoleHistory, HistoryPage, console_history};

fn page(fixture: &Fixture, message: &str, side: HistoryPage) -> Json {
    match console_history(&fixture.0, "plans", message, side).unwrap() {
        ConsoleHistory::Page(page) => serde_json::from_str(page.get()).unwrap(),
        _ => panic!("the history page was not served"),
    }
}

fn range(from: usize, to: usize) -> Vec<String> {
    (from..=to).map(|at| format!("m{at:03}")).collect()
}

#[test]
fn a_history_page_shows_the_messages_beside_one_message_and_whether_more_remain() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "plans", json!({"archivedAt":5}));
    for at in 0..120 {
        let fields = if at == 59 {
            json!({"phoneWakes":[ALPHA],"deleted":{"at":5,"by":"Owner","attachments":[{"id":"f"}]}})
        } else {
            json!({})
        };
        message(&store, "plans", &format!("m{at:03}"), f64::from(at), fields);
    }
    let around = page(&fixture, "m060", HistoryPage::Around);
    assert_eq!(ids(&around["messages"]), range(35, 85));
    assert_eq!([&around["olderMore"], &around["newerMore"]], [true, true]);
    assert_eq!([&around["roomId"], &around["messageId"]], ["plans", "m060"]);
    // A tombstone is a message of the page like any other, without its file references.
    let tombstone = &around["messages"][24];
    assert_eq!(tombstone["deleted"], json!({"at":5,"by":"Owner"}));
    assert!(tombstone.get("phoneWakes").is_none());

    let start = page(&fixture, "m010", HistoryPage::Around);
    assert_eq!(ids(&start["messages"]), range(0, 35));
    assert_eq!([&start["olderMore"], &start["newerMore"]], [false, true]);
    let older = page(&fixture, "m100", HistoryPage::Older);
    assert_eq!(ids(&older["messages"]), range(50, 99));
    assert_eq!([&older["olderMore"], &older["newerMore"]], [true, true]);
    let newest = page(&fixture, "m100", HistoryPage::Newer);
    assert_eq!(ids(&newest["messages"]), range(101, 119));
    assert_eq!([&newest["olderMore"], &newest["newerMore"]], [true, false]);
    let end = page(&fixture, "m119", HistoryPage::Newer);
    assert_eq!(end["messages"], json!([]));
}

#[test]
fn history_pages_are_for_this_offices_channels_and_messages_they_hold() {
    let fixture = Fixture::new();
    let read = |room: &str, message: &str| {
        console_history(&fixture.0, room, message, HistoryPage::Around).unwrap()
    };
    assert!(matches!(read("plans", "m1"), ConsoleHistory::NoRoom));
    let store = Store::open(&fixture.0.join("chat.db")).unwrap();
    room(&store, "plans", json!({}));
    room(&store, "foreign", json!({"owner":"another"}));
    room(&store, "mine", json!({"kind":"dm","dm":["user",ALPHA]}));
    for id in ["plans", "foreign", "mine"] {
        said(&store, id, "m1", 1., "line");
    }
    assert!(matches!(read("plans", "m1"), ConsoleHistory::Page(_)));
    assert!(matches!(read("plans", "m2"), ConsoleHistory::NoMessage));
    assert!(matches!(read("missing", "m1"), ConsoleHistory::NoRoom));
    assert!(matches!(read("foreign", "m1"), ConsoleHistory::NoRoom));
    assert!(matches!(read("mine", "m1"), ConsoleHistory::Direct));
    // A page larger than one reply may be is refused with the reader's reason.
    message(
        &store,
        "plans",
        "large",
        2.,
        json!({"text":"x".repeat(1_100_000)}),
    );
    let ConsoleHistory::TooLarge(reason) = read("plans", "m1") else {
        panic!("the oversized page was served");
    };
    assert_eq!(reason, "History exceeds the bounded response size");
}
