use super::*;
use crate::office_sessions::transcripts::observations::{object, text};
use reverie_contracts::js_json::Value;

fn project(input: &str, full: bool) -> Object {
    from_units(input.encode_utf16().collect(), full)
}

fn field(row: &Object, key: &str) -> String {
    String::from_utf16(text(row.get(key)).unwrap()).unwrap()
}

fn blocks(row: &Object) -> Vec<(String, String, String)> {
    let Some(Value::Array(messages)) = row.get("messages") else {
        panic!("full context must include messages");
    };
    messages
        .iter()
        .map(|message| {
            let block = object(Some(message)).unwrap();
            (
                field(block, "kind"),
                field(block, "role"),
                field(block, "text"),
            )
        })
        .collect()
}

#[test]
fn transcript_files_take_precedence_and_deepseek_uses_the_local_decoder_only() {
    assert_eq!(source("codex", true, Some("codex-rollout")), Source::Codex);
    assert_eq!(
        source("deepseek", true, Some("deepseek-zstd")),
        Source::DeepSeek
    );
    assert_eq!(
        source("deepseek", false, Some("deepseek-zstd")),
        Source::Pane
    );
    assert_eq!(source("claude", true, Some("claude-jsonl")), Source::Claude);
    assert_eq!(source("shell", false, None), Source::Claude);
    assert_eq!(
        source("custom", true, Some("deepseek-zstd")),
        Source::DeepSeek
    );
    assert_eq!(source("custom", false, None), Source::Claude);
    for mode in ["gemini", "pi", "opencode", "antigravity", "grok"] {
        assert_eq!(source(mode, true, None), Source::Pane);
    }
}

#[test]
fn prompt_indentation_precedes_dividers_and_tool_markers() {
    let row = project(
        "╭─────╮\n│ model: test │\n╰─────╯\n› task\n  - detail\n  ──────────\n  › literal\n• Ran check\n\n  └ ok\n• Created a file\n› waiting",
        true,
    );
    let rows = blocks(&row);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].0, "prompt");
    assert_eq!(rows[0].1, "user");
    assert_eq!(rows[0].2, "task\n- detail\n──────────\n› literal");
    assert_eq!(rows[1].0, "tool");
    assert_eq!(rows[1].2, "• Ran check\n\n  └ ok");
    assert_eq!(rows[2].1, "assistant");
    assert_eq!(rows[3].0, "prompt");
    assert_eq!(field(&row, "text"), "• Created a file");
}

#[test]
fn preserves_markdown_and_wraps_prose_without_merging_activity() {
    let input = "› request\n• Calling build\n  output\nA sentence\ncontinued here.\n\n# Heading\n1. entry\n    code\n--- Worked for 2s ---\n• Thinking";
    let row = project(input, true);
    let rows = blocks(&row);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1].0, "tool");
    assert_eq!(
        rows[2].2,
        "A sentence continued here.\n\n# Heading\n1. entry\ncode"
    );
    assert_eq!(rows[3].2, "Worked for 2s\n• Thinking");
    let brief = project(input, false);
    assert_eq!(field(&brief, "text"), rows[2].2);
    assert!(brief.get("messages").is_none());
    assert_eq!(brief.get("hasContext"), Some(&Value::Bool(true)));
}

#[test]
fn empty_status_and_prompt_only_recordings_do_not_invent_an_answer() {
    let empty = from_recording(None, true);
    assert!(blocks(&empty).is_empty());
    assert_eq!(empty.get("hasContext"), Some(&Value::Bool(false)));
    for input in ["› waiting", "Tip: keys\nContext 50% left", "• Called tool"] {
        let row = project(input, false);
        assert_eq!(row.get("hasContext"), Some(&Value::Bool(true)));
        assert_eq!(field(&row, "text"), "");
    }
}

#[test]
fn keeps_utf16_units_across_terminal_controls_crlf_and_snapshot_replacement() {
    let mut original = "› query\r\n\x1b[31mhello\x1b[0m\x1b]0;title\x07\r\x1bPhidden\x1b\\world"
        .encode_utf16()
        .collect::<Vec<_>>();
    original.push(0xd800);
    let mut buffer = TerminalBuffer::new(1000, 900);
    buffer.append(&original);
    let snapshot = buffer.clone();
    buffer.replace(&[70]);
    let row = from_recording(Some(&snapshot), false);
    let mut expected: Vec<u16> = "hello world".encode_utf16().collect();
    expected.push(0xd800);
    assert_eq!(text(row.get("text")).unwrap(), expected);
    assert_eq!(field(&from_recording(Some(&buffer), false), "text"), "F");
}

#[test]
fn long_dividers_and_unterminated_sequences_preserve_answer_text() {
    let line = format!("{}>", "-".repeat(100_000));
    let row = project(&format!("› request\n{line}"), true);
    assert_eq!(field(&row, "text"), line);
    assert_eq!(blocks(&row).len(), 2);
    let row = project("› request\n\x1b]unterminated\x1b[0m", false);
    assert_eq!(field(&row, "text"), "]unterminated");
}

#[test]
#[ignore = "CI timing for terminal response parsing and serialization"]
fn pane_response_reads_stay_under_one_second() {
    use std::time::{Duration, Instant};
    const TURNS: usize = 2048;
    const SAMPLES: usize = 21;
    let turn = "› Check the result\n• Ran tests\n  └ ok\n─ Worked for 2s ───\n\x1b[32mAll checks passed.\x1b[0m\r\n";
    let input: Vec<_> = (turn.repeat(TURNS) + "› follow up")
        .encode_utf16()
        .collect();
    let mut buffer = TerminalBuffer::new(input.len(), input.len());
    buffer.append(&input);
    let mut slowest = Duration::ZERO;
    println!("\n| Response | UTF-16 units | Samples | Median ms | P95 ms | Max ms |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: |");
    for (view, full) in [("latest", false), ("full", true)] {
        let mut times = [Duration::ZERO; SAMPLES];
        for time in &mut times {
            let start = Instant::now();
            let snapshot = buffer.clone();
            let result = Value::Object(from_recording(Some(&snapshot), full));
            let mut wire = String::new();
            reverie_contracts::js_json::stringify(&result, &mut wire);
            *time = start.elapsed();
            let row = object(Some(&result)).unwrap();
            assert_eq!(field(row, "text"), "All checks passed.");
            assert!(wire.contains("All checks passed."));
            if full {
                let Some(Value::Array(messages)) = row.get("messages") else {
                    panic!("missing full conversation");
                };
                assert_eq!(messages.len(), 4 * TURNS + 1);
            } else {
                assert!(row.get("messages").is_none());
            }
        }
        times.sort_unstable();
        let ms = |time: Duration| time.as_secs_f64() * 1000.0;
        let max = times[SAMPLES - 1];
        slowest = slowest.max(max);
        println!(
            "| {view} | {} | {SAMPLES} | {:.3} | {:.3} | {:.3} |",
            buffer.len(),
            ms(times[SAMPLES / 2]),
            ms(times[(95 * SAMPLES).div_ceil(100) - 1]),
            ms(max)
        );
    }
    assert!(
        slowest <= Duration::from_secs(1),
        "slowest response took {slowest:?}"
    );
}
