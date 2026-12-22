//! Private operations on one original mux input and its durable receipt.
use super::{AttachmentInputTag, Effected, Keys, Newline, RequestId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MuxInputRead {
    Begin {
        handle: RequestId,
        tag: AttachmentInputTag,
        expect_enter: bool,
    },
    BeginInternal {
        handle: RequestId,
        fingerprint: String,
        expect_enter: bool,
    },
    Retry {
        handle: RequestId,
        ticket: String,
    },
    Key {
        handle: RequestId,
        ticket: String,
        keys: Keys,
    },
    Newline {
        handle: RequestId,
        ticket: String,
        chord: Newline,
    },
    CopyDecision {
        handle: RequestId,
        ticket: String,
        screen: String,
        selection: String,
    },
    Finish {
        handle: RequestId,
        ticket: String,
        outcome: MuxInputEnd,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MuxInputEnd {
    Written,
    Refused,
    TypedUnsent,
    Unconfirmed,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MuxInputReply {
    Opened { ticket: String },
    Key { effect: Effected },
    Finished { outcome: MuxInputEnd },
    Held,
    Refused,
}
