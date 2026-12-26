//! Keep the installed scrypt record format while deriving and verifying in Rust.
use scrypt::{Params, scrypt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const SALT_BYTES: usize = 32;
const HASH_BYTES: usize = 64;
const MAX_MEMORY: u128 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Cost {
    #[serde(rename = "N")]
    n: u32,
    r: u32,
    p: u32,
}

pub const OWNER_COST: Cost = Cost {
    n: 32_768,
    r: 8,
    p: 1,
};

impl Cost {
    fn parameters(self) -> Option<Params> {
        if self.n < 2 || !self.n.is_power_of_two() {
            return None;
        }
        // Keep the former OpenSSL limit on the B, V and two scratch buffers.
        let memory = 128 * u128::from(self.r) * (u128::from(self.n) + u128::from(self.p) + 2);
        if memory > MAX_MEMORY {
            return None;
        }
        Params::new(u8::try_from(self.n.trailing_zeros()).ok()?, self.r, self.p).ok()
    }
}

#[derive(Deserialize)]
pub struct Record<'a> {
    algo: &'a str,
    #[serde(flatten)]
    cost: Cost,
    salt: &'a str,
    hash: &'a str,
}

fn hex(input: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    input
        .iter()
        .flat_map(|&byte| {
            [
                char::from(DIGITS[usize::from(byte >> 4)]),
                char::from(DIGITS[usize::from(byte & 15)]),
            ]
        })
        .collect()
}

fn unhex(input: &str) -> Option<Vec<u8>> {
    if !input.len().is_multiple_of(2) || !input.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    input
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn derive(password: &[u8], salt: &[u8], cost: Cost, len: usize) -> Option<Zeroizing<Vec<u8>>> {
    let params = cost.parameters()?;
    let mut output = Zeroizing::new(vec![0; len]);
    scrypt(password, salt, &params, &mut output).ok()?;
    Some(output)
}

fn verify(password: &[u8], record: Record<'_>) -> Option<bool> {
    if record.algo != "scrypt" || record.hash.is_empty() {
        return Some(false);
    }
    let salt = unhex(record.salt)?;
    let expected = Zeroizing::new(unhex(record.hash)?);
    let derived = derive(password, &salt, record.cost, expected.len())?;
    Some(bool::from(derived.as_slice().ct_eq(expected.as_slice())))
}

pub fn verify_installed(password: &[u8], record: &RawValue) -> bool {
    serde_json::from_str(record.get())
        .ok()
        .is_some_and(|record| verify_record(password, record))
}

pub(super) fn valid_message_owner_record(record: &RawValue) -> bool {
    serde_json::from_str::<Record<'_>>(record.get()).is_ok_and(|record| {
        record.algo == "scrypt"
            && record.cost.n.is_power_of_two()
            && (2..=1 << 24).contains(&record.cost.n)
            && record.cost.r > 0
            && record.cost.p > 0
            && [record.salt, record.hash].into_iter().all(|value| {
                !value.is_empty()
                    && value.len().is_multiple_of(2)
                    && value.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    })
}

pub fn verify_record(password: &[u8], record: Record<'_>) -> bool {
    verify(password, record).unwrap_or(false)
}

pub fn derive_installed(password: &[u8], cost: Cost) -> Option<Value> {
    let mut salt = [0u8; SALT_BYTES];
    getrandom::getrandom(&mut salt).ok()?;
    let hash = derive(password, &salt, cost, HASH_BYTES)?;
    Some(json!({
        "algo": "scrypt", "N": cost.n, "r": cost.r, "p": cost.p, "salt": hex(&salt), "hash": hex(&hash)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_the_rfc_vector_and_uses_the_stored_length() {
        let cost = Cost { n: 16, r: 1, p: 1 };
        let digest = concat!(
            "77d6576238657b203b19ca42c18a0497",
            "f16b4844e3074ae8dfdffa3fede21442",
            "fcd0069ded0948f8326a753a0fc81f17",
            "e8d3e0fb2e0d3628cf35e20c38d18906"
        )
        .to_uppercase();
        for length in [64, 29] {
            let record = || Record {
                algo: "scrypt",
                cost,
                salt: "",
                hash: &digest[..length * 2],
            };
            assert_eq!(verify(b"", record()), Some(true));
            assert_eq!(verify(b"wrong", record()), Some(false));
        }
    }

    #[test]
    fn the_working_memory_bound_includes_scratch() {
        assert!(
            Cost {
                n: 131_072,
                r: 8,
                p: 1
            }
            .parameters()
            .is_some()
        );
        assert!(
            Cost {
                n: 262_144,
                r: 8,
                p: 1
            }
            .parameters()
            .is_none()
        );
        assert!(Cost { n: 12, r: 8, p: 1 }.parameters().is_none());
        assert!(
            Cost {
                n: 2,
                r: u32::MAX,
                p: u32::MAX
            }
            .parameters()
            .is_none()
        );
    }
}
