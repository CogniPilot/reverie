use super::{super::Highlight, *};

const NOW: i64 = 1_767_225_600_000;
const WHEN: &str = "2026-01-01T00:00:00.000Z";
const MAX: usize = 1800;

fn raw(text: &str) -> Box<RawValue> {
    serde_json::value::to_raw_value(text).unwrap()
}

fn entry(id: i64, importance: Option<&str>, text: &str) -> BriefEntry {
    BriefEntry {
        highlight: Highlight {
            metadata: HighlightMetadata {
                entry_id: id,
                committed_at: WHEN.into(),
                importance: importance.map(raw),
            },
            text: raw(text),
        },
        tags: RawValue::from_string(r#"["decision"]"#.into()).unwrap(),
        open: false,
    }
}

fn promise(id: i64) -> OpenPromise {
    OpenPromise {
        metadata: PromiseMetadata {
            entry_id: id,
            committed_at: WHEN.into(),
            due: Some(WHEN.into()),
            overdue: id == 101,
        },
        text: raw(&"p".repeat(900)),
    }
}

fn brief(total: i64, entries: Vec<BriefEntry>) -> Brief {
    Brief {
        total,
        entries,
        open: Vec::new(),
        open_total: 0,
    }
}

fn show(brief: &Brief, name: &str, context: &str) -> String {
    let text = render(
        &name.encode_utf16().collect::<Vec<_>>(),
        brief,
        NOW,
        context,
    )
    .unwrap();
    assert!(text.len() <= MAX);
    String::from_utf16(&text).unwrap()
}

fn rows(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.starts_with("- #"))
        .collect()
}

#[test]
fn shows_identity_clock_usage_and_a_bounded_ranked_recent_tail() {
    let note = "The owner merges; employees review.";
    let view = brief(
        7,
        vec![
            entry(1, Some("keystone"), note),
            entry(2, Some("important"), note),
            entry(3, Some("important"), note),
            entry(4, Some("notable"), note),
            entry(5, None, note),
            entry(6, None, note),
            entry(7, None, note),
        ],
    );
    let text = show(&view, "Maple", "");
    for line in [
        "you are Maple, a persistent Reverie employee",
        "It is now 2026-01-01 00:00 UTC.",
        "The model and runtime running you can change",
        "reverie agent journal recall \"<topic>\"",
        "reverie agent journal save --reason \"<why now>\"",
        "a message from someone else in that room",
        "--importance keystone",
        "Your journal has 7 entries.",
        "- #1 keystone, 2026-01-01 00:00 UTC [decision]: The owner merges; employees review.",
        "2 more: reverie agent journal map.",
    ] {
        assert!(text.contains(line), "missing {line}");
    }
    let ids: Vec<_> = rows(&text)
        .iter()
        .map(|row| row.as_bytes()[3] - b'0')
        .collect();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
    assert!(!text.contains("read the rules"));
}

#[test]
fn keeps_empty_and_hostile_briefs_bounded_and_preserves_exact_utf16() {
    let empty = show(&brief(0, vec![]), "\n\u{202e}", "");
    assert!(empty.contains("you are a Reverie employee"));
    assert!(empty.contains("Your journal has no entries yet."));
    let note = format!("\u{202e}{}", "x".repeat(900));
    let entries = (1..=20).map(|id| entry(id, None, &note)).collect();
    let text = show(&brief(20, entries), &"N".repeat(500), "");
    assert!(!text.contains('\u{202e}'));
    assert!(text.ends_with("18 more: reverie agent journal map."));
    assert_eq!(
        cut(
            &"x".repeat(400).encode_utf16().collect::<Vec<_>>(),
            TEXT_CHARS
        )
        .len(),
        160
    );
    let keystone = show(
        &brief(1, vec![entry(1, Some("keystone"), &note)]),
        "Maple",
        "",
    );
    let (_, quoted) = rows(&keystone)[0].split_once(": ").unwrap();
    assert_eq!(quoted.chars().count(), 320);
    assert!(quoted.ends_with('…'));
    let mut one = entry(1, None, "");
    one.highlight.text = RawValue::from_string(r#""\ud800""#.into()).unwrap();
    let response = brief(1, vec![one]).session(&[], NOW, None).unwrap();
    assert!(response.body.contains(r#"\ud800"#));
}

#[test]
fn promises_use_only_space_left_by_ranked_entries_and_report_hidden_count() {
    let entries = (1..=4)
        .map(|id| entry(id, Some("keystone"), &"k".repeat(400)))
        .collect();
    let mut crowded = brief(12, entries);
    let baseline = show(&crowded, "Maple", "");
    crowded.open = (101..=103).map(promise).collect();
    crowded.open_total = 5;
    let text = show(&crowded, "Maple", "");
    assert_eq!(rows(&baseline), rows(&text));
    assert!(!text.contains("Open promises"));
    assert!(text.contains("(5 open promises)"));

    crowded.total = 9;
    crowded.entries = vec![
        entry(1, Some("keystone"), "Keystone"),
        entry(2, None, "Recent"),
    ];
    let text = show(&crowded, "Maple", "");
    let block = text
        .split_once("Open promises (your own notes, unverified):\n")
        .unwrap()
        .1;
    let (promises, _) = block.split_once("- #2,").unwrap();
    assert!(promises.starts_with("- #101 due 2026-01-01 00:00 UTC, overdue: "));
    assert!(promises.len() < PROMISE_BUDGET);
    assert_eq!(
        promises
            .lines()
            .next()
            .unwrap()
            .split_once(": ")
            .unwrap()
            .1
            .chars()
            .count(),
        80
    );
    let shown = promises.lines().count();
    assert!(text.contains(&format!("{} more ({} open promises)", 7 - shown, 5 - shown)));
}
