use crate::ids::canonical;

const PLAIN_WAKE: &str =
    "Reverie: new chat messages are waiting. Read them with reverie agent chat read.";
const MAX_POINTERS: usize = 3;
pub const MAX_WAKE_RECEIPTS: usize = 100;
const PREFIX: &str = "Reverie: ";
const LOCATIONS: &str = " new. Room/message ";
const READ: &str = ". Run reverie agent chat read --unread -r ";

/// The worker accepts only a wake produced by the shared receipt renderer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakePrompt<'a>(&'a str);

impl<'a> WakePrompt<'a> {
    pub fn parse(text: &'a str) -> Option<Self> {
        if text == PLAIN_WAKE {
            return Some(Self(text));
        }
        if text.len() > 400 {
            return None;
        }
        let (count, locations) = text.strip_prefix(PREFIX)?.split_once(LOCATIONS)?;
        let count = count.parse::<usize>().ok()?;
        if !(1..=MAX_WAKE_RECEIPTS).contains(&count) {
            return None;
        }
        let (locations, _) = locations.split_once(READ)?;
        let locations = locations.split_once(" +").map_or(locations, |(ids, _)| ids);
        let pointers = locations
            .split(' ')
            .take(MAX_POINTERS + 1)
            .map(|item| {
                let (room, message) = item.split_once('/')?;
                valid_pointer(room, message)
            })
            .collect::<Option<Vec<_>>>()?;
        (pointers.len() == count.min(MAX_POINTERS) && render(count, &pointers) == text)
            .then_some(Self(text))
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

/// The terminal receives a fixed prompt and at most three validated source pointers.
pub fn wake_prompt<'a>(pointers: impl ExactSizeIterator<Item = (&'a str, &'a str)>) -> String {
    let count = pointers.len();
    let Some(refs) = pointers
        .take(MAX_POINTERS)
        .map(|(room, message)| valid_pointer(room, message))
        .collect::<Option<Vec<_>>>()
    else {
        return PLAIN_WAKE.to_owned();
    };
    render(count, &refs)
}

fn render(count: usize, refs: &[(&str, &str)]) -> String {
    let Some((first_room, _)) = refs.first() else {
        return PLAIN_WAKE.to_owned();
    };
    let locations = refs
        .iter()
        .map(|(room, message)| format!("{room}/{message}"))
        .collect::<Vec<_>>()
        .join(" ");
    let extra = count - refs.len();
    let overflow = if extra == 0 {
        String::new()
    } else {
        format!(" +{extra}")
    };
    format!("{PREFIX}{count}{LOCATIONS}{locations}{overflow}{READ}{first_room}")
}

fn valid_pointer<'a>(room: &'a str, message: &'a str) -> Option<(&'a str, &'a str)> {
    (uuid_shape(room) && uuid_shape(message)).then_some((room, message))
}

fn uuid_shape(value: &str) -> bool {
    // Previously accepted pointers may use uppercase hexadecimal. Preserve the
    // original spelling for lookups while applying the same lexical UUID shape.
    value.len() == 36 && canonical(&value.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: &str = "00000047-005B-4000-8000-00000000008c";
    const OTHER: &str = "00000047-005b-4000-8000-00000000008e";
    const MESSAGE: &str = "00000047-005b-4000-8000-00000000008d";

    #[test]
    fn preserves_pointer_order_spelling_and_the_bounded_suffix() {
        let pointers = [
            (ROOM, MESSAGE),
            (OTHER, MESSAGE),
            (ROOM, MESSAGE),
            ("hidden", "hidden"),
        ];
        assert_eq!(
            wake_prompt(pointers.into_iter()),
            format!(
                "Reverie: 4 new. Room/message {ROOM}/{MESSAGE} {OTHER}/{MESSAGE} {ROOM}/{MESSAGE} +1. Run reverie agent chat read --unread -r {ROOM}"
            )
        );
    }

    #[test]
    fn missing_or_malformed_visible_pointers_use_the_plain_wake() {
        assert_eq!(wake_prompt(std::iter::empty()), PLAIN_WAKE);
        for invalid in ["room name", "00000000-0000-0000-0000-00000000000\n", "🧪"] {
            assert_eq!(
                wake_prompt([(ROOM, MESSAGE), (ROOM, invalid)].into_iter()),
                PLAIN_WAKE
            );
        }
    }

    #[test]
    fn the_worker_accepts_only_the_shared_wake_shape() {
        assert_eq!(WakePrompt::parse(PLAIN_WAKE).unwrap().as_str(), PLAIN_WAKE);
        let text = wake_prompt([(ROOM, MESSAGE); 4].into_iter());
        assert_eq!(WakePrompt::parse(&text).unwrap().as_str(), text);
        for edited in [
            text.replace("+1", "+2"),
            text.replace("4 new", "04 new"),
            text.replace(READ, " ; kill-server ; "),
            format!("{text}\r"),
            format!("{text} more words"),
        ] {
            assert_eq!(WakePrompt::parse(&edited), None);
        }
        assert_eq!(WakePrompt::parse("type whatever comes from chat"), None);
    }
}
