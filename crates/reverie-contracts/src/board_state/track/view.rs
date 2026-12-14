//! Read the same head and approval facts that the Board uses for writes.
use super::{
    REVIEW_KINDS, TRACK,
    record::{
        approved_body, display, encode, latest_review, list, marked, object, required, same_commit,
        text,
    },
};
use crate::{
    board_issues::BoardError,
    board_state::validation::Rule,
    js_json::{Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

pub struct View(Object);

impl View {
    pub fn checked(value: &Value) -> Result<Self> {
        match Rule::Object(TRACK).check(value) {
            Ok(Value::Object(record)) => Ok(Self(record)),
            _ => Err(BoardError::unavailable()),
        }
    }

    pub fn into_json(self) -> String {
        encode(Value::Object(self.0))
    }

    /// A reply confirms the requested body only when its last application matches.
    pub fn applied(&self, head: &str, digest: &str) -> Option<bool> {
        let requested = text(head);
        let latest = object(list(&self.0, "heads").ok()?.last()?).ok()?;
        if !same_commit(latest.get("sha")?, &requested) {
            return None;
        }
        let application = list(&self.0, "applied")
            .ok()?
            .last()
            .and_then(|item| object(item).ok())?;
        if !same_commit(application.get("head")?, &requested)
            || application.get("bodySha256")? != &text(digest)
        {
            return None;
        }
        let Value::Bool(approved) = application.get("approved")? else {
            return None;
        };
        Some(*approved)
    }

    pub fn lines(&self) -> Result<Vec<String>> {
        let track = &self.0;
        let heads = list(track, "heads")?;
        let Some(head) = heads.last().map(object).transpose()? else {
            return Ok(vec!["No track record yet.".into()]);
        };
        let mut lines = opening(track, head, heads.len())?;
        let sha = required(head, "sha")?;
        let reviews = list(track, "reviews")?;
        describe_reviews(reviews, sha, &mut lines);
        if let Some(applied) = latest_applied(track, sha)? {
            describe_applied(applied, approved_body(reviews, sha), &mut lines)?;
        }
        describe_checks(head, &mut lines)?;
        Ok(lines)
    }
}

fn opening(track: &Object, head: &Object, count: usize) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    if let Some(pr) = track.get("pr").map(object).transpose()? {
        let repository = field(pr, "repository");
        let number = encode(required(pr, "number")?.clone());
        lines.push(format!("pull request {repository}#{number}"));
    }
    let branch = track
        .get("branch")
        .map_or_else(String::new, |branch| format!(" ({})", terminal(branch)));
    lines.push(format!(
        "head {}{branch}, {count} head(s) so far",
        field(head, "sha")
    ));
    if let Some(base) = head.get("base") {
        lines.push(format!("base {}", terminal(base)));
    }
    if let Some(seal) = head.get("seal") {
        lines.push(format!("packet seal {}", short(seal)));
    }
    Ok(lines)
}

fn describe_reviews(reviews: &[Value], head: &Value, lines: &mut Vec<String>) {
    for kind in REVIEW_KINDS {
        let Some(review) = latest_review(reviews, head, kind) else {
            lines.push(format!("{kind}: no current review"));
            continue;
        };
        let body = review
            .get("bodySha256")
            .map_or_else(String::new, |body| format!(" on body {}", short(body)));
        lines.push(format!(
            "{kind}: {} by {}{body}",
            field(review, "verdict"),
            field(review, "by")
        ));
    }
    let superseded = reviews
        .iter()
        .filter_map(|review| object(review).ok())
        .filter(|review| marked(review.get("supersededAt")))
        .count();
    if superseded > 0 {
        lines.push(format!(
            "{superseded} earlier review(s) superseded by a later head"
        ));
    }
}

fn latest_applied<'a>(track: &'a Object, head: &Value) -> Result<Option<&'a Object>> {
    Ok(list(track, "applied")?
        .iter()
        .rev()
        .filter_map(|value| object(value).ok())
        .find(|entry| {
            entry
                .get("head")
                .is_some_and(|observed| same_commit(head, observed))
        }))
}

fn describe_applied(
    applied: &Object,
    current: Option<&Value>,
    lines: &mut Vec<String>,
) -> Result<()> {
    let digest = required(applied, "bodySha256")?;
    let body = short(digest);
    let prior = if applied.get("approved") == Some(&Value::Bool(true)) {
        "approved when applied"
    } else {
        "NOT approved when applied"
    };
    let now = match current {
        Some(current) if current == digest => "approved now".into(),
        Some(current) => format!(
            "NOT approved now (the current text GO is for body {})",
            short(current)
        ),
        None => "NOT approved now (no current text GO)".into(),
    };
    lines.extend([
        format!("body applied {body}: {prior}"),
        format!("body {body}: {now}"),
    ]);
    Ok(())
}

fn describe_checks(head: &Object, lines: &mut Vec<String>) -> Result<()> {
    for gate in list(head, "gates")? {
        let gate = object(gate)?;
        let note = gate
            .get("note")
            .map_or_else(String::new, |note| format!(" ({})", terminal(note)));
        lines.push(format!(
            "gate {}: {}{note}",
            field(gate, "name"),
            field(gate, "state")
        ));
    }
    let mut latest: Vec<(&Value, &Object)> = Vec::new();
    for check in list(head, "ci")? {
        let check = object(check)?;
        let name = required(check, "name")?;
        if let Some((_, current)) = latest.iter_mut().find(|(seen, _)| *seen == name) {
            *current = check;
        } else {
            latest.push((name, check));
        }
    }
    for (name, check) in latest {
        lines.push(format!(
            "CI {}: {} (observed by {}; not merge authority)",
            terminal(name),
            field(check, "conclusion"),
            field(check, "by")
        ));
    }
    Ok(())
}

fn field(record: &Object, name: &str) -> String {
    record.get(name).map(terminal).unwrap_or_default()
}

fn terminal(value: &Value) -> String {
    display(value).chars().filter(|c| !c.is_control()).collect()
}

fn short(value: &Value) -> String {
    display(value).chars().take(8).collect()
}
