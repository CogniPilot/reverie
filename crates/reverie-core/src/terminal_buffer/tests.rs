use super::*;

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn claude_startup_trims_complete_prefix_sequences_across_blocks() {
    let mut buffer = TerminalBuffer::new(BLOCK_UNITS * 3, BLOCK_UNITS * 2);
    buffer.append(&vec![0x20; BLOCK_UNITS - 1]);
    buffer.append(&utf16("\x1b[?25h\u{feff}\x1b[2J\n"));
    let before_prompt = buffer.len();
    assert!(!buffer.trim_claude_startup());
    assert_eq!(buffer.len(), before_prompt);
    let content = [0x276f, 0x20, 0xd800, 0x1b, b'[' as u16];
    buffer.append(&content);
    let snapshot = buffer.clone();
    assert!(buffer.trim_claude_startup());
    assert_eq!(buffer.tail(buffer.len()), content);
    assert_eq!(snapshot.len(), before_prompt + content.len());
}

#[test]
fn claude_startup_keeps_other_controls_and_non_ecmascript_whitespace() {
    for content in ["\x1b[1;2 ❯", "\u{85}❯", "\x1b]0;x\x07❯"] {
        let mut buffer = TerminalBuffer::new(60, 30);
        buffer.append(&utf16(" \x1b[?25h\n"));
        buffer.append(&utf16(content));
        assert!(buffer.trim_claude_startup());
        assert_eq!(buffer.tail(60), utf16(content));
    }
}

#[test]
fn appends_replaces_and_clears_exact_utf16() {
    let mut buffer = TerminalBuffer::new(20, 12);
    buffer.append(&utf16("hé"));
    buffer.append(&[]);
    buffer.append(&[0xd83d]);
    buffer.append(&[0xde42, 0, 0xd800]);
    assert_eq!(buffer.len(), 6);
    assert_eq!(buffer.tail(5), [0xe9, 0xd83d, 0xde42, 0, 0xd800]);
    assert!(buffer.tail(0).is_empty());
    buffer.replace(&utf16("next"));
    assert_eq!(buffer.tail(20), utf16("next"));
    buffer.clear();
    assert!(buffer.is_empty());
    assert!(buffer.tail(5).is_empty());
}

#[test]
fn stores_ascii_compactly_and_only_widens_the_affected_block() {
    let mut buffer = TerminalBuffer::new(BLOCK_UNITS * 3, BLOCK_UNITS * 2);
    buffer.append(&vec![0x41; BLOCK_UNITS + 2]);
    buffer.append(&[0xde42]);
    assert_eq!(buffer.blocks.len(), 2);
    assert!(matches!(buffer.blocks[0].units.as_ref(), Units::Compact(_)));
    assert!(matches!(buffer.blocks[1].units.as_ref(), Units::Wide(_)));
    assert_eq!(buffer.tail(4), [0x41, 0x41, 0x41, 0xde42]);
}

#[test]
fn an_async_replay_snapshot_keeps_the_recording_it_observed() {
    let mut buffer = TerminalBuffer::new(BLOCK_UNITS * 2, BLOCK_UNITS);
    buffer.append(&vec![0x41; BLOCK_UNITS + 2]);
    let snapshot = buffer.clone();
    assert!(Arc::ptr_eq(
        &buffer.blocks[1].units,
        &snapshot.blocks[1].units
    ));
    buffer.append(&[0x4e16, 0x754c]);
    assert!(Arc::ptr_eq(
        &buffer.blocks[0].units,
        &snapshot.blocks[0].units
    ));
    assert!(!Arc::ptr_eq(
        &buffer.blocks[1].units,
        &snapshot.blocks[1].units
    ));
    buffer.clear();
    assert_eq!(snapshot.tail(2), utf16("AA"));
    assert_eq!(snapshot.len(), BLOCK_UNITS + 2);
}

#[test]
fn expiry_keeps_the_old_and_new_suffix_across_blocks() {
    let mut buffer = TerminalBuffer::new(BLOCK_UNITS * 3, BLOCK_UNITS + 5);
    for label in [b'a', b'b', b'c'] {
        buffer.append(&vec![u16::from(label); BLOCK_UNITS]);
    }
    buffer.append(&utf16("xyz"));
    assert_eq!(buffer.len(), BLOCK_UNITS + 5);
    assert_eq!(buffer.tail(BLOCK_UNITS + 5)[..3], utf16("bbc"));
    assert_eq!(buffer.tail(6), utf16("cccxyz"));
    assert!(buffer.blocks.len() <= 3);
}

#[test]
fn aligns_a_trim_inside_the_search_window_without_dropping_a_leading_lf() {
    let mut buffer = TerminalBuffer::new(10, 6);
    buffer.append(&utf16("old-data\nxyz"));
    assert_eq!(buffer.tail(10), utf16("xyz"));
    buffer.replace(&utf16("discard\nabcde"));
    assert_eq!(buffer.tail(10), utf16("\nabcde"));

    let mut large = TerminalBuffer::new(5000, 4600);
    let mut text = utf16(&"x".repeat(5001));
    text[401 + LINE_SEARCH_UNITS] = 10;
    large.append(&text);
    assert_eq!(large.len(), 4600);
}

#[test]
fn oversized_writes_allocate_only_the_retained_blocks() {
    let mut buffer = TerminalBuffer::new(100, 50);
    buffer.append(&vec![0x41; 250_000]);
    assert_eq!(buffer.len(), 50);
    assert_eq!(buffer.blocks.len(), 1);
    assert_eq!(buffer.tail(70), vec![0x41; 50]);
    let mut inconsistent = TerminalBuffer::new(8, 256);
    inconsistent.append(&utf16("123456789"));
    assert_eq!(inconsistent.tail(10), utf16("23456789"));
}

#[test]
fn repeated_mixed_appends_match_contiguous_history() {
    let mut buffer = TerminalBuffer::new(18_500, 11_250);
    let mut reference = Vec::new();
    let mut seed = 253u32;
    for index in 0..70 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let mut input = vec![u16::from(b'x'); ((seed >> 16) % 2300 + 10) as usize];
        input[4] = if index % 9 == 0 { 0xd800 } else { 10 };
        buffer.append(&input);
        reference.extend_from_slice(&input);
        if reference.len() > 18_500 {
            let excess = reference.len() - 11_250;
            reference.drain(..excess);
            let prefix = line_boundary_discard(reference.iter().copied());
            reference.drain(..prefix);
        }
        for limit in [1, 300, 9510, 20_000] {
            assert_eq!(
                buffer.tail(limit),
                reference[reference.len().saturating_sub(limit)..]
            );
        }
    }
}
