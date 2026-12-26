//! Query validation for non-effecting input receipt inspection.
use super::{MAX_INPUT_SEQUENCE, valid_input_fingerprint};
use crate::js_json::{self, Object, Value};

pub const MAX_PAIRED_CLIENT_UNITS: usize = 128;

pub struct ReceiptQuery {
    pub client_id: Vec<u16>,
    pub seq: u64,
    pub fingerprint: String,
}

pub fn sequence(raw: &str) -> Option<u64> {
    let seq = raw.parse::<u64>().ok()?;
    (seq <= MAX_INPUT_SEQUENCE && seq.to_string() == raw).then_some(seq)
}

/// Retain the paired Console's UTF-16 client IDs.
pub fn paired(json: &str) -> Option<ReceiptQuery> {
    let Value::Object(query) = js_json::parse(json, 4).ok()? else {
        return None;
    };
    if query.len() != 3 {
        return None;
    }
    let client = field(&query, "clientId")?;
    if client.len() > MAX_PAIRED_CLIENT_UNITS {
        return None;
    }
    let seq = sequence(&String::from_utf16(field(&query, "seq")?).ok()?)?;
    let fingerprint = String::from_utf16(field(&query, "fingerprint")?).ok()?;
    valid_input_fingerprint(&fingerprint).then(|| ReceiptQuery {
        client_id: client.to_vec(),
        seq,
        fingerprint,
    })
}

fn field<'a>(query: &'a Object, name: &str) -> Option<&'a [u16]> {
    match query.get(name)? {
        Value::String(value) => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_exact_sequence_spelling_and_preserves_paired_client_code_units() {
        assert_eq!(sequence("9007199254740991"), Some(MAX_INPUT_SEQUENCE));
        for invalid in ["-1", "+1", "01", "1.2", "9007199254740992"] {
            assert_eq!(sequence(invalid), None);
        }
        let wire = format!(
            r#"{{"clientId":"\ud800","seq":"0","fingerprint":"{}"}}"#,
            "a".repeat(64)
        );
        assert_eq!(paired(&wire).unwrap().client_id, vec![0xd800]);
    }
}
