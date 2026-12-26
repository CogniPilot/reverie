//! A single owned view of session rows for HTTP and the initial SSE snapshot.
use super::{Value, js_json, project};
use std::collections::HashSet;

struct Row {
    id: Vec<u16>,
    owner: Option<Vec<u16>>,
    public: String,
}

pub struct SessionList(Vec<Row>);

impl SessionList {
    pub fn from_observations(wire: &str) -> Option<Self> {
        let Value::Array(rows) = js_json::parse_unique(wire, 128).ok()? else {
            return None;
        };
        rows.into_iter()
            .map(Row::from_observation)
            .collect::<Option<Vec<_>>>()
            .map(Self)
    }

    /// A restricted read requires the owner captured in the row to match the
    /// authenticated username and the ID to be in that owner's live selection.
    pub fn array(&self, scope: Option<(&[u16], &HashSet<Vec<u16>>)>) -> String {
        let mut body = String::from("[");
        for row in &self.0 {
            if let Some((owner, live)) = scope
                && (owner.is_empty()
                    || row.owner.as_deref() != Some(owner)
                    || !live.contains(&row.id))
            {
                continue;
            }
            if body.len() != 1 {
                body.push(',');
            }
            body.push_str(&row.public);
        }
        body.push(']');
        body
    }
}

impl Row {
    fn from_observation(source: Value) -> Option<Self> {
        let projected = project(source)?;
        let Value::Object(state) = &projected else {
            return None;
        };
        let Value::String(id) = state.get("id")? else {
            return None;
        };
        let owner = match state.get("owner") {
            Some(Value::String(owner)) => Some(owner.clone()),
            None | Some(Value::Null) => None,
            _ => return None,
        };
        let mut public = String::new();
        js_json::stringify(&projected, &mut public);
        Some(Self {
            id: id.clone(),
            owner,
            public,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_current_owned_rows_are_visible_to_a_restricted_read() {
        let observation = |id: &str, owner: &str| {
            format!(
                r#"{{"state":{{"id":"{id}","owner":"{owner}","inputTokens":1,"outputTokens":2,"autoClearEnabled":false,"autoClearThreshold":1,"niceEnabled":false,"niceValue":0}},"observation":{{"claudeSessionId":null,"isWorking":false,"watching":null,"paneDialog":null,"lastPromptTime":0,"taskStats":{{}},"taskTree":[]}},"buffers":{{"messageCount":0}}}}"#
            )
        };
        let wire = format!(
            "[{},{},{}]",
            observation("still-mine", "alice"),
            observation("sold", "alice"),
            observation("foreign", "bob")
        );
        let list = SessionList::from_observations(&wire).unwrap();
        let ids = ["still-mine", "foreign"]
            .map(|id| id.encode_utf16().collect::<Vec<_>>())
            .into_iter()
            .collect();
        let filtered = list.array(Some((&"alice".encode_utf16().collect::<Vec<_>>(), &ids)));
        assert!(filtered.contains(r#""id":"still-mine""#));
        assert!(!filtered.contains("sold") && !filtered.contains("foreign"));
        let all = list.array(None);
        assert!(all.contains("sold") && all.contains("foreign"));
    }
}
