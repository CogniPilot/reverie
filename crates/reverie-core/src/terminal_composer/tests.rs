use super::{
    PromptEvidence,
    admission::{self, Refusal},
    body, claude_chip_holds_prompt, focused_prompt_evidence, placeholder_holds_prompt,
    prompt_evidence, turn_running,
};

const FOOT: &str = "qwen3-coder:30b default · ~/work";

#[test]
fn codex_accepts_the_matching_frame_with_crlf_capture_rows() {
    let border = format!("\x1b[38;2;128;128;128m{}", "─".repeat(120));
    for ending in ["\n", "\r\n"] {
        let pane = format!(
            "{border}\n\x1b[1m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m\n{border}\n{FOOT}\n"
        )
        .replace('\n', ending);
        assert_eq!(body(&pane, "›").as_deref(), Some(""), "{ending:?}");
    }
}

#[test]
fn codex_crlf_frame_keeps_drafts_and_refuses_mismatched_rows() {
    let border = "\x1b[38;5;244m────────";
    let pane = format!("{border}\r\n› draft ─\r\n  wrapped draft\r\n{border}\r\n{FOOT}\r\n");
    assert_eq!(
        body(&pane, "›").as_deref(),
        Some("draft ─\r\n  wrapped draft")
    );
    for top in [
        "────────",
        "\x1b[38;5;244m───────",
        "\x1b[38;5;244m────────\r",
    ] {
        let pane = format!("{top}\r\n›\r\n{border}\r\n{FOOT}\r\n");
        assert_ne!(body(&pane, "›").as_deref(), Some(""));
    }
}

#[test]
fn codex_requires_one_footer_and_keeps_literal_rules_and_glyphs() {
    let pane = format!("› hello\n  › there\n───\n{FOOT}");
    assert_eq!(body(&pane, "›").as_deref(), Some("hello\n  › there\n───"));
    assert_eq!(body(&format!("{pane}\n{FOOT}"), "›"), None);
    assert_eq!(body("› looks idle", "›"), None);
    let dim = format!("› \x1b[2mA hint\x1b[22m\n{FOOT}");
    assert_eq!(body(&dim, "›").as_deref(), Some(""));
    let border = "\x1b[38;5;244m────";
    assert_eq!(
        body(&format!("{border}\n›\n{border}\n{FOOT}"), "›").as_deref(),
        Some("")
    );
}

#[test]
fn only_the_exact_codex_echo_style_resolves_a_double_glyph() {
    let pane = format!("\x1b[1;2m› echoed\n\x1b[0;1m› actual draft\n{FOOT}");
    assert_eq!(body(&pane, "›").as_deref(), Some("actual draft"));
    assert_eq!(body(&pane.replace("0;1m", "0;1;6;26m"), "›"), None);
    assert_eq!(
        body(&format!("› echoed\n› could be a draft\n{FOOT}"), "›"),
        None
    );
}

#[test]
fn claude_treats_only_a_ruled_faint_suggestion_as_empty() {
    let faint = "\x1b[39m❯ \x1b[7mx\x1b[2;27;38;5;246mample\x1b[39m\n──────";
    let link = "\x1b]8;;https://example.org\x07earlier\x1b]8;;\x07";
    assert_eq!(body(&format!("{link}\n{faint}"), "❯").as_deref(), Some(""));
    let plain = "❯ xample\n──────";
    assert_eq!(body(plain, "❯").as_deref(), Some("xample"));
    let unknown = format!("\x1b]8;;https://example.org\n{faint}");
    assert_eq!(body(&unknown, "❯").as_deref(), Some("xample"));
    let unruled = faint.replace("──────", "  ⏵⏵ mode");
    assert_eq!(body(&unruled, "❯").as_deref(), Some("xample"));
}

#[test]
fn wraps_and_paste_counters_preserve_the_complete_prompt() {
    assert_eq!(
        prompt_evidence("❯ one\n  two\n────", "one two", "❯", false),
        PromptEvidence::Present
    );
    assert_eq!(
        prompt_evidence("❯ one\n  two\n────", "one  two", "❯", false),
        PromptEvidence::Unverified
    );
    assert!(placeholder_holds_prompt(
        "[Pasted Content 2 chars] end",
        "🙂 end",
        false
    ));
    assert!(placeholder_holds_prompt(
        "[Pasted Content 1 chars] end",
        "🙂 end",
        false
    ));
    assert!(!placeholder_holds_prompt(
        "[Pasted Content 2 chars] end",
        "🙂 changed",
        true
    ));
    assert!(!placeholder_holds_prompt(
        "[Pasted Content 2 chars]",
        "🙂",
        false
    ));
    assert!(placeholder_holds_prompt(
        "[Pasted Content 4 chars]",
        "🙂",
        true
    ));
    assert_eq!(
        claude_chip_holds_prompt("[Pasted text #1 +3 lines]", "x\r\ny\nz\r\nlast", true),
        Some(true)
    );
}

#[test]
fn standalone_evidence_requires_the_cursor_and_visible_draft() {
    let claude = "❯ one\n  two\n────";
    assert_eq!(
        focused_prompt_evidence(claude, "one two", "❯", 1),
        PromptEvidence::Present
    );
    assert_eq!(
        focused_prompt_evidence(claude, "one two", "❯", 2),
        PromptEvidence::Unverified
    );
    assert_eq!(
        focused_prompt_evidence("❯ [Pasted Content 3 chars] two\n────", "one two", "❯", 0),
        PromptEvidence::Unverified,
    );
    let codex = format!("›\n{FOOT}\n");
    assert_eq!(
        focused_prompt_evidence(&codex, "one two", "›", 0),
        PromptEvidence::Empty
    );
    assert_eq!(
        focused_prompt_evidence(&codex, "one two", "›", 2),
        PromptEvidence::Unverified
    );
}

/// A Claude Code 2.1.346 pane in the shape of the 2026-12-19 stall captures,
/// with made-up names: a running turn, its spinner above the composer, and
/// no interrupt hint in the bottom rows.
fn claude_pane(status: &[&str], composer: &[&str]) -> String {
    let mut rows = vec![
        "\x1b[38;5;231m●\x1b[39m Earlier log line: Reading… (12s · fixture) from a tool".to_owned(),
        String::new(),
        "\x1b[38;5;231m●\x1b[39m Now the review. I'll find the post and the bundle.".to_owned(),
        String::new(),
    ];
    rows.extend(status.iter().map(|row| (*row).to_owned()));
    rows.push("\x1b[38;5;244m──────────────────────────────────────── Sam ─".to_owned());
    rows.extend(composer.iter().map(|row| (*row).to_owned()));
    rows.push("\x1b[38;5;244m────────────────────────────────────────────────".to_owned());
    rows.push("\x1b[39m  \x1b[38;5;246mOpus 5.5  in:73,638 out:173  ctx:18%\x1b[39m".to_owned());
    rows.push(
        "  \x1b[38;5;211m⏵⏵ bypass permissions on\x1b[38;5;246m (shift+tab to cycle)\x1b[39m"
            .to_owned(),
    );
    rows.join("\n")
}

const SPINNER: &str = "\x1b[38;5;174m✶\x1b[39m \x1b[38;5;174mBoogieing…\x1b[38;5;246m (55s · ↓\x1b[39m \x1b[38;5;246m3.0k tokens)\x1b[39m";
const TIP: &str = "\x1b[38;5;246m  ⎿ \u{a0}Tip: Use /btw to ask a side question without interrupting Claude\x1b[39m";
const GOAL_ACTIVE: &str =
    "                              \x1b[38;5;153m◎ /goal active (55s)\x1b[39m  ";
const DONE: &str = "\x1b[38;5;174m✻\x1b[39m Cogitated for 1m 2s · done 8:47 AM";
const COMPACTED: &str = "∷ Compacted while idle, before the prompt cache expired";
const EMPTY: &str = "\x1b[38;5;246m❯\u{a0}\x1b[7m \x1b[0m";
const GOAL_LINE: &str = "/goal Continue your Board work. Close only verified completions.";
const NOTICE: &str = "Reverie: 1 new. Room/message 0000aaaa-1111-4222-8333-444455556666/77778888-9999-4aaa-8bbb-ccccddddeeee. Run reverie agent chat read --unread -r 0000aaaa-1111-4222-8333-444455556666";

#[test]
fn a_running_turn_without_an_interrupt_hint_refuses_office_input() {
    // The office typed `/goal` into this pane mid-turn (2026-12-19): the hint-only
    // check admitted the turn once the composer read empty.
    let typed =
        "\x1b[38;5;246m❯\u{a0}\x1b[38;5;153m/goal\x1b[39m Continue your Board work.\x1b[7m \x1b[0m";
    for composer in [EMPTY, typed] {
        let busy = claude_pane(&[SPINNER, TIP, GOAL_ACTIVE], &[composer]);
        assert!(turn_running(&busy, "❯"));
        assert_eq!(
            admission::idle_refusal(Some(&busy), "❯"),
            Some(Refusal::Working)
        );
    }
    let idle = claude_pane(&[DONE, "", COMPACTED, ""], &[EMPTY]);
    assert!(!turn_running(&idle, "❯"));
    assert_eq!(admission::idle_refusal(Some(&idle), "❯"), None);
}

#[test]
fn composer_text_and_older_transcript_rows_are_not_a_turn() {
    // Text that reads like a busy line inside the composer, or high in the
    // transcript, says nothing about a turn now.
    let draft =
        "\x1b[38;5;246m❯\u{a0}\x1b[39mcompare Waiting… (12s · ↓ 1k tokens) and esc to interrupt";
    let idle = claude_pane(&[DONE, "", COMPACTED, ""], &[draft]);
    assert!(!turn_running(&idle, "❯"));
    let plain_draft = draft.replace(" and esc to interrupt", "");
    let idle = claude_pane(&[DONE, "", COMPACTED, ""], &[plain_draft.as_str()]);
    assert_eq!(
        admission::idle_refusal(Some(&idle), "❯"),
        Some(Refusal::ComposerNotEmpty)
    );
    let codex = format!("• answer\n\n• Working (2s • esc to interrupt)\n\n› \n\n{FOOT}");
    assert!(turn_running(&codex, "›"));
    assert!(!turn_running(&format!("• answer\n\n› \n\n{FOOT}"), "›"));
}

#[test]
fn a_pile_of_office_lines_reads_as_their_concatenation_only() {
    // Lines typed while Enter was withheld pile up without separators.
    let pile = format!("{GOAL_LINE}{NOTICE}{NOTICE}");
    let rows = [
        "\x1b[38;5;246m❯\u{a0}\x1b[38;5;153m/goal\x1b[39m Continue your Board work. Close only verified completions.Reverie: 1 new. Room/message"
            .to_owned(),
        "  0000aaaa-1111-4222-8333-444455556666/77778888-9999-4aaa-8bbb-ccccddddeeee. Run reverie agent chat read --unread -r".to_owned(),
        "  0000aaaa-1111-4222-8333-444455556666Reverie: 1 new. Room/message".to_owned(),
        "  0000aaaa-1111-4222-8333-444455556666/77778888-9999-4aaa-8bbb-ccccddddeeee. Run reverie agent chat read --unread -r".to_owned(),
        "  0000aaaa-1111-4222-8333-444455556666\x1b[7m \x1b[0m".to_owned(),
    ];
    let rows: Vec<_> = rows.iter().map(String::as_str).collect();
    let screen = claude_pane(&[DONE, "", COMPACTED, ""], &rows);
    assert!(!turn_running(&screen, "❯"));
    assert_eq!(
        prompt_evidence(&screen, &pile, "❯", false),
        PromptEvidence::Present
    );
    for part in [GOAL_LINE, NOTICE] {
        assert_eq!(
            prompt_evidence(&screen, part, "❯", false),
            PromptEvidence::Unverified
        );
    }
}

#[test]
fn a_dim_suggested_prompt_is_not_composer_text() {
    // Claude 2.1.346 drew `❯ ` and a dim suggestion in an empty composer
    // (2026-12-19); the office read the suggestion as text and withheld Enter.
    let suggestion = "\x1b[2mkeep going, stay responsive in reverie\x1b[0m";
    let empty = claude_pane(
        &[DONE, ""],
        &[&format!("\x1b[38;5;246m❯\u{a0}\x1b[39m{suggestion}")],
    );
    assert_eq!(body(&empty, "❯").as_deref(), Some(""));
    let cursor = claude_pane(
        &[DONE, ""],
        &["\x1b[38;5;246m❯\u{a0}\x1b[39m\x1b[7mk\x1b[0;2meep going, stay responsive\x1b[0m"],
    );
    assert_eq!(body(&cursor, "❯").as_deref(), Some(""));
    // Typed text, drawn in the default colour, with the rest of a suggestion
    // still dim after it: only the typed text is in the composer.
    let typed = claude_pane(
        &[DONE, ""],
        &[&format!(
            "\x1b[38;5;246m❯\u{a0}\x1b[39m{NOTICE_HEAD}\x1b[7m \x1b[0m\x1b[2m stay responsive\x1b[0m"
        )],
    );
    assert_eq!(body(&typed, "❯").as_deref(), Some(NOTICE_HEAD));
    assert_eq!(
        prompt_evidence(&typed, NOTICE_HEAD, "❯", false),
        PromptEvidence::Present
    );
    // Typed text in the default colour is never dropped, wrapped or not.
    let draft = claude_pane(
        &[DONE, ""],
        &[
            "\x1b[38;5;246m❯\u{a0}\x1b[39mkeep going, \x1b[1mstay\x1b[22m",
            "  responsive\x1b[7m \x1b[0m",
        ],
    );
    assert_eq!(
        body(&draft, "❯").as_deref(),
        Some("keep going, stay\n  responsive")
    );
}

#[test]
fn faint_text_the_reader_does_not_model_stays_composer_text() {
    let glyph = "\x1b[38;5;246m❯\u{a0}\x1b[39m";
    for composer in [
        "\x1b[1;2mkeep going\x1b[0m",                     // bold and faint
        "\x1b[2;41mkeep going\x1b[0m",                    // a background
        "\x1b[2myes\x1b[0m \x1b[7mc\x1b[0;2mheck\x1b[0m", // the cursor inside it
        "\x1b[2mkeep going\x1b[0m then typed",            // typed text after it
        "\x1b[2mkeep going\x1b[K\x1b[0m",                 // an escape that is not a style
    ] {
        let screen = claude_pane(&[DONE, ""], &[&format!("{glyph}{composer}")]);
        assert_ne!(body(&screen, "❯").as_deref(), Some(""), "{composer:?}");
    }
    let below = claude_pane(
        &[DONE, ""],
        &[&format!("{glyph}\x1b[2mkeep going\x1b[0m"), "  typed below"],
    );
    assert_ne!(body(&below, "❯").as_deref(), Some(""));
}

const NOTICE_HEAD: &str = "Reverie: new chat messages are waiting.";
