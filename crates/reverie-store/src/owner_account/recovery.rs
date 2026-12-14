//! Generate owner recovery codes and consume one against the installed SHA-256 records.
use super::{factor::replace_token, invalid};
use crate::error::Result;
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const SYMBOLS: usize = 12;
const COUNT: usize = 10;

pub(super) struct IssuedCode {
    pub(super) code: String,
    pub(super) hash: String,
}

fn digest(text: &str) -> String {
    let lower = Zeroizing::new(text.to_lowercase());
    let normalized = Zeroizing::new(
        lower
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .collect::<Vec<_>>(),
    );
    format!("{:x}", Sha256::digest(normalized.as_slice()))
}

fn generate() -> Result<String> {
    let mut code = String::with_capacity(SYMBOLS + 2);
    const SAMPLE_LIMIT: usize = 256 / ALPHABET.len() * ALPHABET.len();
    while code.len() < SYMBOLS + 2 {
        let mut sample = Zeroizing::new([0u8; 16]);
        getrandom::getrandom(sample.as_mut()).map_err(|_| invalid())?;
        for &byte in sample
            .iter()
            .filter(|&&byte| usize::from(byte) < SAMPLE_LIMIT)
        {
            if code.len() == SYMBOLS + 2 {
                break;
            }
            if matches!(code.len(), 4 | 9) {
                code.push('-');
            }
            code.push(char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
        }
    }
    Ok(code)
}

pub(super) fn issue() -> Result<Vec<IssuedCode>> {
    let mut issued = Vec::<IssuedCode>::with_capacity(COUNT);
    while issued.len() < COUNT {
        let code = generate()?;
        if issued.iter().all(|entry| entry.code != code) {
            issued.push(IssuedCode {
                hash: digest(&code),
                code,
            });
        }
    }
    Ok(issued)
}

#[derive(Deserialize)]
struct Account<'a> {
    #[serde(default, borrow)]
    recovery: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedCode<'a> {
    hash: String,
    #[serde(default, borrow, deserialize_with = "present_token")]
    used_at: Option<&'a RawValue>,
}

fn present_token<'de, D: Deserializer<'de>>(
    decoder: D,
) -> std::result::Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(decoder).map(Some)
}

impl SavedCode<'_> {
    fn used(&self) -> Result<bool> {
        let Some(token) = self.used_at else {
            return Ok(false);
        };
        let timestamp = serde_json::from_str::<Option<f64>>(token.get()).map_err(|_| invalid())?;
        Ok(timestamp.is_some_and(|value| value != 0.0))
    }
}

pub(super) fn remaining(input: &[u8]) -> Result<usize> {
    let account: Account<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    account.recovery.iter().try_fold(0, |count, entry| {
        let saved: SavedCode<'_> = serde_json::from_str(entry.get()).map_err(|_| invalid())?;
        Ok(count + usize::from(!saved.used()?))
    })
}

fn mark(input: &[u8], entry: &RawValue, previous: Option<&RawValue>, now: u64) -> Result<Vec<u8>> {
    let timestamp = now.max(1).to_string();
    if let Some(token) = previous {
        return replace_token(input, token, &timestamp);
    }
    let prefix = entry.get().strip_suffix('}').ok_or_else(invalid)?;
    replace_token(input, entry, &format!("{prefix},\"usedAt\":{timestamp}}}"))
}

pub(super) fn advance(input: &[u8], code: &str, now: u64) -> Result<Option<Vec<u8>>> {
    let account: Account<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    let digest = digest(code);
    let mut hit = None;
    let mut already_used = false;
    for entry in account.recovery {
        let saved: SavedCode<'_> = serde_json::from_str(entry.get()).map_err(|_| invalid())?;
        let matches = bool::from(saved.hash.as_bytes().ct_eq(digest.as_bytes()));
        if matches {
            already_used |= saved.used()?;
            hit = hit.or(Some((entry, saved.used_at)));
        }
    }
    match hit {
        Some((entry, previous)) if !already_used => mark(input, entry, previous, now).map(Some),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_legacy_code_spelling_and_every_unrelated_byte() {
        let hash = digest("k7qm-2xfa-9d3p");
        let account = format!(
            r#"{{ "epoch":3, "recovery":[{{"hash":"{hash}","unknown":true,"usedAt":null}},{{"hash":"other"}}] }}"#
        );
        let changed = advance(account.as_bytes(), " K7QM   2XFa 9D3P ", 42)
            .unwrap()
            .unwrap();
        assert_eq!(changed, account.replace("null", "42").as_bytes());
        assert!(advance(&changed, "k7qm-2xfa-9d3p", 43).unwrap().is_none());
        assert!(advance(account.as_bytes(), "wrong", 43).unwrap().is_none());
    }

    #[test]
    fn generates_distinct_codes_with_the_installed_format() {
        let codes = issue().unwrap();
        assert_eq!(codes.len(), COUNT);
        for (index, entry) in codes.iter().enumerate() {
            assert_eq!(entry.code.len(), 14);
            assert_eq!(entry.code.as_bytes()[4], b'-');
            assert_eq!(entry.code.as_bytes()[9], b'-');
            assert_eq!(entry.hash, digest(&entry.code));
            assert!(codes[..index].iter().all(|other| other.hash != entry.hash));
        }
    }
}
