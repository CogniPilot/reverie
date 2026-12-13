//! Owner TOTP verification and replay protection under the account transaction.
use super::invalid;
use crate::error::Result;
use hmac::{Hmac, Mac};
use sha1::Sha1;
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

pub(super) fn new_secret() -> Result<String> {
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
pub(super) fn match_step(secret: &str, code: &str, now_ms: u64) -> Option<u64> {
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
