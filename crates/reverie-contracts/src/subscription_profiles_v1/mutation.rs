//! Input and outcomes of the native catalogue mutation. The HTTP caller
//! keeps authentication and the live employee occupancy check.
use super::{JsString, Profile, Provider, Refusal, Request, Response, decode_bounded};
use crate::js_json::quote;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutationRequest {
    pub request: Request,
    pub mutation: Mutation,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Mutation {
    Add {
        label: JsString,
        provider: Provider,
        config_dir: Option<JsString>,
    },
    Rename {
        id: JsString,
        label: JsString,
    },
    Remove {
        id: JsString,
    },
}

pub fn decode_mutation(raw: &[u8]) -> Result<MutationRequest, Refusal> {
    decode_bounded(raw)
}

pub enum MutationOutcome {
    Changed {
        profile: Profile,
        from: Option<JsString>,
    },
    Missing,
    DuplicateLabel,
    DuplicateDirectory,
    Limit,
    InvalidProfile,
    StoreUnavailable,
    Unconfirmed,
}

pub fn mutation_response(outcome: MutationOutcome) -> Response {
    use MutationOutcome::*;
    let (status, code, error) = match outcome {
        Changed { profile, from } => return changed(&profile, from.as_ref()),
        Missing => {
            return Response {
                status: 200,
                body: br#"{"success":true,"data":{"profile":null}}"#.to_vec(),
            };
        }
        DuplicateLabel => (
            409,
            "DUPLICATE_LABEL",
            "Another account already has that name",
        ),
        DuplicateDirectory => (
            400,
            "INVALID_INPUT",
            "That login directory already has a profile",
        ),
        Limit => (
            400,
            "INVALID_INPUT",
            "At most 32 account profiles are supported",
        ),
        InvalidProfile => (400, "INVALID_INPUT", "Invalid subscription profile"),
        StoreUnavailable => (
            500,
            "STORE_UNAVAILABLE",
            "The subscription profile catalogue could not be changed",
        ),
        Unconfirmed => (
            500,
            "WRITE_UNCONFIRMED",
            "The account update could not be confirmed. Refresh the account list before trying again.",
        ),
    };
    let mut body = String::from(r#"{"success":false,"error":"#);
    quote(&mut body, &error.encode_utf16().collect::<Vec<_>>());
    body.push_str(r#","errorCode":""#);
    body.push_str(code);
    body.push_str(r#""}"#);
    Response {
        status,
        body: body.into_bytes(),
    }
}

fn changed(profile: &Profile, from: Option<&JsString>) -> Response {
    let mut body = String::from(r#"{"success":true,"data":{"profile":{"#);
    super::stringify::append_profile_fields(&mut body, profile, "");
    body.push('}');
    if let Some(from) = from {
        body.push_str(r#","from":"#);
        quote(&mut body, from.units());
    }
    body.push_str("}}");
    Response {
        status: 200,
        body: body.into_bytes(),
    }
}
