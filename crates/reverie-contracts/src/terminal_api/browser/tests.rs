use super::*;
use crate::{
    js_json::Value,
    terminal_api::{MAX_INPUT_UNITS, ResizeViewport},
};

#[test]
fn output_joins_split_surrogates_and_escapes_lone_units_and_controls() {
    let mut batch = OutputBatch::default();
    assert_eq!(batch.flush(), None);
    assert_eq!(batch.append(&[0xd83d]), None);
    assert_eq!(batch.append(&[0xde00, 0xd800, 0x0a, 0, 0x22]), None);
    assert_eq!(
        batch.flush().as_deref(),
        Some(r#"{"t":"o","d":"\u001b[?2026h😀\ud800\n\u0000\"\u001b[?2026l"}"#),
    );
    assert_eq!(batch.flush(), None);
}

#[test]
fn output_flushes_above_the_utf16_threshold_and_drops_a_discarded_batch() {
    let mut batch = OutputBatch::default();
    let units: Vec<u16> = "😀".repeat(8192).encode_utf16().collect();
    assert_eq!(batch.append(&units), None);
    let frame = batch.append(&[b'!' as u16]).unwrap();
    let Value::Object(fields) = js_json::parse(&frame, 2).unwrap() else {
        panic!("output frame must be an object");
    };
    let expected: Vec<u16> = SYNC_START
        .encode_utf16()
        .chain(units)
        .chain("!".encode_utf16())
        .chain(SYNC_END.encode_utf16())
        .collect();
    assert_eq!(fields.get("d"), Some(&Value::String(expected)));
    assert_eq!(batch.flush(), None);
    assert_eq!(batch.append(&[b'x' as u16]), None);
    batch.discard();
    assert_eq!(batch.flush(), None);
}

#[test]
fn keystrokes_preserve_the_original_code_units_and_optional_delivery_tag() {
    let Some(ClientFrame::Input(Input::Keystrokes(input))) = parse(
        r#"{"t":"i","d":"old","d":"\ud800\u0000a","cid":"tab","seq":9007199254740991,"useMux":false}"#,
    ) else {
        panic!("keystrokes expected");
    };
    assert_eq!(input.data, [0xd800, 0, b'a' as u16]);
    assert_eq!(input.client_id.unwrap(), [116, 97, 98]);
    assert_eq!(input.seq, Some(9_007_199_254_740_991));
    assert_eq!(input.use_mux, Some(false));
}

#[test]
fn invalid_delivery_metadata_holds_the_original_tag_when_it_is_usable() {
    for (fields, seq) in [
        (r#""seq":9007199254740992"#, None),
        (r#""seq":null"#, None),
        (r#""seq":7,"cid":false"#, Some(7)),
        (r#""seq":8,"useMux":null"#, Some(8)),
    ] {
        let frame = format!(r#"{{"t":"i","d":"payload",{fields}}}"#);
        assert!(matches!(
            parse(&frame),
            Some(ClientFrame::Input(Input::Held { seq: parsed })) if parsed == seq,
        ));
    }
    assert!(parse(r#"{"t":"i","d":42}"#).is_none());
}

#[test]
fn oversized_input_keeps_the_wire_rejection_even_for_an_out_of_range_sequence() {
    let text = "😀".repeat(MAX_INPUT_UNITS / 2);
    let within = format!(r#"{{"t":"i","d":"{text}"}}"#);
    assert!(matches!(
        parse(&within),
        Some(ClientFrame::Input(Input::Keystrokes(_)))
    ));
    let oversized = format!(r#"{{"t":"i","d":"{text}a","seq":-5,"useMux":null}}"#);
    assert!(matches!(
        parse(&oversized),
        Some(ClientFrame::Input(Input::TooLarge { seq: Some(-5.0) })),
    ));
}

#[test]
fn resize_uses_the_terminal_dimensions_and_accepts_only_a_boolean_force() {
    let Some(ClientFrame::Resize(resize)) =
        parse(r#"{"t":"z","c":500,"r":200,"v":"tablet","f":1}"#)
    else {
        panic!("resize request expected");
    };
    assert_eq!((resize.cols, resize.rows), (500, 200));
    assert!(matches!(resize.viewport_type, ResizeViewport::Tablet));
    assert!(!resize.force);
    for frame in [
        r#"{"t":"z","c":501,"r":200}"#,
        r#"{"t":"z","c":80.1,"r":24}"#,
        "[",
    ] {
        assert!(parse(frame).is_none());
    }
}
