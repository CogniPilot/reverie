use super::{
    INVALID, OfficeRequest, Origin, ReadError, RequestMethod, Result, connection, encode_component,
    request_origin,
};
use clap::Subcommand;
use reverie_contracts::{
    js_json::{self, Value},
    subscription_profiles_v1::PATH,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[derive(Subcommand)]
pub(super) enum Action {
    /// Register a named account profile. Provider sign-in is a separate operation.
    Add {
        /// Label shown in the plan catalogue.
        label: String,
        /// Subscription provider for the account.
        #[arg(long, value_parser = ["anthropic", "openai"])]
        provider: String,
        /// Absolute login directory on the Office. The Office allocates one when omitted.
        #[arg(long)]
        config_dir: Option<String>,
    },
    /// Change the label of an existing profile by its ID.
    Rename { id: String, label: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Registration<'a> {
    label: &'a str,
    provider: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_dir: Option<&'a str>,
}

#[derive(Deserialize)]
struct Reply {
    success: bool,
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    profiles: Option<Box<RawValue>>,
    profile: Option<Box<RawValue>>,
}

pub(super) fn run(
    action: Option<&Action>,
    human: bool,
    origin: Origin<'_>,
    mut request: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> Result<(String, String)> {
    if !human {
        return Err(super::HUMAN);
    }
    let (base, mut credentials) = connection(human, origin)?;
    let mut url = format!("{base}{PATH}");
    let (method, body, verb) = match action {
        Some(Action::Add {
            label,
            provider,
            config_dir,
        }) => (
            RequestMethod::Post,
            Some(
                serde_json::to_string(&Registration {
                    label,
                    provider,
                    config_dir: config_dir.as_deref(),
                })
                .map_err(|_| INVALID)?,
            ),
            Some("Registered"),
        ),
        Some(Action::Rename { id, label }) => {
            if !reverie_contracts::plan_move_status::valid_id(id) {
                return Err((
                    "invalid_profile_id",
                    "Use a profile ID from the account list",
                ));
            }
            url.push('/');
            encode_component(&mut url, id);
            (
                RequestMethod::Patch,
                Some(serde_json::json!({"label":label}).to_string()),
                Some("Renamed"),
            )
        }
        None => (RequestMethod::Get, None, None),
    };
    if body.is_some() {
        credentials.headers.push(("Origin", request_origin(&base)?));
        credentials
            .headers
            .push(("Content-Type", "application/json".into()));
    }
    let raw = request(OfficeRequest {
        method,
        url: &url,
        headers: &credentials.headers,
        body: body.as_deref(),
    })
    .map_err(profile_refusal)?;
    report(&raw, verb)
}

fn profile_refusal(error: ReadError) -> (&'static str, &'static str) {
    match error.without_message() {
        ReadError::Status(401 | 403) => ("refused", "Office refused this identity or action"),
        ReadError::Status(409) => ("conflict", "Another account already has that label"),
        ReadError::Status(400) => ("invalid_profile", "Office rejected the account profile"),
        ReadError::Status(404) => ("missing_profile", "No such account profile"),
        _ => (
            "unavailable",
            "Refresh the profile list before retrying an unconfirmed change",
        ),
    }
}

fn report(raw: &str, verb: Option<&str>) -> Result<(String, String)> {
    let Reply {
        success: true,
        data,
    } = serde_json::from_str(raw).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let output = if verb.is_some() {
        data.profile
    } else {
        data.profiles
    }
    .ok_or(INVALID)?;
    let value = js_json::parse_unique(output.get(), 20).map_err(|_| INVALID)?;
    let lines = match (verb, value) {
        (Some(verb), row @ Value::Object(_)) => format!("{verb} {}", line(&row)?),
        (None, Value::Array(rows)) if rows.is_empty() => "No subscription profiles".into(),
        (None, Value::Array(rows)) => rows
            .iter()
            .map(line)
            .collect::<Result<Vec<_>>>()?
            .join("\n"),
        _ => return Err(INVALID),
    };
    Ok((output.get().to_owned(), lines))
}

fn line(row: &Value) -> Result<String> {
    let Value::Object(fields) = row else {
        return Err(INVALID);
    };
    let text = |key| match fields.get(key) {
        Some(Value::String(units)) => Ok(String::from_utf16_lossy(units)),
        _ => Err(INVALID),
    };
    Ok(format!(
        "{:?}  {:?}  {:?}",
        text("id")?,
        text("label")?,
        text("provider")?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_matching_shapes_and_escapes_terminal_labels() {
        let profile = r#"{"id":"work","label":"Team\ud800\nCodex","provider":"openai"}"#;
        let created = format!(r#"{{"success":true,"data":{{"profile":{profile}}}}}"#);
        let (wire, label) = report(&created, Some("Registered")).unwrap();
        assert_eq!(wire, profile);
        assert!(label.contains(r#""Team�\nCodex""#));
        assert!(!label.contains('\n'));
        assert!(report(&created, None).is_err());
        let listed = format!(r#"{{"success":true,"data":{{"profiles":[{profile}]}}}}"#);
        assert_eq!(report(&listed, None).unwrap().0, format!("[{profile}]"));
        assert!(report(&listed, Some("Renamed")).is_err());
    }
}
