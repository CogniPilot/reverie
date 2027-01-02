//! The session's clock and sustained-activity observations have one front owner.
use super::{Number, RequestId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Request {
    Create {
        handle: RequestId,
        now: Number,
        restored: Option<Number>,
    },
    Read {
        handle: RequestId,
    },
    PaneState {
        handle: RequestId,
    },
    Activity {
        handle: RequestId,
        now: Number,
        explicit: bool,
    },
    Output {
        handle: RequestId,
        now: Number,
    },
    RecordStreak {
        handle: RequestId,
        now: Number,
    },
    CanMarkWorking {
        handle: RequestId,
        last_activity_at: Number,
        now: Number,
        working: Option<bool>,
    },
    ClearStreak {
        handle: RequestId,
    },
    Release {
        handle: RequestId,
    },
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Reply {
    Created,
    PaneState {
        working: bool,
        probe_working: Option<bool>,
        probe_in_flight: bool,
    },
    Snapshot {
        observed_at: Number,
        published_at: Number,
        output_at: Option<Number>,
    },
    Done,
    Flag {
        value: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_activity_uses_bounded_camel_case_frames_and_exact_numbers() {
        let request = super::super::Read::SessionActivity {
            request: Request::CanMarkWorking {
                handle: RequestId::try_new(reverie_core::revision::JS_SAFE_MAX).unwrap(),
                last_activity_at: f64::NAN.into(),
                now: f64::INFINITY.into(),
                working: None,
            },
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        assert!(bytes.len() + 128 < super::super::MAX_FRAME);
        assert_eq!(
            serde_json::from_slice::<super::super::Read>(&bytes).unwrap(),
            request
        );
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value["sessionActivity"]["request"]["kind"],
            "canMarkWorking"
        );
        assert!(value["sessionActivity"]["request"]["lastActivityAt"].is_array());
        let reply = super::super::Reply::SessionActivity {
            outcome: Reply::Snapshot {
                observed_at: (-0.0).into(),
                published_at: f64::NAN.into(),
                output_at: Some(f64::NEG_INFINITY.into()),
            },
        };
        let bytes = serde_json::to_vec(&reply).unwrap();
        assert!(bytes.len() + 128 < super::super::MAX_FRAME);
        assert_eq!(
            serde_json::from_slice::<super::super::Reply>(&bytes).unwrap(),
            reply
        );
    }
}
