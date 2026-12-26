//! Validation and text changes for an existing chat message.
pub const MAX_MESSAGE_UNITS: usize = 8_000;

pub struct Current<'a> {
    pub text: &'a [u16],
    pub deleted: bool,
    pub poll: bool,
    pub from_user: bool,
    pub has_attachments: bool,
}

#[derive(Clone, Copy)]
pub enum Action<'a> {
    Edit {
        text: &'a [u16],
        owner_verified: bool,
    },
    Delete {
        rank: Option<f64>,
    },
    Restore,
}

pub enum Change<'a> {
    Unchanged,
    Edit {
        requested: &'a [u16],
        body: &'a [u16],
        drop_mark: bool,
    },
    Delete {
        rank: Option<f64>,
    },
    Restore,
}

pub enum Refusal {
    Deleted,
    Poll,
    OtherSender,
    Empty,
    AlreadyDeleted,
    NotDeleted,
}

pub fn plan<'a>(current: &Current<'_>, action: Action<'a>) -> Result<Change<'a>, Refusal> {
    match action {
        Action::Edit {
            text,
            owner_verified,
        } => edit(current, text, owner_verified),
        Action::Delete { rank } if !current.deleted => Ok(Change::Delete {
            rank: rank.filter(|value| *value < 100.),
        }),
        Action::Delete { .. } => Err(Refusal::AlreadyDeleted),
        Action::Restore if current.deleted => Ok(Change::Restore),
        Action::Restore => Err(Refusal::NotDeleted),
    }
}

fn edit<'a>(
    current: &Current<'_>,
    text: &'a [u16],
    owner_verified: bool,
) -> Result<Change<'a>, Refusal> {
    if current.deleted {
        return Err(Refusal::Deleted);
    }
    if current.poll {
        return Err(Refusal::Poll);
    }
    if !current.from_user {
        return Err(Refusal::OtherSender);
    }
    let requested = trim(text);
    if requested.is_empty() && !current.has_attachments {
        return Err(Refusal::Empty);
    }
    if requested == current.text {
        return Ok(Change::Unchanged);
    }
    Ok(Change::Edit {
        requested,
        body: &requested[..requested.len().min(MAX_MESSAGE_UNITS)],
        drop_mark: !owner_verified,
    })
}

/// ECMAScript WhiteSpace and LineTerminator, applied to UTF-16 code units.
pub fn trim(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| !whitespace(unit))
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&unit| !whitespace(unit))
        .map_or(start, |last| last + 1);
    &text[start..end]
}

/// Lowercase Unicode text while retaining unpaired UTF-16 surrogates.
pub fn lowercase(input: &[u16]) -> Vec<u16> {
    let mut result = Vec::new();
    let mut valid = String::new();
    for decoded in char::decode_utf16(input.iter().copied()) {
        match decoded {
            Ok(character) => valid.push(character),
            Err(surrogate) => {
                result.extend(valid.to_lowercase().encode_utf16());
                valid.clear();
                result.push(surrogate.unpaired_surrogate());
            }
        }
    }
    result.extend(valid.to_lowercase().encode_utf16());
    result
}

pub fn whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x0009..=0x000d
            | 0x0020
            | 0x00a0
            | 0x1680
            | 0x2000..=0x200a
            | 0x2028..=0x2029
            | 0x202f
            | 0x205f
            | 0x3000
            | 0xfeff
    )
}

/// The same ECMAScript whitespace set as `whitespace`, for regular expressions.
pub(crate) const WHITESPACE_PATTERN: &str = r"\x09-\x0d\x20\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}-\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
