//! Common instructions for refreshing standing rules at a context reset.
mod reminders;
pub use reminders::{PendingReminder, RulesReminders};

const DEFAULT_CHAT_PAGE: u32 = 30;
pub const MAX_RULES_READ: u32 = 200;

pub struct RulesRoom<'a> {
    pub name: &'a [u16],
    pub owner: Option<&'a str>,
    pub direct: bool,
    pub archived: bool,
}

impl RulesRoom<'_> {
    pub fn eligible(&self, owner: Option<&str>) -> bool {
        !self.direct && !self.archived && self.owner == owner && rules_room_name(self.name)
    }
}

pub struct RulesMessage {
    pub deleted: bool,
    pub system: bool,
    pub pinned: bool,
}

#[derive(Default)]
pub struct RulesContent {
    pub messages: u32,
    pub has_pins: bool,
}

impl RulesContent {
    pub fn observe(messages: impl IntoIterator<Item = RulesMessage>) -> Self {
        let mut content = Self::default();
        for message in messages {
            if !message.deleted && !message.system {
                content.messages = content.messages.saturating_add(1);
                content.has_pins |= message.pinned;
            }
        }
        content
    }
}

pub enum Context {
    Compacted,
    New,
}

pub fn rules_room_name(name: &[u16]) -> bool {
    crate::chat_message::trim(name)
        .iter()
        .copied()
        .map(|unit| u8::try_from(unit).map(|byte| byte.to_ascii_lowercase()))
        .eq(b"rules".iter().copied().map(Ok))
}

pub fn valid_rules_room_id(room: &str) -> bool {
    !room.is_empty()
        && room.len() <= 100
        && room
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RulesSource {
    Pinned,
    Recent(u32),
}

impl RulesSource {
    pub fn exact_command(self, room: &str) -> Option<String> {
        valid_rules_room_id(room).then(|| self.command(&format!("--room={room}")))
    }

    fn command(self, room: &str) -> String {
        match self {
            Self::Pinned => format!("reverie agent chat pins {room}"),
            Self::Recent(messages) if messages > DEFAULT_CHAT_PAGE => format!(
                "reverie agent chat read {room} --limit {}",
                messages.min(MAX_RULES_READ)
            ),
            Self::Recent(_) => format!("reverie agent chat read {room}"),
        }
    }
}

pub fn rules_reminder(context: Context, messages: u32, has_pins: bool) -> String {
    let cause = match context {
        Context::Compacted => "your context was compacted",
        Context::New => "you are starting from a new context",
    };
    let source = if has_pins {
        RulesSource::Pinned
    } else {
        RulesSource::Recent(messages)
    };
    let command = source.command("--room rules");
    format!("Reverie: {cause}. Reread the rules channel first with {command}, then carry on.")
}
