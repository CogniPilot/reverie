//! Live observations only. Saving daily totals and restoring history require separate authority.
use super::Number;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum UsageRequest {
    Read,
    ClearTokens,
    ObserveTranscript {
        input: Option<Number>,
        output: Option<Number>,
    },
    ObserveResultCost {
        cost: Number,
    },
    FinishPrompt {
        cost: Option<Number>,
    },
    ObserveStatus {
        text: Vec<u16>,
    },
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UsageDelta {
    pub input_tokens: Number,
    pub output_tokens: Number,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum UsageReply {
    Read {
        input_tokens: Number,
        output_tokens: Number,
        total_cost: Number,
        total_tokens: Number,
        pending: Option<UsageDelta>,
    },
    Finished {
        cost: Number,
    },
    Status {
        updated: bool,
        warning: Option<String>,
    },
    Done,
}
