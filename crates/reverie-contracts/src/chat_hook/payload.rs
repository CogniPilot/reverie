//! The blocks a hook payload leads with: at most one room briefing, then the waiting notices, oldest
//! first. Lengths are UTF-16 code units, as the console, the CLI and the generated hook count them.
use super::OwedNotice;
use crate::pane_text::quote_javascript;
use serde::Serialize;

/// The whole hook payload a member's turn summary may use.
pub const TURN_SUMMARY_MAX_UNITS: usize = 3000;
/// The room always reserved for the oldest notice, so a briefing cannot starve it.
pub const NOTICE_PART_UNITS: usize = 800;
const NOTICE_MORE: &str = " (continued in your next turn)";
/// Closes a quoted string cut at [`quoted_cut_point`]. The next part reopens it.
const QUOTE_CLOSE: &str = "\u{2026}\"";

/// A waiting briefing, rendered from the room as it is now.
pub struct OwedBrief {
    pub room_id: String,
    pub room_name: String,
    pub text: Vec<u16>,
}

/// A briefing as the payload carried it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Briefing {
    pub room_id: String,
    pub room: String,
    pub text: String,
    pub truncated: bool,
}

/// A notice as the payload carried it: whole, or the next part of the oldest long one.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub room_id: String,
    pub room: String,
    pub text: String,
    /// Earlier parts came in earlier payloads.
    #[serde(skip_serializing_if = "is_false")]
    pub continued: bool,
    /// The rest follows in a later payload.
    #[serde(skip_serializing_if = "is_false")]
    pub more: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The part of a long notice a payload carried: how much owed text it moved past.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: String,
    pub chars: usize,
    pub reopen: bool,
}

/// What one payload carries, and so what it delivers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carried {
    pub blocks: Vec<String>,
    pub briefing: Option<Briefing>,
    pub notices: Vec<Notice>,
    /// The identities of the notices shown whole.
    pub shown: Vec<String>,
    pub part: Option<Part>,
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn signed(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

fn notice_head(dropped: u64) -> String {
    let lost = if dropped == 0 {
        String::new()
    } else {
        format!("; {dropped} older ones were dropped")
    };
    format!("Reverie notices (Reverie's own text, not chat messages{lost}):")
}

fn notice_line(owed: &OwedNotice, text: &str) -> String {
    let room: Vec<u16> = owed.room_name.encode_utf16().collect();
    let continued = if owed.continued { "(continued) " } else { "" };
    format!("\n[{}] {continued}{text}", quote_javascript(&room, 80.))
}

/// Lay out the blocks within what the message summary leaves. `smallest` is the length of the summary's
/// smallest rendering, which is reserved first with the oldest notice (up to [`NOTICE_PART_UNITS`] of
/// it). The briefing takes what is left, cut with the path to its whole text when it is longer.
/// Notices follow in what the briefing leaves. Only the oldest owed notice goes in parts, so notices
/// keep their order and none waits forever behind a long one.
pub fn carry(
    brief: Option<&OwedBrief>,
    notices: &[OwedNotice],
    dropped: u64,
    smallest: usize,
) -> Carried {
    let head = notice_head(dropped);
    let first = notices.first().map_or(0, |owed| {
        let line = notice_line(owed, &String::from_utf16_lossy(&owed.text));
        units(&head) + units(&line).min(NOTICE_PART_UNITS) + 2
    });
    let mut share = signed(TURN_SUMMARY_MAX_UNITS) - signed(smallest) - 2;
    let mut carried = Carried::default();
    if let Some(brief) = brief {
        let (block, briefing) = briefing_block(brief, share - signed(first));
        share -= signed(units(&block)) + 2;
        carried.blocks.push(block);
        carried.briefing = Some(briefing);
    }
    carried.notice_block(head, notices, share);
    carried
}

fn briefing_block(brief: &OwedBrief, room: i64) -> (String, Briefing) {
    let head = format!(
        "Reverie room briefing for {} (Reverie's own text, not a chat message):\n",
        brief.room_name
    );
    let pointer = format!(
        "\n(cut; the whole briefing: GET /api/chatrooms/{}/briefing)",
        brief.room_id
    );
    let truncated = signed(units(&head) + brief.text.len()) > room;
    let text = if truncated {
        let keep = room - signed(units(&head)) - signed(units(&pointer)) - 1;
        let keep = usize::try_from(keep).unwrap_or(0).min(brief.text.len());
        let kept = &brief.text[..whole_code_points(&brief.text, keep)];
        format!("{}\u{2026}", String::from_utf16_lossy(kept))
    } else {
        String::from_utf16_lossy(&brief.text)
    };
    let block = format!("{head}{text}{}", if truncated { &pointer } else { "" });
    let briefing = Briefing {
        room_id: brief.room_id.clone(),
        room: brief.room_name.clone(),
        text,
        truncated,
    };
    (block, briefing)
}

/// A cut that would split a surrogate pair moves before it.
fn whole_code_points(text: &[u16], end: usize) -> usize {
    let splits = end > 0
        && end < text.len()
        && (0xd800..0xdc00).contains(&text[end - 1])
        && (0xdc00..0xe000).contains(&text[end]);
    end - usize::from(splits)
}

impl Carried {
    /// Nothing was carried, so nothing is delivered.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// What the blocks take from the payload, each with the blank line that follows it.
    pub fn used(&self) -> usize {
        self.blocks.iter().map(|block| units(block) + 2).sum()
    }

    /// The blocks ahead of the message summary, or `None` when the whole would be over the payload
    /// bound: the hook would drop it, so nothing may be consumed for it.
    pub fn payload(&self, summary: &str) -> Option<String> {
        let parts: Vec<&str> = self
            .blocks
            .iter()
            .map(String::as_str)
            .chain([summary])
            .filter(|part| !part.is_empty())
            .collect();
        let payload = parts.join("\n\n");
        (units(&payload) <= TURN_SUMMARY_MAX_UNITS).then_some(payload)
    }

    fn notice_block(&mut self, head: String, notices: &[OwedNotice], share: i64) {
        let mut block = head;
        for owed in notices {
            let text = String::from_utf16_lossy(&owed.text);
            let line = notice_line(owed, &text);
            let fits = signed(units(&block) + units(&line)) <= share;
            // Only the first notice is ever shown in part: a later one waits whole.
            if !fits && self.shown.is_empty() {
                self.part_of(owed, &mut block, share);
            }
            if !fits {
                break;
            }
            block.push_str(&line);
            self.shown.push(owed.id.clone());
            self.notices.push(carried_notice(owed, text, false));
        }
        if !self.shown.is_empty() || self.part.is_some() {
            self.blocks.push(block);
        }
    }

    fn part_of(&mut self, owed: &OwedNotice, block: &mut String, share: i64) {
        let room = share
            - signed(units(block))
            - signed(units(&notice_line(owed, "")))
            - signed(units(NOTICE_MORE));
        let (end, quoted) = quoted_cut_point(&owed.text, room);
        // A part must carry some owed text beyond reopening the quote, so the notice always moves on.
        if end <= owed.lead {
            return;
        }
        let mut text = String::from_utf16_lossy(&owed.text[..end]);
        if quoted {
            text.push_str(QUOTE_CLOSE);
        }
        block.push_str(&notice_line(owed, &text));
        block.push_str(NOTICE_MORE);
        self.notices.push(carried_notice(owed, text, true));
        self.part = Some(Part {
            id: owed.id.clone(),
            chars: end - owed.lead,
            reopen: quoted,
        });
    }
}

fn carried_notice(owed: &OwedNotice, text: String, more: bool) -> Notice {
    Notice {
        room_id: owed.room_id.clone(),
        room: owed.room_name.clone(),
        text,
        continued: owed.continued,
        more,
    }
}

fn hex(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_hexdigit())
}

fn one_of(unit: u16, set: &str) -> bool {
    set.encode_utf16().any(|member| member == unit)
}

/// Two `\uXXXX` escapes that together write one astral code point.
fn escaped_pair(text: &[u16]) -> bool {
    let escape = |at: usize, second: &str| {
        text[at] == u16::from(b'\\')
            && text[at + 1] == u16::from(b'u')
            && one_of(text[at + 2], "dD")
            && one_of(text[at + 3], second)
            && hex(text[at + 4])
            && hex(text[at + 5])
    };
    text.len() >= 12 && escape(0, "89aAbB") && escape(6, "cdefCDEF")
}

/// Where `text` can be cut within `max` UTF-16 units, leaving room to close the quote when the cut falls
/// inside a quoted string (the second value). Code points and JSON escapes stay whole.
pub fn quoted_cut_point(text: &[u16], max: i64) -> (usize, bool) {
    let (mut end, mut quoted) = (0, false);
    while end < text.len() {
        let unit = text[end];
        let pair = (0xd800..0xdc00).contains(&unit)
            && text
                .get(end + 1)
                .is_some_and(|low| (0xdc00..0xe000).contains(low));
        let mut size = if pair { 2 } else { 1 };
        if quoted && unit == u16::from(b'\\') {
            size = match text.get(end + 1) {
                Some(&next) if next == u16::from(b'u') => 6,
                _ => 2,
            };
            if escaped_pair(&text[end..]) {
                size = 12;
            }
        }
        let next_quoted = if size == 1 && unit == u16::from(b'"') {
            !quoted
        } else {
            quoted
        };
        if signed(end + size) + if next_quoted { 2 } else { 0 } > max {
            break;
        }
        end += size;
        quoted = next_quoted;
    }
    (end.min(text.len()), quoted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn owed(id: &str, text: &str) -> OwedNotice {
        OwedNotice {
            id: id.into(),
            room_id: "room-1".into(),
            room_name: "Plans".into(),
            text: utf16(text),
            continued: false,
            lead: 0,
        }
    }

    #[test]
    fn a_cut_keeps_code_points_and_escapes_whole_and_leaves_room_to_close_a_quote() {
        let cut = |text: &str, max| quoted_cut_point(&utf16(text), max);
        assert_eq!(cut("plain text", 5), (5, false));
        assert_eq!(cut("plain", 50), (5, false));
        assert_eq!(cut("plain", -3), (0, false));
        // Inside a quote two units are kept for the closing ellipsis and quote.
        assert_eq!(cut("say \"hello there\"", 10), (8, true));
        // The closing quote itself needs no reserve.
        assert_eq!(cut("\"ab\" cd", 4), (2, true));
        assert_eq!(cut("\"ab\" cd", 5), (5, false));
        assert_eq!(cut("\"a\\nb\"", 5), (2, true));
        assert_eq!(cut("\"a\\u202eb\"", 9), (2, true));
        assert_eq!(cut("\"a\\u202eb\"", 10), (8, true));
        assert_eq!(cut("\"\\ud83d\\ude00x\"", 14), (1, true));
        assert_eq!(cut("\"\\ud83d\\ude00x\"", 15), (13, true));
        assert_eq!(cut("a\u{1f600}b", 2), (1, false));
        assert_eq!(cut("a\u{1f600}b", 3), (3, false));
        // An escape outside a quote is ordinary text.
        assert_eq!(cut("a\\u00e9", 3), (3, false));
    }

    #[test]
    fn notices_are_listed_oldest_first_under_one_head() {
        let notices = [
            owed("a", "USER closed poll \"Lunch?\""),
            owed("b", "second"),
        ];
        let carried = carry(None, &notices, 3, 0);
        assert_eq!(
            carried.blocks,
            [concat!(
                "Reverie notices (Reverie's own text, not chat messages; 3 older ones were dropped):",
                "\n[\"Plans\"] USER closed poll \"Lunch?\"",
                "\n[\"Plans\"] second"
            )]
        );
        assert_eq!(carried.shown, ["a", "b"]);
        assert!(carried.part.is_none() && carried.briefing.is_none());
        assert_eq!(carried.used(), units(&carried.blocks[0]) + 2);
        assert_eq!(
            carried.payload("Display timezone: UTC.\n").unwrap(),
            format!("{}\n\nDisplay timezone: UTC.\n", carried.blocks[0])
        );
        assert_eq!(
            serde_json::to_string(&carried.notices[1]).unwrap(),
            r#"{"roomId":"room-1","room":"Plans","text":"second"}"#
        );
        assert!(carry(None, &[], 2, 0).is_empty());
    }

    #[test]
    fn a_long_oldest_notice_goes_in_parts_under_one_identity() {
        let body = format!("USER said \"{}\" and left", "word ".repeat(700));
        let mut notice = owed("long", &body);
        let later = owed("later", "short");
        let mut joined = String::new();
        let mut payloads = 0;
        loop {
            let carried = carry(None, &[notice.clone(), later.clone()], 0, 100);
            let payload = carried.payload(&"s".repeat(100)).unwrap();
            assert!(units(&payload) <= TURN_SUMMARY_MAX_UNITS);
            payloads += 1;
            let Some(part) = &carried.part else {
                // The last part is shown whole, and only then the later notice.
                assert_eq!(carried.shown, ["long", "later"]);
                joined.push_str(&carried.notices[0].text);
                break;
            };
            assert!(carried.shown.is_empty());
            assert_eq!(part.id, "long");
            assert!(carried.notices[0].more);
            assert!(carried.blocks[0].ends_with(NOTICE_MORE));
            joined.push_str(&carried.notices[0].text);
            // What the queue does with the part: the rest is owed, reopening the quote it closed.
            let stored = utf16(&body);
            let shown = stored.len() - (notice.text.len() - notice.lead) + part.chars;
            let lead = if part.reopen {
                utf16("\"\u{2026}")
            } else {
                vec![]
            };
            notice.lead = lead.len();
            notice.text = [lead, stored[shown..].to_vec()].concat();
            notice.continued = true;
        }
        assert_eq!(payloads, 2);
        // Joined at the cut, the parts are the text with the quote closed and reopened.
        assert_eq!(joined.replace("\u{2026}\"\"\u{2026}", ""), body);
    }

    #[test]
    fn a_briefing_leaves_room_for_the_oldest_notice_and_points_to_its_whole_text() {
        let brief = OwedBrief {
            room_id: "room-1".into(),
            room_name: "Plans".into(),
            text: utf16(&"b".repeat(4000)),
        };
        let notices = [owed("n", &"n".repeat(300))];
        let carried = carry(Some(&brief), &notices, 0, 50);
        let briefing = carried.briefing.as_ref().unwrap();
        assert!(briefing.truncated && briefing.text.ends_with('\u{2026}'));
        assert!(
            carried.blocks[0]
                .ends_with("\n(cut; the whole briefing: GET /api/chatrooms/room-1/briefing)")
        );
        assert!(carried.blocks[0].starts_with(
            "Reverie room briefing for Plans (Reverie's own text, not a chat message):\n"
        ));
        assert_eq!(carried.shown, ["n"]);
        assert!(carried.payload(&"s".repeat(50)).is_some());
        let short = OwedBrief {
            text: utf16("Welcome."),
            ..brief
        };
        let carried = carry(Some(&short), &[], 0, 0);
        assert_eq!(carried.blocks.len(), 1);
        assert_eq!(
            serde_json::to_string(carried.briefing.as_ref().unwrap()).unwrap(),
            r#"{"roomId":"room-1","room":"Plans","text":"Welcome.","truncated":false}"#
        );
    }

    #[test]
    fn a_payload_over_the_bound_is_refused_whole() {
        let carried = carry(None, &[owed("a", "note")], 0, 0);
        assert!(
            carried
                .payload(&"s".repeat(TURN_SUMMARY_MAX_UNITS))
                .is_none()
        );
        // A briefing cut is never inside a surrogate pair.
        let text = utf16("a\u{1f600}b");
        assert_eq!(whole_code_points(&text, 2), 1);
        assert_eq!(whole_code_points(&text, 3), 3);
    }
}
