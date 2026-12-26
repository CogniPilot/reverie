use super::{ascii_prefix, remove_matching};

const FOCUS: &[&[u8]] = &[b"\x1b[?1004h", b"\x1b[?1004l", b"\x1b[I", b"\x1b[O"];
const MAX_FOCUS_PREFIX: usize = b"\x1b[?1004h".len() - 1;

/// Keep incomplete focus controls with the output stream they came from.
#[derive(Default)]
pub struct TerminalFocusFilter<Unit> {
    pending: Vec<Unit>,
}

impl<Unit: Copy + Eq + From<u8>> TerminalFocusFilter<Unit> {
    pub fn feed(&mut self, mut text: Vec<Unit>, strip_form_feed: bool) -> Vec<Unit> {
        if !self.pending.is_empty() {
            self.pending.append(&mut text);
            text = self.take_pending();
        }
        if let Some(start) = partial_suffix(&text) {
            self.pending = text.split_off(start);
        }
        if strip_form_feed {
            text.retain(|unit| *unit != Unit::from(b'\x0c'));
        }
        remove_matching(&mut text, |rest| {
            FOCUS
                .iter()
                .find(|sequence| ascii_prefix(rest, sequence))
                .map(|sequence| sequence.len())
        });
        text
    }

    pub fn take_pending(&mut self) -> Vec<Unit> {
        std::mem::take(&mut self.pending)
    }
}

impl TerminalFocusFilter<u8> {
    pub fn feed_utf8(&mut self, text: String, strip_form_feed: bool) -> String {
        let output = self.feed(text.into_bytes(), strip_form_feed);
        String::from_utf8(output)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
    }
}

fn partial_suffix<Unit: Copy + Eq + From<u8>>(text: &[Unit]) -> Option<usize> {
    let start = text.len().saturating_sub(MAX_FOCUS_PREFIX);
    let offset = start
        + text[start..]
            .iter()
            .rposition(|unit| *unit == Unit::from(b'\x1b'))?;
    let suffix = &text[offset..];
    FOCUS
        .iter()
        .any(|sequence| {
            sequence.len() > suffix.len() && ascii_prefix(suffix, &sequence[..suffix.len()])
        })
        .then_some(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_focus_controls_split_at_every_position() {
        for control in FOCUS {
            for split in 1..control.len() {
                let mut filter = TerminalFocusFilter::default();
                assert!(filter.feed(control[..split].to_vec(), false).is_empty());
                let mut next = control[split..].to_vec();
                next.extend_from_slice(b"\x1b[32mvisible");
                assert_eq!(filter.feed(next, false), b"\x1b[32mvisible");
            }
        }
    }

    #[test]
    fn preserves_lone_utf16_units_and_applies_form_feed_policy() {
        let mut filter = TerminalFocusFilter::default();
        assert_eq!(
            filter.feed(vec![0xd800_u16, 12, 27, 91], false),
            [0xd800, 12]
        );
        assert_eq!(filter.feed(vec![79, 12, 0xdc00, 27], true), [0xdc00]);
        assert_eq!(filter.take_pending(), [27]);
    }
}
