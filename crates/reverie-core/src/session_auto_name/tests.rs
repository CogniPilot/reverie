use super::{SubmittedPromptTracker, compose, derive};

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn submitted_drafts_survive_packet_boundaries_without_replaying_enter() {
    let mut tracker = SubmittedPromptTracker::default();
    assert!(tracker.feed(&units("first \x1b[")).is_empty());
    assert!(tracker.feed(&units("200~line\r")).is_empty());
    assert_eq!(
        tracker.feed(&units("two\x1b[201~\r")),
        [units("first line two")]
    );
    assert!(tracker.feed(&units("\r")).is_empty());
    assert!(tracker.feed(&units("recall\x1b[A tail\r")).is_empty());
    assert_eq!(
        tracker.feed(&units("new contents\r")),
        [units("new contents")]
    );
}

#[test]
fn a_missing_input_write_disowns_the_unknown_draft_until_submission_or_clear() {
    let mut tracker = SubmittedPromptTracker::default();
    tracker.feed(&units("original \x1b[200~paste"));
    tracker.missed_input();
    assert!(tracker.feed(&units("unknown fragment\r")).is_empty());
    assert_eq!(
        tracker.feed(&units("next prompt\r")),
        [units("next prompt")]
    );
    tracker.feed(&units("another draft"));
    tracker.missed_input();
    assert_eq!(tracker.feed(&units("\x03fresh\r")), [units("fresh")]);
}

#[test]
fn backspace_keeps_utf16_code_points_and_unpaired_neighbors_intact() {
    let mut tracker = SubmittedPromptTracker::default();
    assert!(tracker.feed(&[0x61, 0xd83d]).is_empty());
    assert_eq!(tracker.feed(&[0xde00, 0x7f, 0x0d]), [units("a")]);
    assert_eq!(tracker.feed(&[0x61, 0xde00, 0x7f, 0x0d]), [units("a")]);
    assert_eq!(tracker.feed(&[0xd83d, 0x62, 0x0d]), [vec![0xd83d, 0x62]]);
}

#[test]
fn title_heuristics_distinguish_commands_and_remove_terminal_chrome() {
    assert_eq!(
        derive(&units("\x1b[31mFix the login bug. Also add tests.\x1b[0m")),
        Some(units("Fix the login bug"))
    );
    assert_eq!(
        derive(&units("修复登录跳转问题。\n不要改数据库")),
        Some(units("修复登录跳转问题"))
    );
    assert_eq!(derive(&units("/clear")), None);
    assert_eq!(
        derive(&units("/home/me/notes.txt")),
        Some(units("/home/me/notes.txt"))
    );
    assert_eq!(
        derive(&units(&"😀".repeat(72))),
        Some(units(&"😀".repeat(72)))
    );
    assert_eq!(
        derive(&units(&"😀".repeat(73))),
        Some(units(&("😀".repeat(71) + "…")))
    );
}

#[test]
fn the_final_title_reserves_room_for_the_ellipsis_even_after_astral_text() {
    assert_eq!(compose(&[], &units("ab😀"), 3), units("ab…"));
    assert_eq!(
        compose(&units("w1-demo"), &units("ab😀"), 12),
        units("w1-demo: ab…")
    );
    assert_eq!(
        compose(&units("w1-demo"), &units("😀"), 10),
        units("w1-demo: …")
    );
}
