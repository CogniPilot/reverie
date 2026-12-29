//! A single owned view of session rows for HTTP and the initial SSE snapshot.
use super::{Value, js_json, project};
use reverie_core::live_sessions::{LiveSessions, SessionAccess, SessionListRead};

struct Row {
    id: Vec<u16>,
    owner: Option<Vec<u16>>,
    public: String,
}

pub struct SessionList {
    original: SessionListRead,
    rows: Vec<Row>,
}

impl SessionList {
    pub fn from_observations(
        wire: &str,
        original: SessionListRead,
        live: &LiveSessions,
    ) -> Option<Self> {
        let Value::Array(rows) = js_json::parse_unique(wire, 128).ok()? else {
            return None;
        };
        let rows = rows
            .into_iter()
            .map(Row::from_observation)
            .collect::<Option<Vec<_>>>()?;
        let identities = rows
            .iter()
            .map(|row| (row.id.as_slice(), row.owner.as_deref()));
        original
            .matches(live, identities)
            .then_some(Self { original, rows })
    }

    /// A changed registration or owner invalidates the entire observation,
    /// including the responses used by admins and the initial SSE snapshot.
    pub fn array(&self, live: &LiveSessions, access: &SessionAccess) -> Option<String> {
        if !self.original.current(live) {
            return None;
        }
        let mut body = String::from("[");
        for row in &self.rows {
            if !access.allows(row.owner.as_deref()) {
                continue;
            }
            if body.len() != 1 {
                body.push(',');
            }
            body.push_str(&row.public);
        }
        body.push(']');
        Some(body)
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
pub(super) mod tests {
    use super::*;
    use reverie_core::live_sessions::{SessionIdentity, SessionOrigin};
    use std::rc::Rc;

    pub(crate) fn register(
        live: &mut LiveSessions,
        id: &str,
        owner: Option<&str>,
    ) -> Rc<SessionIdentity> {
        let session = SessionIdentity::new(
            id.encode_utf16().collect(),
            SessionOrigin::default(),
            owner.map(|name| name.encode_utf16().collect()),
            Default::default(),
        );
        live.register(Rc::clone(&session), false).unwrap();
        session
    }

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
        let mut live = LiveSessions::default();
        register(&mut live, "still-mine", Some("alice"));
        let sold = register(&mut live, "sold", Some("alice"));
        register(&mut live, "foreign", Some("bob"));
        let parse = |wire| SessionList::from_observations(wire, live.read_list().unwrap(), &live);
        let list = parse(&wire).unwrap();
        let user = SessionAccess::for_user(true, false, "alice".encode_utf16().collect());
        let admin = SessionAccess::for_user(true, true, vec![]);
        assert!(list.array(&live, &admin).unwrap().contains("foreign"));
        sold.set_owner(Some("bob".encode_utf16().collect()));
        assert!(list.array(&live, &user).is_none());
        assert!(list.array(&live, &admin).is_none());
        assert!(parse(&wire).is_none());
        let list =
            parse(&wire.replace(r#""sold","owner":"alice""#, r#""sold","owner":"bob""#)).unwrap();
        let filtered = list.array(&live, &user).unwrap();
        assert!(filtered.contains(r#""id":"still-mine""#));
        assert!(!filtered.contains("sold") && !filtered.contains("foreign"));
        let all = list.array(&live, &admin).unwrap();
        assert!(all.contains("sold") && all.contains("foreign"));
    }
}
