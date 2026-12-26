//! `JSON.stringify` of the route's reply objects, in their construction order: schema keys, then `modes`.
use super::{
    InvalidFile, MAX_FILE_BYTES, MAX_RESPONSE_BYTES, Modes, PlanAccount, Profile, Refusal, Response,
};
use crate::js_json::quote;

const INVALID_FILE: &str = r#"{"success":false,"error":"Subscription profile file is invalid; it has not been changed","errorCode":"OPERATION_FAILED"}"#;

/// The route's error-handler reply when the file cannot be read or parsed.
pub fn invalid_file() -> Response {
    Response {
        status: 500,
        body: INVALID_FILE.as_bytes().to_vec(),
    }
}

/// `{ success: true, data: { profiles: profiles.map((p) => ({ ...p, modes })) } }`.
pub fn profiles_response(profiles: &[Profile], modes: &Modes) -> Result<Response, Refusal> {
    response(profiles, Some(modes))
}

pub fn catalogue_response(profiles: &[Profile]) -> Result<Response, Refusal> {
    response(profiles, None)
}

fn response(profiles: &[Profile], modes: Option<&Modes>) -> Result<Response, Refusal> {
    list_response(
        "profiles",
        profiles,
        |body, profile| {
            append_profile_fields(body, profile, "");
            if let Some(modes) = modes {
                append_modes(body, modes.of(profile.provider));
            }
        },
        |_| Ok(()),
    )
}

pub fn plan_catalogue_response(
    accounts: &[PlanAccount],
    bindings: &[Option<usize>],
) -> Result<Response, Refusal> {
    list_response("accounts", accounts, append_plan_fields, |body| {
        body.push_str(r#","bindings":"#);
        append_bindings(body, bindings)
    })
}

pub fn plan_bindings_response(bindings: &[Option<usize>]) -> Result<Response, Refusal> {
    let mut body = String::from(r#"{"success":true,"data":{"bindings":"#);
    append_bindings(&mut body, bindings)?;
    json_response(body)
}

fn append_bindings(body: &mut String, bindings: &[Option<usize>]) -> Result<(), Refusal> {
    body.push_str(&serde_json::to_string(bindings).map_err(|_| Refusal::ResponseBound)?);
    Ok(())
}

fn append_plan_fields(body: &mut String, account: &PlanAccount) {
    let profile = &account.profile;
    body.push_str(r#""id":"#);
    quote(body, profile.id.units());
    body.push_str(r#","label":"#);
    quote(body, account.label.units());
    body.push_str(r#","provider":""#);
    body.push_str(profile.provider.as_str());
    body.push_str(r#"","configDir":"#);
    quote(body, profile.config_dir.units());
    body.push_str(r#","realDir":"#);
    quote(body, &account.real_dir.encode_utf16().collect::<Vec<_>>());
    if account.registered {
        body.push_str(r#","profileId":"#);
        quote(body, profile.id.units());
    }
    if let Some(name) = &account.acct_name {
        body.push_str(r#","acctName":"#);
        quote(body, &name.encode_utf16().collect::<Vec<_>>());
    }
    body.push_str(r#","isDefault":"#);
    body.push_str(if account.is_default { "true" } else { "false" });
    body.push_str(r#","profile":{"#);
    append_profile_fields(body, profile, "");
    body.push('}');
}

impl PlanAccount {
    pub(crate) fn wire(&self) -> String {
        let mut body = String::from("{");
        append_plan_fields(&mut body, self);
        body.push('}');
        body
    }
}

pub(super) fn append_profile_fields(body: &mut String, profile: &Profile, indent: &str) {
    let provider: Vec<_> = profile.provider.as_str().encode_utf16().collect();
    let fields = [
        ("id", profile.id.units()),
        ("label", profile.label.units()),
        ("provider", &provider),
        ("configDir", profile.config_dir.units()),
        ("openCodeDataDir", profile.open_code_data_dir.units()),
    ];
    for (index, (key, value)) in fields.into_iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        body.push_str(indent);
        body.push('"');
        body.push_str(key);
        body.push_str(if indent.is_empty() { "\":" } else { "\": " });
        quote(body, value);
    }
}

/// Existing console format with two-space indentation and one trailing newline.
pub fn encode_file(profiles: &[Profile]) -> Result<Vec<u8>, InvalidFile> {
    let mut body = String::from("[");
    for (index, profile) in profiles.iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        body.push_str("\n  {");
        append_profile_fields(&mut body, profile, "\n    ");
        body.push_str("\n  }");
    }
    body.push_str(if profiles.is_empty() { "]\n" } else { "\n]\n" });
    let raw = body.into_bytes();
    if raw.len() > MAX_FILE_BYTES || super::parse_file(&raw, super::Platform::Posix)? != profiles {
        return Err(InvalidFile);
    }
    Ok(raw)
}

fn list_response<T>(
    name: &str,
    items: &[T],
    append_fields: impl Fn(&mut String, &T),
    append_details: impl FnOnce(&mut String) -> Result<(), Refusal>,
) -> Result<Response, Refusal> {
    let mut body = format!(r#"{{"success":true,"data":{{"{name}":["#);
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        body.push('{');
        append_fields(&mut body, item);
        body.push('}');
        // The body only grows, so stop as soon as the finished reply could no longer fit.
        if body.len() + 3 > MAX_RESPONSE_BYTES {
            return Err(Refusal::ResponseBound);
        }
    }
    body.push(']');
    append_details(&mut body)?;
    json_response(body)
}

fn json_response(mut body: String) -> Result<Response, Refusal> {
    body.push_str("}}");
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(Refusal::ResponseBound);
    }
    Ok(Response {
        status: 200,
        body: body.into_bytes(),
    })
}

fn append_modes(body: &mut String, modes: &[String]) {
    body.push_str(r#","modes":["#);
    for (position, mode) in modes.iter().enumerate() {
        if position > 0 {
            body.push(',');
        }
        quote(body, &mode.encode_utf16().collect::<Vec<_>>());
    }
    body.push(']');
}
