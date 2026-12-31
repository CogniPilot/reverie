//! Strip terminal controls in the viewer's established order. Work on the
//! original code units so that trimming a recording inside a surrogate pair
//! does not rewrite the retained text.
const ESC: u16 = 0x1b;
const BEL: u16 = 7;

pub(super) fn recording(mut units: Vec<u16>) -> Vec<u16> {
    if units.contains(&ESC) {
        strip(&mut units, csi);
        strip(&mut units, |rest| string_command(rest, true));
        strip(&mut units, |rest| string_command(rest, false));
        strip(&mut units, charset);
        strip(&mut units, |rest| {
            let byte = u8::try_from(*rest.first()?).ok()?;
            b"><=78cDEHM".contains(&byte).then_some(1)
        });
    }
    let mut written = 0;
    let mut carriage = false;
    for index in 0..units.len() {
        let unit = units[index];
        if matches!(unit, 0..=8 | 11 | 12 | 14..=31 | 127) {
            continue;
        }
        if unit != 10 || !carriage {
            units[written] = if unit == 13 { 10 } else { unit };
            written += 1;
        }
        carriage = unit == 13;
    }
    units.truncate(written);
    units
}

fn strip(units: &mut Vec<u16>, command_len: impl Fn(&[u16]) -> Option<usize>) {
    let mut next = 0;
    let mut written = 0;
    while let Some(unit) = units.get(next).copied() {
        next += 1;
        if unit == ESC
            && let Some(skip) = command_len(&units[next..])
        {
            next += skip;
            continue;
        }
        units[written] = unit;
        written += 1;
    }
    units.truncate(written);
}

fn csi(rest: &[u16]) -> Option<usize> {
    let body = rest.strip_prefix(&[u16::from(b'[')])?;
    let params = body
        .iter()
        .take_while(|&&v| matches!(v, 0x30..=0x3f))
        .count();
    let extra = body[params..]
        .iter()
        .take_while(|&&v| matches!(v, 0x20..=0x2f))
        .count();
    matches!(*body.get(params + extra)?, 0x40..=0x7e).then_some(params + extra + 2)
}

fn string_command(rest: &[u16], osc: bool) -> Option<usize> {
    let byte = u8::try_from(*rest.first()?).ok()?;
    let recognized = if osc {
        byte == b']'
    } else {
        b"PX^_".contains(&byte)
    };
    if !recognized {
        return None;
    }
    let end = 1 + rest[1..]
        .iter()
        .position(|&v| v == ESC || (osc && v == BEL))?;
    if rest[end] == BEL {
        return Some(end + 1);
    }
    (rest.get(end + 1) == Some(&0x5c)).then_some(end + 2)
}

fn charset(rest: &[u16]) -> Option<usize> {
    let byte = u8::try_from(*rest.first()?).ok()?;
    if !b"NO()".contains(&byte) {
        return None;
    }
    Some(
        if matches!(rest.get(1).copied(), Some(0x41..=0x5a | 0x30..=0x39)) {
            2
        } else {
            1
        },
    )
}
