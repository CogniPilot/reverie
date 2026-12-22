//! Private operations on the PTY created by the Office terminal owner.
use super::{RecordingPart, RequestId};
use crate::terminal_api::receipt_query::ReceiptQuery;
use base64::{Engine, engine::general_purpose::STANDARD};
use reverie_core::session_waits::HookSignal;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

/// A bounded chunk of terminal bytes. A UTF-8 code point can straddle frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentBytes(Vec<u8>);

impl AttachmentBytes {
    pub const MAX_BYTES: usize = 16 * 1024;
    const MAX_ENCODED: usize = Self::MAX_BYTES.div_ceil(3) * 4;

    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        (!bytes.is_empty() && bytes.len() <= Self::MAX_BYTES).then_some(Self(bytes))
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.0
    }
}

impl Serialize for AttachmentBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for AttachmentBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        if encoded.len() > Self::MAX_ENCODED {
            return Err(D::Error::custom("oversized terminal attachment frame"));
        }
        let bytes = STANDARD.decode(encoded).map_err(D::Error::custom)?;
        Self::new(bytes).ok_or_else(|| D::Error::custom("invalid terminal attachment bytes"))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AttachmentRead {
    Next,
    Claim,
    ConfirmClient,
    FenceInput,
    NotifyHook {
        signal: HookSignal,
    },
    ResetDisplay,
    DisplayPolicy {
        policy: AttachmentPolicy,
    },
    Geometry,
    /// Release one input write only after all its parts arrive in order.
    Write {
        offset: u32,
        total: u32,
        bytes: AttachmentBytes,
        #[serde(default)]
        tracked: bool,
        #[serde(default)]
        tag: Option<AttachmentInputTag>,
    },
    Resize {
        cols: u16,
        rows: u16,
        #[serde(default)]
        viewport: AttachmentViewport,
        #[serde(default)]
        force: bool,
    },
    DesktopConnection {
        id: RequestId,
        connected: bool,
    },
    DesktopActivity,
    ClearDesktop,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentViewport {
    #[default]
    Unspecified,
    Desktop,
    Small,
}

/// Controls a browser must suppress when attached through tmux.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttachmentPolicy {
    #[default]
    AlternateScreen,
    AlternateScreenAndMouse,
    Full,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentDisplayOptions {
    pub policy: AttachmentPolicy,
    pub recording: Option<RequestId>,
}

/// The activity tap keeps the original text while the browser gets the
/// rendered text and the tracking changes suppressed from its display.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentOutput {
    pub raw: String,
    pub display: Option<String>,
    pub mouse_tracking_changes: Vec<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentInputOutcome {
    Written,
    Refused,
    Held,
    Unconfirmed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentInputTag {
    pub client_id: RecordingPart,
    pub seq: u64,
    pub fingerprint: String,
}

impl From<AttachmentInputTag> for ReceiptQuery {
    fn from(tag: AttachmentInputTag) -> Self {
        Self {
            client_id: tag.client_id.into_units(),
            seq: tag.seq,
            fingerprint: tag.fingerprint,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AttachmentReply {
    Opened {
        handle: RequestId,
        pid: u32,
        tty: String,
        cols: u16,
        rows: u16,
    },
    Output(AttachmentOutput),
    InputQueued {
        ticket: RequestId,
    },
    InputSettled {
        outcome: AttachmentInputOutcome,
    },
    Exited {
        code: i32,
    },
    Sized {
        cols: u16,
        rows: u16,
    },
    Waiting,
    Accepted,
}
