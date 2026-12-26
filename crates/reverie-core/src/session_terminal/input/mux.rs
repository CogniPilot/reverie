//! Prepare the existing mux input intent before running any composer effects.
use crate::chat_message::whitespace;

pub struct MuxIntent {
    pub text: Vec<u16>,
    pub enter: bool,
}

pub fn prepare(input: &[u16], opencode: bool, idle_only: bool, gated: bool) -> Option<MuxIntent> {
    let enter = input.contains(&13);
    let mut text: Vec<_> = input
        .iter()
        .copied()
        .filter(|unit| !matches!(unit, 10 | 13))
        .collect();
    let end = text
        .iter()
        .rposition(|&unit| !whitespace(unit))
        .map_or(0, |last| last + 1);
    text.truncate(end);
    // Gated writes need an Enter boundary. OpenCode can guard that key directly,
    // but its composer has no idle-only admission check.
    if (idle_only || gated) && (!enter || (opencode && idle_only) || (!opencode && text.is_empty()))
    {
        return None;
    }
    Some(MuxIntent { text, enter })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intent_preserves_leading_space_and_utf16_while_trimming_the_submission() {
        let intent = prepare(&[32, 0xd800, 10, 65, 0xfeff, 13], false, true, false).unwrap();
        assert_eq!(intent.text, [32, 0xd800, 65]);
        assert!(intent.enter);
        assert!(prepare(&[13], false, false, true).is_none());
        assert!(prepare(&[13], true, false, true).is_some());
        assert!(prepare(&[65, 13], true, true, false).is_none());
        assert!(prepare(&[65], true, false, true).is_none());
    }
}
