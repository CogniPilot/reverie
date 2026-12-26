use super::*;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn step(filter: &mut LiveTerminalFilter, policy: ControlPolicy, text: &str) -> LiveTerminalOutput {
    filter.feed(&units(text), policy)
}

fn parsed(text: &str, changes: &[bool]) -> LiveTerminalOutput {
    LiveTerminalOutput::Filtered {
        text: units(text),
        mouse_tracking_changes: changes.to_vec(),
    }
}

#[test]
fn fragmented_csi_is_removed_without_losing_text_or_mouse_modes() {
    let mut filter = LiveTerminalFilter::default();
    let policy = ControlPolicy::Full;
    assert_eq!(
        step(&mut filter, policy, "prefix\x1b[?10"),
        parsed("prefix", &[])
    );
    assert_eq!(
        step(&mut filter, policy, "02hbody\x1b[3"),
        parsed("body", &[true])
    );
    assert!(filter.mouse_tracking());
    assert_eq!(step(&mut filter, policy, "J\x1b"), parsed("", &[]));
    assert_eq!(
        step(&mut filter, policy, "[?1001l\x1b[?1002l"),
        parsed("", &[false])
    );
    assert_eq!(
        step(&mut filter, policy, "\x1b[?"),
        LiveTerminalOutput::Deferred
    );
    assert_eq!(
        step(&mut filter, policy, "1049h\x1b[2Jdone"),
        parsed("\x1b[2Jdone", &[])
    );
    assert!(!filter.mouse_tracking());
}

#[test]
fn tracking_changes_keep_the_order_and_ignore_encoding_or_unrelated_disables() {
    let mut filter = LiveTerminalFilter::default();
    let raw = "\x1b[?1006h\x1b[?1002h\x1b[?1002h\x1b[?1000l\x1b[?1001h\x1b[?1002l\x1b[?1001l";
    assert_eq!(
        step(&mut filter, ControlPolicy::Full, raw),
        parsed("", &[true, false])
    );
    assert!(!filter.mouse_tracking());
}

#[test]
fn mux_and_direct_pty_policies_leave_only_the_intended_controls() {
    let raw = "a\x1b[?1049h\x1b[3J\x1b[?1002h\x1b[?1004hb";
    for (mode, mux, text, tracking) in [
        ("preserve", false, raw, false),
        (
            "strip-mux-only",
            true,
            "a\x1b[3J\x1b[?1002h\x1b[?1004hb",
            false,
        ),
        ("strip-mux-and-mouse", false, raw, false),
        ("strip-mux-and-mouse", true, "a\x1b[3J\x1b[?1004hb", true),
        ("strip-full", false, "a\x1b[?1004hb", true),
    ] {
        let mut filter = LiveTerminalFilter::default();
        let policy = ControlPolicy::for_cli(Some(mode), mux);
        let mut replay = units(raw);
        policy.strip(&mut replay);
        assert_eq!(replay, units(text));
        let expected = if text == raw {
            LiveTerminalOutput::Original
        } else {
            parsed(text, if tracking { &[true] } else { &[] })
        };
        assert_eq!(step(&mut filter, policy, raw), expected);
        assert_eq!(filter.mouse_tracking(), tracking);
    }
}

#[test]
fn a_new_pane_starts_without_an_old_mouse_mode_or_partial_sequence() {
    let mut filter = LiveTerminalFilter::default();
    assert_eq!(
        step(&mut filter, ControlPolicy::Full, "\x1b[?1003h\x1b[?10"),
        parsed("", &[true])
    );
    assert!(filter.reset());
    assert!(!filter.mouse_tracking());
    assert!(!filter.reset());
    assert_eq!(
        step(&mut filter, ControlPolicy::Full, "49h"),
        LiveTerminalOutput::Original
    );
}

#[test]
fn preserved_controls_leave_unpaired_surrogates_and_non_csi_tails_intact() {
    let mut filter = LiveTerminalFilter::default();
    let text = [0xd800, ESC, 91, 63, 49, 50, 51, 52, 53];
    assert_eq!(
        filter.feed(&text, ControlPolicy::Full),
        LiveTerminalOutput::Filtered {
            text: text.to_vec(),
            mouse_tracking_changes: Vec::new()
        }
    );
    assert_eq!(
        step(&mut filter, ControlPolicy::Full, "plain"),
        LiveTerminalOutput::Original
    );
}
