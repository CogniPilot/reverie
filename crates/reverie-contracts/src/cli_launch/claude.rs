//! The ordered launch plan consumed by the account-local Claude transcript selector.
use super::{InvalidLaunch, Parameters, as_object, document, equals, field, list, token, units};
use crate::js_json::{self, Object, Value};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptPlan {
    resumes: Vec<Resume>,
    fresh: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    id: String,
    command: String,
}

impl TranscriptPlan {
    /// Read the exact wire passed to the provider-side selector.
    pub fn parse(raw: &str) -> Option<Self> {
        let plan: Self = serde_json::from_str(raw).ok()?;
        (plan.resumes.len() <= 3
            && plan
                .resumes
                .iter()
                .all(|resume| valid_id(&text(&resume.id))))
        .then_some(plan)
    }

    pub fn ids(&self) -> Vec<String> {
        self.resumes
            .iter()
            .map(|resume| resume.id.clone())
            .collect()
    }

    pub fn command(self, transcript: Option<usize>) -> Option<String> {
        match transcript {
            Some(index) => self
                .resumes
                .into_iter()
                .nth(index)
                .map(|choice| choice.command),
            None => Some(self.fresh),
        }
    }
}

/// Wrap command legs supplied by the existing transport-specific renderers.
pub fn render_transcript_plan(wire: &str) -> Result<Vec<u16>, InvalidLaunch> {
    let plan = document(wire)?;
    if plan.len() != 2 {
        return Err(InvalidLaunch);
    }
    let fresh = field(&plan, "fresh").ok_or(InvalidLaunch)?;
    let mut resumes = Vec::new();
    for candidate in list(&plan, "resumes").ok_or(InvalidLaunch)? {
        let candidate = as_object(candidate).ok_or(InvalidLaunch)?;
        if candidate.len() != 2 {
            return Err(InvalidLaunch);
        }
        let id = field(candidate, "id").ok_or(InvalidLaunch)?;
        let command = field(candidate, "command").ok_or(InvalidLaunch)?;
        resumes.push((id.to_vec(), command.to_vec()));
    }
    Ok(wrap(resumes, fresh.to_vec()))
}

pub(super) fn render_registry(
    launch: &Object,
    mut parameters: Parameters<'_>,
    mut candidates: Vec<Vec<u16>>,
) -> Result<Vec<u16>, InvalidLaunch> {
    let session = field(&parameters.engine, "sessionId")
        .filter(|id| !id.is_empty())
        .ok_or(InvalidLaunch)?;
    candidates.extend(
        parameters
            .values
            .get("resumeId")
            .and_then(units)
            .map(<[u16]>::to_vec),
    );
    candidates.push(session.to_vec());
    let variants = list(launch, "variants").ok_or(InvalidLaunch)?;
    let resume = variant(variants, "resume")?;
    let fresh = render_variant(variant(variants, "new")?, &parameters)?;
    let mut resumes = Vec::new();
    for id in matching_ids(parameters.specs, candidates) {
        parameters.values.set("resumeId", Value::String(id.clone()));
        let command = render_variant(resume, &parameters)?;
        resumes.push((id, command));
    }
    Ok(wrap(resumes, fresh))
}

fn matching_ids(specs: &Object, ids: Vec<Vec<u16>>) -> impl Iterator<Item = Vec<u16>> {
    let pattern = specs
        .get("resumeId")
        .and_then(as_object)
        .filter(|spec| field(spec, "type").is_some_and(|kind| equals(kind, "token")))
        .and_then(|spec| String::from_utf16(field(spec, "pattern")?).ok());
    ids.into_iter().filter(move |id| {
        pattern
            .as_deref()
            .is_some_and(|pattern| token::matches(pattern, id))
    })
}

fn variant<'a>(variants: &'a [Value], name: &str) -> Result<&'a Object, InvalidLaunch> {
    variants
        .iter()
        .filter_map(as_object)
        .find(|variant| field(variant, "id").is_some_and(|id| equals(id, name)))
        .ok_or(InvalidLaunch)
}

fn render_variant(
    variant: &Object,
    parameters: &Parameters<'_>,
) -> Result<Vec<u16>, InvalidLaunch> {
    let mut command = Vec::new();
    if parameters.condition(variant.get("when")) {
        parameters.write_arguments(list(variant, "args").ok_or(InvalidLaunch)?, &mut command)?;
    }
    Ok(command)
}

fn wrap(resumes: Vec<(Vec<u16>, Vec<u16>)>, fresh: Vec<u16>) -> Vec<u16> {
    let mut seen = HashSet::new();
    let resumes = resumes
        .into_iter()
        .filter(|(id, _)| valid_id(id) && seen.insert(id.clone()))
        .map(|(id, command)| {
            object([
                ("id", Value::String(id)),
                ("command", Value::String(command)),
            ])
        })
        .collect();
    let plan = object([
        ("resumes", Value::Array(resumes)),
        ("fresh", Value::String(fresh)),
    ]);
    let mut wire = String::new();
    js_json::stringify(&plan, &mut wire);
    let mut script = text(concat!(
        "command -v reverie-backend >/dev/null 2>&1 || { printf '%s\\n' ",
        "'Reverie: native Claude transcript selector unavailable; launch withheld.' >&2; exit 78; }\n",
        "exec reverie-backend --claude-launch ",
    ));
    token::write_single(&text(&wire), &mut script);
    let mut program = text("/bin/sh -c ");
    token::write_single(&script, &mut program);
    program
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    let mut object = Object::default();
    for (name, value) in fields {
        object.set(name, value);
    }
    Value::Object(object)
}

fn valid_id(id: &[u16]) -> bool {
    token::matches("id-dotted", id)
}

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_launch::{STOCK_CLAUDE_LAUNCH, render};

    #[test]
    fn stock_render_orders_distinct_transcripts_before_the_fresh_leg() {
        let program = render(
            STOCK_CLAUDE_LAUNCH,
            r#"{"resumeId":"beef","claudeMode":"auto"}"#,
            r#"{"sessionId":"face"}"#,
            HashSet::new(),
            ["cafe", "outside-pattern", "beef", "cafe"]
                .into_iter()
                .map(text)
                .collect(),
        )
        .unwrap();
        let program = String::from_utf16(&program).unwrap();
        let positions = ["cafe", "beef", "face"].map(|id| {
            let marker = format!(r#""id":"{id}""#);
            assert_eq!(program.matches(&marker).count(), 1);
            program.find(&marker).unwrap()
        });
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(!program.contains("outside-pattern"));
        assert!(program.contains(r#""fresh":"claude --permission-mode auto --session-id "#));
    }

    #[test]
    fn consumer_keeps_the_legacy_wire_and_refuses_invalid_or_extra_candidates() {
        let wire = r#"{"resumes":[{"id":"safe.id","command":"first"},{"id":"older","command":"second"}],"fresh":"new"}"#;
        let plan = TranscriptPlan::parse(wire).unwrap();
        assert_eq!(plan.ids(), ["safe.id", "older"]);
        assert_eq!(plan.command(Some(1)).as_deref(), Some("second"));
        assert_eq!(
            TranscriptPlan::parse(wire)
                .unwrap()
                .command(None)
                .as_deref(),
            Some("new")
        );
        assert!(TranscriptPlan::parse(&wire.replace("safe.id", "with spaces")).is_none());
        let candidate = r#"{"id":"a","command":"resume"}"#;
        let oversized = format!(
            r#"{{"resumes":[{candidate},{candidate},{candidate},{candidate}],"fresh":"new"}}"#
        );
        assert!(TranscriptPlan::parse(&oversized).is_none());
    }
}
