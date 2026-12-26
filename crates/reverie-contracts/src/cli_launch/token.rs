//! Shared launch token patterns and POSIX quoting for the configured renderer.

fn ascii_word(units: &[u16], accepts: impl Fn(u8) -> bool) -> bool {
    !units.is_empty()
        && units
            .iter()
            .copied()
            .all(|unit| u8::try_from(unit).is_ok_and(&accepts))
}

fn is_id(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_dotted(byte: u8) -> bool {
    is_id(byte) || byte == b'.'
}

pub fn matches(pattern: &str, units: &[u16]) -> bool {
    match pattern {
        "model" => ascii_word(units, |byte| is_dotted(byte) || byte == b'/'),
        "model-claude" => ascii_word(units, |byte| is_dotted(byte) || matches!(byte, b'[' | b']')),
        "model-pi" => ascii_word(units, |byte| is_dotted(byte) || matches!(byte, b'/' | b':')),
        "id" => ascii_word(units, is_id),
        "id-dotted" => ascii_word(units, is_dotted),
        "uuid" => ascii_word(units, |byte| {
            byte.is_ascii_digit() || matches!(byte, b'a'..=b'f' | b'-')
        }),
        "slug" => ascii_word(units, |byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
        }),
        "path-segment" => {
            units
                .first()
                .and_then(|unit| u8::try_from(*unit).ok())
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
                && ascii_word(units, is_dotted)
        }
        "config-kv" => units
            .iter()
            .position(|unit| *unit == b'=' as u16)
            .is_some_and(|at| {
                ascii_word(&units[..at], is_dotted) && ascii_word(&units[at + 1..], is_dotted)
            }),
        "tool-list" => {
            !units.is_empty()
                && units.iter().all(|&unit| {
                    !u8::try_from(unit).is_ok_and(|byte| b";&|$\x60\\{}<>'\"[]\n\r".contains(&byte))
                })
        }
        _ => false,
    }
}

pub(super) fn bare(units: &[u16]) -> bool {
    ascii_word(units, |byte| is_dotted(byte) || b":@=+/,".contains(&byte))
}

pub(super) fn write_token(units: &[u16], quote: &[u16], out: &mut Vec<u16>) {
    if super::equals(quote, "double") {
        write_double(units, out);
    } else if super::equals(quote, "single") || !bare(units) {
        write_single(units, out);
    } else {
        out.extend_from_slice(units);
    }
}

pub(super) fn write_double(units: &[u16], out: &mut Vec<u16>) {
    out.push(b'"' as u16);
    for &unit in units {
        if u8::try_from(unit).is_ok_and(|byte| b"$\x60\"\\".contains(&byte)) {
            out.push(b'\\' as u16);
        }
        out.push(unit);
    }
    out.push(b'"' as u16);
}

pub(super) fn write_single(units: &[u16], out: &mut Vec<u16>) {
    out.push(b'\'' as u16);
    for &unit in units {
        if unit == b'\'' as u16 {
            out.extend([b'\'' as u16, b'\\' as u16, b'\'' as u16]);
        }
        out.push(unit);
    }
    out.push(b'\'' as u16);
}
