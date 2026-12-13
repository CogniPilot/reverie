//! Owner TOTP verification and replay protection under the account transaction.
use super::{Operation, invalid, transact};
use crate::error::Result;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha1::Sha1;
use std::{borrow::Cow, path::Path, time::Duration};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const STEP_MS: u64 = 30_000;
const MAX_SECRET_BYTES: usize = 512;

fn encode_base32(input: &[u8]) -> String {
    let mut encoded = String::new();
    let (mut value, mut bits) = (0u32, 0u32);
    for byte in input {
        value = value << 8 | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            encoded.push(char::from(ALPHABET[((value >> bits) & 31) as usize]));
        }
    }
    if bits != 0 {
        encoded.push(char::from(ALPHABET[((value << (5 - bits)) & 31) as usize]));
    }
    encoded
}

fn decode_base32(input: &str) -> Option<Zeroizing<Vec<u8>>> {
    if input.len() > MAX_SECRET_BYTES {
        return None;
    }
    let mut decoded = Zeroizing::new(Vec::new());
    let (mut value, mut bits) = (0u32, 0u32);
    for symbol in input
        .chars()
        .filter(|c| !separator(*c))
        .flat_map(char::to_uppercase)
    {
        let digit = ALPHABET
            .iter()
            .position(|&byte| char::from(byte) == symbol)?;
        value = value << 5 | u32::try_from(digit).ok()?;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            decoded.push((value >> bits).to_le_bytes()[0]);
        }
    }
    (!decoded.is_empty()).then_some(decoded)
}

fn separator(c: char) -> bool {
    // Match the separators accepted by the deployed Base32 reader.
    matches!(c, '=' | '-' | '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub fn new_secret() -> Result<String> {
    let mut bytes = Zeroizing::new([0u8; 20]);
    getrandom::getrandom(bytes.as_mut()).map_err(|_| invalid())?;
    Ok(encode_base32(bytes.as_ref()))
}

fn hotp(mut mac: Hmac<Sha1>, step: u64) -> u32 {
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 15);
    u32::from_be_bytes([
        digest[offset] & 127,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ])
}

fn decimal_digits(mut code: u32) -> [u8; 6] {
    let mut digits = [b'0'; 6];
    for digit in digits.iter_mut().rev() {
        *digit = b'0' + (code % 10).to_le_bytes()[0];
        code /= 10;
    }
    digits
}

/// Verify the previous, current and next steps without returning early on a match.
pub fn match_step(secret: &str, code: &str, now_ms: u64) -> Option<u64> {
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let key = decode_base32(secret)?;
    let mac = Hmac::<Sha1>::new_from_slice(&key).ok()?;
    let now = now_ms / STEP_MS;
    let mut accepted = None;
    for step in [now.checked_sub(1), Some(now), now.checked_add(1)]
        .into_iter()
        .flatten()
    {
        let matches = bool::from(
            decimal_digits(hotp(mac.clone(), step))
                .as_slice()
                .ct_eq(code.as_bytes()),
        );
        if matches && accepted.is_none() {
            accepted = Some(step);
        }
    }
    accepted
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Attempt {
    pub account_id: Option<String>,
    pub epoch: u64,
    pub enabled_at: f64,
    pub secret: String,
    pub code: String,
    pub now_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Accepted,
    BadCode,
    ReusedCode,
    Changed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account<'a> {
    account_id: Option<String>,
    epoch: u64,
    #[serde(borrow)]
    totp: Option<Authenticator<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Authenticator<'a> {
    enabled_at: f64,
    #[serde(borrow)]
    secret: Cow<'a, str>,
    #[serde(borrow)]
    last_step: &'a RawValue,
}

fn replace_step(input: &[u8], old_step: &RawValue, step: u64) -> Result<Vec<u8>> {
    let number = old_step.get();
    // The serde decoder borrows the numeric token from this exact input.
    let start = number
        .as_ptr()
        .addr()
        .checked_sub(input.as_ptr().addr())
        .ok_or_else(invalid)?;
    let end = start.checked_add(number.len()).ok_or_else(invalid)?;
    let prefix = input.get(..start).ok_or_else(invalid)?;
    let suffix = input.get(end..).ok_or_else(invalid)?;
    Ok([prefix, step.to_string().as_bytes(), suffix].concat())
}

fn next(input: Option<&[u8]>, attempt: &Attempt) -> Result<(Outcome, Option<Vec<u8>>)> {
    let Some(input) = input else {
        return Ok((Outcome::Changed, None));
    };
    let account: Account<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    let Some(totp) = account.totp.filter(|active| {
        active.secret == attempt.secret && active.enabled_at == attempt.enabled_at
    }) else {
        return Ok((Outcome::Changed, None));
    };
    if account.account_id != attempt.account_id || account.epoch != attempt.epoch {
        return Ok((Outcome::Changed, None));
    }
    let Some(step) = match_step(&totp.secret, &attempt.code, attempt.now_ms) else {
        return Ok((Outcome::BadCode, None));
    };
    let last: i64 = serde_json::from_str(totp.last_step.get()).map_err(|_| invalid())?;
    if i128::from(step) <= i128::from(last) {
        return Ok((Outcome::ReusedCode, None));
    }
    Ok((
        Outcome::Accepted,
        Some(replace_step(input, totp.last_step, step)?),
    ))
}

/// Verify the currently selected authenticator and persist its step before reporting acceptance.
pub fn consume(path: &Path, wait: Duration, attempt: &Attempt) -> Result<Outcome> {
    let mut outcome = Outcome::Changed;
    transact(path, Operation::Edit, wait, |account| {
        let (observed, updated) = next(account, attempt)?;
        outcome = observed;
        Ok(updated)
    })?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_the_published_sha1_vectors_and_enrollment_encoding() {
        let key = b"12345678901234567890";
        let secret = encode_base32(key);
        assert_eq!(&*decode_base32(&secret).unwrap(), key);
        let mac = Hmac::<Sha1>::new_from_slice(key).unwrap();
        for (seconds, expected) in [
            (59, 94287082),
            (1_111_111_109, 7081804),
            (1_111_111_111, 14050471),
            (1_234_567_890, 89005924),
            (2_000_000_000, 69279037),
            (20_000_000_000, 65353130),
        ] {
            assert_eq!(hotp(mac.clone(), seconds / 30) % 100_000_000, expected);
        }
        let generated = new_secret().unwrap();
        assert_eq!(generated.len(), 32);
        assert_eq!(decode_base32(&generated).unwrap().len(), 20);
        assert_eq!(match_step(&secret, "287082", 30_000), Some(1));
        assert_eq!(match_step(&secret, "287082", 60_000), Some(1));
        assert_eq!(match_step(&secret, "287082", 90_000), None);
    }
}
