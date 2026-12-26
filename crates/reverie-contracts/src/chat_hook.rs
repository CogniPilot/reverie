//! What reaches a member only through its hook turn summary and is never typed into its pane: a room
//! briefing, or a Reverie notice whose text is no stored chat message (a poll's results, the owner's vote,
//! what car mode did with a message). The queue keeps the console's identities and bounds, and its field
//! names are those of the console's pending delivery entries.
mod payload;

pub use payload::{
    Briefing, Carried, NOTICE_PART_UNITS, Notice, OwedBrief, Part, TURN_SUMMARY_MAX_UNITS, carry,
    quoted_cut_point,
};
use serde::{Deserialize, Serialize};

/// At most this many notices wait per session for its hook. The oldest go first, and the next notice
/// block says how many were dropped: a notice has no copy in the room history.
pub const MAX_NOTICES_PER_SESSION: usize = 32;
/// The console's bound on one session's whole queue. The oldest entries go first.
pub const MAX_PENDING_PER_SESSION: usize = 100;
/// The longest notice kept, in UTF-16 code units. Every producer quotes and cuts what it writes.
pub const MAX_NOTICE_UNITS: usize = 8_000;
/// Reopens a quoted string that the previous part of a notice closed.
pub const QUOTE_REOPEN: &str = "\"\u{2026}";

/// One waiting entry: a briefing for a room, or a notice with its own identity.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Pending {
    pub room_id: String,
    pub room_name: String,
    /// One briefing per room per session is kept. Its text is rendered when the hook reads it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub brief: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub notice: bool,
    /// A notice is cleared only when a hook payload included this exact notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// How many UTF-16 code units of the text earlier payloads carried. The rest is owed under the
    /// same identity.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub notice_shown_chars: usize,
    /// The last part was cut inside a quoted string, so the owed rest opens with [`QUOTE_REOPEN`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub notice_reopen: bool,
    /// The chat message a notice is about. Deleting that message withdraws the notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    pub at: f64,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn no_drops(value: &u64) -> bool {
    *value == 0
}

/// A notice as its producer writes it.
pub struct NewNotice<'a> {
    pub id: String,
    pub room_id: &'a str,
    pub room_name: &'a str,
    pub text: &'a str,
    pub message_id: Option<&'a str>,
    pub at: f64,
}

/// A waiting notice with the text still owed, after the reopening of a quote the last part closed.
#[derive(Clone, Debug, PartialEq)]
pub struct OwedNotice {
    pub id: String,
    pub room_id: String,
    pub room_name: String,
    pub text: Vec<u16>,
    pub continued: bool,
    /// How many leading units reopen a quote and are not part of the stored text.
    pub lead: usize,
}

/// One session's waiting briefings and notices, oldest first.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Queue {
    /// Notices lost to the bounds since this session's hook last showed notices.
    #[serde(default, skip_serializing_if = "no_drops")]
    pub notice_drops: u64,
    pub queue: Vec<Pending>,
}

impl Pending {
    /// Exactly one kind, and a notice has its identity and a bounded text.
    pub fn valid(&self) -> bool {
        if self.brief == self.notice || !self.at.is_finite() {
            return false;
        }
        if self.brief {
            return self.notice_id.is_none() && self.text.is_none();
        }
        let units = self.text.as_ref().map(|text| text.encode_utf16().count());
        self.notice_id.is_some()
            && units
                .is_some_and(|units| units <= MAX_NOTICE_UNITS && self.notice_shown_chars <= units)
    }

    fn about(&self, room: &str, message: &str) -> bool {
        self.room_id == room && self.message_id.as_deref() == Some(message)
    }
}

impl Queue {
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty() && self.notice_drops == 0
    }

    pub fn valid(&self) -> bool {
        self.queue.len() <= MAX_PENDING_PER_SESSION && self.queue.iter().all(Pending::valid)
    }

    /// Queue a notice in the order it was written. Returns false when its text is over the bound.
    pub fn push_notice(&mut self, notice: NewNotice<'_>) -> bool {
        if notice.text.encode_utf16().count() > MAX_NOTICE_UNITS || !notice.at.is_finite() {
            return false;
        }
        self.insert(Pending {
            room_id: notice.room_id.to_owned(),
            room_name: notice.room_name.to_owned(),
            notice: true,
            notice_id: Some(notice.id),
            text: Some(notice.text.to_owned()),
            message_id: notice.message_id.map(str::to_owned),
            at: notice.at,
            ..Pending::default()
        });
        self.bound_notices();
        self.bound();
        true
    }

    /// Queue the briefing for a room, replacing one that still waits.
    pub fn push_brief(&mut self, room_id: &str, room_name: &str, at: f64) -> bool {
        if !at.is_finite() {
            return false;
        }
        self.queue
            .retain(|pending| !(pending.brief && pending.room_id == room_id));
        self.insert(Pending {
            room_id: room_id.to_owned(),
            room_name: room_name.to_owned(),
            brief: true,
            at,
            ..Pending::default()
        });
        self.bound();
        true
    }

    fn insert(&mut self, pending: Pending) {
        let before = self.queue.iter().position(|queued| queued.at > pending.at);
        self.queue
            .insert(before.unwrap_or(self.queue.len()), pending);
    }

    fn bound_notices(&mut self) {
        let notices = self.queue.iter().filter(|pending| pending.notice).count();
        let mut extra = notices.saturating_sub(MAX_NOTICES_PER_SESSION);
        self.notice_drops += extra as u64;
        self.queue.retain(|pending| {
            let dropped = pending.notice && extra > 0;
            extra -= usize::from(dropped);
            !dropped
        });
    }

    fn bound(&mut self) {
        let over = self.queue.len().saturating_sub(MAX_PENDING_PER_SESSION);
        let lost = self.queue[..over]
            .iter()
            .filter(|pending| pending.notice)
            .count();
        self.notice_drops += lost as u64;
        self.queue.drain(..over);
    }

    pub fn has_brief(&self, room: &str) -> bool {
        self.queue
            .iter()
            .any(|pending| pending.brief && pending.room_id == room)
    }

    /// The briefings still waiting, oldest first. They stay queued until [`Queue::deliver`].
    pub fn briefs(&self) -> impl Iterator<Item = &Pending> {
        self.queue.iter().filter(|pending| pending.brief)
    }

    /// The notices still waiting, oldest first, each with the text still owed.
    pub fn owed_notices(&self) -> Vec<OwedNotice> {
        self.queue
            .iter()
            .filter(|pending| pending.notice)
            .filter_map(|pending| {
                let stored: Vec<u16> = pending.text.as_ref()?.encode_utf16().collect();
                let from = pending.notice_shown_chars.min(stored.len());
                let lead = if pending.notice_reopen {
                    QUOTE_REOPEN
                } else {
                    ""
                };
                let mut text: Vec<u16> = lead.encode_utf16().collect();
                let lead = text.len();
                text.extend(&stored[from..]);
                Some(OwedNotice {
                    id: pending.notice_id.clone()?,
                    room_id: pending.room_id.clone(),
                    room_name: pending.room_name.clone(),
                    text,
                    continued: from > 0,
                    lead,
                })
            })
            .collect()
    }

    /// Exactly what a hook payload carried is delivered: its briefing, the notices shown whole, and the
    /// next part of a long one, which stays queued under the same identity with the rest owed.
    pub fn deliver(&mut self, carried: &Carried) {
        if let Some(briefing) = &carried.briefing {
            self.queue
                .retain(|pending| !(pending.brief && pending.room_id == briefing.room_id));
        }
        if !carried.shown.is_empty() {
            self.notice_drops = 0;
            self.queue.retain(|pending| {
                !(pending.notice
                    && pending
                        .notice_id
                        .as_ref()
                        .is_some_and(|id| carried.shown.contains(id)))
            });
        }
        let Some(part) = &carried.part else {
            return;
        };
        let continued = self
            .queue
            .iter_mut()
            .find(|pending| pending.notice && pending.notice_id.as_ref() == Some(&part.id));
        if let Some(pending) = continued {
            self.notice_drops = 0;
            let units = pending
                .text
                .as_ref()
                .map_or(0, |text| text.encode_utf16().count());
            pending.notice_shown_chars = units.min(pending.notice_shown_chars + part.chars);
            pending.notice_reopen = part.reopen;
        }
    }

    /// Withdraw everything queued for a room the member can no longer see.
    pub fn drop_room(&mut self, room: &str) -> bool {
        self.remove(|pending| pending.room_id == room)
    }

    /// Withdraw the notices about a message that was deleted.
    pub fn drop_message(&mut self, room: &str, message: &str) -> bool {
        self.remove(|pending| pending.about(room, message))
    }

    /// Withdraw one notice by its identity.
    pub fn drop_notice(&mut self, id: &str) -> bool {
        self.remove(|pending| pending.notice && pending.notice_id.as_deref() == Some(id))
    }

    /// Withdraw the briefing waiting for a room.
    pub fn drop_brief(&mut self, room: &str) -> bool {
        self.remove(|pending| pending.brief && pending.room_id == room)
    }

    fn remove(&mut self, gone: impl Fn(&Pending) -> bool) -> bool {
        let before = self.queue.len();
        self.queue.retain(|pending| !gone(pending));
        self.queue.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice<'a>(id: usize, room: &'a str, text: &'a str, at: f64) -> NewNotice<'a> {
        NewNotice {
            id: format!("n{id}"),
            room_id: room,
            room_name: "Room",
            text,
            message_id: None,
            at,
        }
    }

    fn ids(queue: &Queue) -> Vec<String> {
        queue.owed_notices().into_iter().map(|n| n.id).collect()
    }

    #[test]
    fn notices_keep_posting_order_and_the_oldest_go_first_past_the_bound() {
        let mut queue = Queue::default();
        assert!(queue.push_notice(notice(2, "r", "second", 20.)));
        assert!(queue.push_notice(notice(1, "r", "first", 10.)));
        assert!(queue.push_notice(notice(3, "r", "third", 20.)));
        assert_eq!(ids(&queue), ["n1", "n2", "n3"]);
        for index in 4..=MAX_NOTICES_PER_SESSION + 2 {
            assert!(queue.push_notice(notice(index, "r", "more", 30.)));
        }
        assert_eq!(queue.notice_drops, 2);
        assert_eq!(queue.queue.len(), MAX_NOTICES_PER_SESSION);
        assert_eq!(ids(&queue)[0], "n3");
        assert!(queue.valid());
    }

    #[test]
    fn one_briefing_per_room_and_the_whole_queue_is_bounded() {
        let mut queue = Queue::default();
        assert!(queue.push_notice(notice(1, "r0", "kept until the bound", 0.)));
        for index in 0..MAX_PENDING_PER_SESSION {
            assert!(queue.push_brief(&format!("r{index}"), "Room", 1. + index as f64));
        }
        assert!(queue.push_brief("r5", "Renamed", 500.));
        assert_eq!(queue.queue.len(), MAX_PENDING_PER_SESSION);
        assert_eq!(queue.briefs().filter(|b| b.room_id == "r5").count(), 1);
        assert_eq!(queue.queue.last().unwrap().room_name, "Renamed");
        // The notice was the oldest entry: the bound dropped it and counted it.
        assert_eq!(queue.notice_drops, 1);
        assert!(ids(&queue).is_empty());
        assert!(queue.has_brief("r5") && !queue.has_brief("missing"));
    }

    #[test]
    fn an_oversized_or_untimed_notice_is_refused() {
        let mut queue = Queue::default();
        let long = "x".repeat(MAX_NOTICE_UNITS + 1);
        assert!(!queue.push_notice(notice(1, "r", &long, 1.)));
        assert!(!queue.push_notice(notice(1, "r", "text", f64::NAN)));
        assert!(!queue.push_brief("r", "Room", f64::INFINITY));
        assert!(queue.is_empty());
    }

    #[test]
    fn only_what_a_payload_carried_is_cleared() {
        let mut queue = Queue::default();
        queue.push_brief("r", "Room", 1.);
        queue.push_notice(notice(1, "r", "one", 2.));
        queue.push_notice(notice(2, "r", "say \"two words\" twice", 3.));
        queue.notice_drops = 4;
        let untouched = queue.clone();
        queue.deliver(&Carried::default());
        assert_eq!(queue, untouched);
        queue.deliver(&Carried {
            shown: vec!["n1".into()],
            part: Some(Part {
                id: "n2".into(),
                chars: 8,
                reopen: true,
            }),
            ..Carried::default()
        });
        assert_eq!(queue.notice_drops, 0);
        assert!(queue.has_brief("r"));
        let owed = queue.owed_notices();
        assert_eq!(owed.len(), 1);
        assert_eq!(owed[0].id, "n2");
        assert!(owed[0].continued);
        assert_eq!(owed[0].lead, 2);
        assert_eq!(
            String::from_utf16_lossy(&owed[0].text),
            "\"\u{2026} words\" twice"
        );
        queue.deliver(&Carried {
            briefing: Some(Briefing {
                room_id: "r".into(),
                room: "Room".into(),
                text: String::new(),
                truncated: false,
            }),
            part: Some(Part {
                id: "n2".into(),
                chars: 500,
                reopen: false,
            }),
            ..Carried::default()
        });
        assert!(!queue.has_brief("r"));
        // A part never moves past the end of the text.
        assert_eq!(queue.queue[0].notice_shown_chars, 21);
    }

    #[test]
    fn a_room_or_a_deleted_message_withdraws_its_entries() {
        let mut queue = Queue::default();
        queue.push_brief("a", "A", 1.);
        queue.push_notice(NewNotice {
            message_id: Some("m"),
            ..notice(1, "a", "about m", 2.)
        });
        queue.push_notice(notice(2, "a", "about the room", 3.));
        queue.push_notice(NewNotice {
            message_id: Some("m"),
            ..notice(3, "b", "another room's m", 4.)
        });
        assert!(queue.drop_message("a", "m"));
        assert!(!queue.drop_message("a", "m"));
        assert_eq!(ids(&queue), ["n2", "n3"]);
        assert!(queue.drop_notice("n3") && !queue.drop_notice("n3"));
        assert!(queue.drop_room("a"));
        assert!(queue.queue.is_empty());
    }

    #[test]
    fn the_stored_form_uses_the_console_field_names_and_refuses_unknown_ones() {
        let mut queue = Queue::default();
        queue.push_brief("r", "Room", 1.);
        queue.push_notice(NewNotice {
            message_id: Some("m"),
            ..notice(1, "r", "text", 2.)
        });
        queue.queue[1].notice_shown_chars = 2;
        queue.queue[1].notice_reopen = true;
        let wire = serde_json::to_string(&queue).unwrap();
        assert_eq!(
            wire,
            concat!(
                r#"{"queue":[{"roomId":"r","roomName":"Room","brief":true,"at":1.0},"#,
                r#"{"roomId":"r","roomName":"Room","notice":true,"noticeId":"n1","text":"text","#,
                r#""noticeShownChars":2,"noticeReopen":true,"messageId":"m","at":2.0}]}"#
            )
        );
        assert_eq!(serde_json::from_str::<Queue>(&wire).unwrap(), queue);
        assert!(serde_json::from_str::<Queue>(r#"{"queue":[],"woken":true}"#).is_err());
        let both = r#"{"queue":[{"roomId":"r","roomName":"R","brief":true,"notice":true,"at":1}]}"#;
        assert!(!serde_json::from_str::<Queue>(both).unwrap().valid());
    }
}
