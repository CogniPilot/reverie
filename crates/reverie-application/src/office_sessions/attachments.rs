//! Live attachment history and terminal attachment requests for one session.
use reverie_contracts::js_json::{Object, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fmt::Write;

const HISTORY_LIMIT: usize = 100;
const REQUEST_LIMIT: usize = 200;

#[derive(Default)]
pub struct SessionAttachments {
    history: VecDeque<Entry>,
    requests: VecDeque<Vec<u16>>,
}

#[derive(PartialEq, Eq)]
enum Key {
    External(Vec<u16>),
    Detected(Vec<u16>),
}

struct Entry {
    key: Key,
    row: Object,
}

impl SessionAttachments {
    pub fn claim_request(&mut self, key: Vec<u16>) -> bool {
        if self.requests.contains(&key) {
            return false;
        }
        self.requests.push_front(key);
        self.requests.truncate(REQUEST_LIMIT);
        true
    }

    pub fn upsert(&mut self, value: Value) {
        let Value::Object(row) = value else {
            return;
        };
        let Some(name) = nonempty_string(&row, "fileName") else {
            return;
        };
        if !row
            .get("source")
            .is_some_and(reverie_contracts::js_json::truthy)
        {
            return;
        }
        let key = match nonempty_string(&row, "externalPath").filter(|_| external(&row)) {
            Some(path) => Key::External(path.to_vec()),
            None => Key::Detected(
                nonempty_string(&row, "relativePath")
                    .unwrap_or(name)
                    .to_vec(),
            ),
        };
        self.history.retain(|previous| previous.key != key);
        self.history.push_front(Entry { key, row });
        self.history.truncate(HISTORY_LIMIT);
    }

    pub fn restore(&mut self, saved: Value) {
        self.history.clear();
        if let Value::Array(items) = saved {
            for item in items.into_iter().rev() {
                self.upsert(item);
            }
        }
    }

    pub fn public_history(&self) -> Value {
        Value::Array(
            self.history
                .iter()
                .map(|item| Value::Object(public_row(item.row.clone())))
                .collect(),
        )
    }

    pub fn saved_history(&self) -> Option<Value> {
        (!self.history.is_empty()).then(|| {
            Value::Array(
                self.history
                    .iter()
                    .map(|item| Value::Object(item.row.clone()))
                    .collect(),
            )
        })
    }
}

pub fn public_row(mut row: Object) -> Object {
    if external(&row) {
        let name = nonempty_string(&row, "fileName").unwrap_or_default();
        let source = nonempty_string(&row, "externalPath")
            .or_else(|| nonempty_string(&row, "id"))
            .unwrap_or(name);
        row.set("id", Value::String(external_id(source, name)));
    }
    row.remove_named("externalPath");
    row
}

pub fn external_id(path: &[u16], name: &[u16]) -> Vec<u16> {
    let hash = Sha256::digest(String::from_utf16_lossy(path));
    let mut prefix = String::from("external:");
    for byte in hash.iter().take(8) {
        write!(prefix, "{byte:02x}").expect("writing to a string cannot fail");
    }
    prefix.push(':');
    prefix.encode_utf16().chain(name.iter().copied()).collect()
}

fn external(row: &Object) -> bool {
    nonempty_string(row, "source")
        .is_some_and(|source| source.iter().copied().eq("external".encode_utf16()))
}

fn nonempty_string<'a>(row: &'a Object, key: &str) -> Option<&'a [u16]> {
    match row.get(key) {
        Some(Value::String(value)) if !value.is_empty() => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_requests_do_not_extend_the_original_slot() {
        let mut attachments = SessionAttachments::default();
        let first = vec![0];
        assert!(attachments.claim_request(first.clone()));
        for index in 1..=REQUEST_LIMIT {
            assert!(!attachments.claim_request(first.clone()));
            assert!(attachments.claim_request(vec![u16::try_from(index).unwrap()]));
        }
        assert!(attachments.claim_request(first));
    }

    #[test]
    fn restored_external_files_keep_private_data_and_legacy_public_ids() {
        let wire = r#"[{"source":"external","fileName":"report-\ud800.pdf","id":"/outside/report.pdf","externalPath":"/outside/report.pdf"}]"#;
        let saved = reverie_contracts::js_json::parse(wire, 8).unwrap();
        let mut attachments = SessionAttachments::default();
        attachments.restore(saved.clone());

        assert_eq!(attachments.saved_history(), Some(saved));
        let mut public = String::new();
        reverie_contracts::js_json::stringify(&attachments.public_history(), &mut public);
        assert_eq!(
            public,
            r#"[{"source":"external","fileName":"report-\ud800.pdf","id":"external:fa376ee9260ab745:report-\ud800.pdf"}]"#
        );
    }
}
