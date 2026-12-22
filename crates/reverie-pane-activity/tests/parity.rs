//! Replay the pane corpus through the Rust readers and require the verdicts the TypeScript
//! detectors gave (`apps/web/test/pane-activity-parity.test.ts` writes and pins both files).
use reverie_pane_activity::{
    activity::{awaits_workers, pane_working, signed_out_pane, watching_label},
    capacity::capacity_stall_line,
    cli_patterns::{CliScreenPatterns, load_stock},
    display_model::read_screen_model,
    first_run::{
        CrossAccountPolicy, FirstRunScanEnd, ScreenKey, ScreenReadOptions, ScreenReading,
        StartupScanView, is_trust_dialog_screen, name_provider_screen, read_provider_screen,
        read_startup_screen, screen_shape, shows_composer, shows_composer_row,
        trust_dialog_next_key,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Corpus {
    now: u64,
    frames: Vec<Frame>,
}

#[derive(Deserialize)]
struct Frame {
    id: String,
    cli: String,
    screen: String,
    cwd: Option<String>,
}

/// The scan the TypeScript side reads startup screens with: closed by its window, the pane
/// launched here and never at its composer, still answering.
struct ClosedLaunch;

impl StartupScanView for ClosedLaunch {
    fn active(&self) -> bool {
        false
    }
    fn end_reason(&self) -> Option<FirstRunScanEnd> {
        Some(FirstRunScanEnd::Window)
    }
    fn short_of_composer(&self) -> bool {
        true
    }
    fn answering(&self, _: &str, _: u64) -> bool {
        true
    }
}

fn reading(found: Option<ScreenReading>) -> Value {
    found.map_or(Value::Null, |found| {
        json!({ "id": found.screen.id, "key": found.key.map(ScreenKey::bytes), "live": found.live })
    })
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.0e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn startup(text: &str, now: u64, options: &ScreenReadOptions<'_>) -> Value {
    read_startup_screen(text, &ClosedLaunch, now, options).map_or(Value::Null, |status| {
        json!({
            "id": status.id,
            "label": status.label,
            "kind": status.kind.code(),
            "answering": status.answering,
            "shown": status.shown.code(),
            "resetAt": status.reset_at.map_or(Value::Null, number),
        })
    })
}

fn verdict(frame: &Frame, entry: &CliScreenPatterns, now: u64) -> Value {
    let text = frame.screen.as_str();
    let glyph = entry.prompt_glyph.as_deref();
    let options = ScreenReadOptions {
        composer_mark: entry.composer_ready_mark.as_deref(),
        composer_glyph: glyph,
        cross_account: CrossAccountPolicy::Copy,
    };
    let ask = ScreenReadOptions {
        cross_account: CrossAccountPolicy::Ask,
        ..options
    };
    json!({
        "id": frame.id,
        "working": pane_working(text, entry),
        "awaiting": awaits_workers(text, entry),
        "watching": entry.watching.as_ref().and_then(|rule| watching_label(Some(text), rule)),
        "model": entry.model.as_ref().and_then(|rule| read_screen_model(Some(text), rule, frame.cwd.as_deref())),
        "signedOut": signed_out_pane(Some(text)),
        "capacity": capacity_stall_line(Some(text), glyph.unwrap_or_default()),
        "screen": reading(read_provider_screen(text, &options)),
        "screenAsk": reading(read_provider_screen(text, &ask)),
        "named": reading(name_provider_screen(text, &options)),
        "showsComposer": shows_composer(text, entry.composer_ready_mark.as_deref()),
        "showsComposerRow": shows_composer_row(text, glyph),
        "startup": startup(text, now, &options),
        "trust": is_trust_dialog_screen(text),
        "trustKey": trust_dialog_next_key(text).map(ScreenKey::bytes),
        "shape": screen_shape(text),
    })
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

#[test]
fn rust_readers_give_every_typescript_verdict() {
    let corpus: Corpus = serde_json::from_str(&fixture("pane-frames.json")).expect("corpus");
    let expected: Vec<Value> =
        serde_json::from_str(&fixture("pane-verdicts.json")).expect("verdicts");
    let stock = load_stock().unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        corpus.frames.len(),
        expected.len(),
        "regenerate the verdicts"
    );
    let mut differences = Vec::new();
    for (frame, expected) in corpus.frames.iter().zip(&expected) {
        let entry = stock
            .iter()
            .find(|entry| entry.id == frame.cli)
            .unwrap_or_else(|| panic!("{} is not shipped", frame.cli));
        let actual = verdict(frame, entry, corpus.now);
        let (Value::Object(actual), Value::Object(expected)) = (&actual, expected) else {
            panic!("verdicts are objects");
        };
        for (key, want) in expected {
            let got = actual.get(key).unwrap_or(&Value::Null);
            if got != want {
                differences.push(format!("{} {key}: rust {got}, typescript {want}", frame.id));
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[test]
fn the_corpus_covers_every_shipped_cli() {
    let corpus: Corpus = serde_json::from_str(&fixture("pane-frames.json")).expect("corpus");
    for entry in load_stock().expect("stock") {
        assert!(
            corpus.frames.iter().any(|frame| frame.cli == entry.id),
            "{} has frames",
            entry.id
        );
    }
}
