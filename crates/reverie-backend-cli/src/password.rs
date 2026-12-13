//! Keep the installed scrypt record format while deriving and verifying in Rust.
use base64::{Engine, prelude::BASE64_STANDARD};
use scrypt::{Params, scrypt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{
    io::{self, Read, Write},
    process::ExitCode,
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const SALT_BYTES: usize = 32;
const HASH_BYTES: usize = 64;
const MAX_INPUT: usize = 4 * 1024 * 1024;
const MAX_MEMORY: u128 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Cost {
    #[serde(rename = "N")]
    n: u32,
    r: u32,
    p: u32,
}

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
struct Record<'a> {
    algo: &'a str,
    #[serde(flatten)]
    cost: Cost,
    salt: &'a str,
    hash: &'a str,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request<'a> {
    Derive {
        password: &'a str,
        cost: Cost,
    },
    Verify {
        password: &'a str,
        #[serde(borrow)]
        record: Record<'a>,
    },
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

pub(super) fn verify_installed(encoded: &str, record: &RawValue) -> bool {
    let record = serde_json::from_str(record.get()).ok();
    verify_encoded(encoded, record)
}

fn verify_encoded(encoded: &str, record: Option<Record<'_>>) -> bool {
    BASE64_STANDARD
        .decode(encoded)
        .ok()
        .zip(record)
        .and_then(|(bytes, record)| verify(&Zeroizing::new(bytes), record))
        .unwrap_or(false)
}

fn run(input: Request<'_>) -> Option<Value> {
    match input {
        Request::Derive { password, cost } => {
            let password = Zeroizing::new(BASE64_STANDARD.decode(password).ok()?);
            let mut salt = [0u8; SALT_BYTES];
            getrandom::getrandom(&mut salt).ok()?;
            let hash = derive(&password, &salt, cost, HASH_BYTES)?;
            Some(
                json!({ "algo": "scrypt", "N": cost.n, "r": cost.r, "p": cost.p, "salt": hex(&salt), "hash": hex(&hash) }),
            )
        }
        Request::Verify { password, record } => Some(json!(verify_encoded(password, Some(record)))),
    }
}

fn handle() -> Option<Value> {
    let mut input = Zeroizing::new(Vec::new());
    io::stdin()
        .lock()
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut input)
        .ok()?;
    if input.len() > MAX_INPUT {
        return None;
    }
    run(serde_json::from_slice(&input).ok()?)
}

pub(super) fn entry() -> ExitCode {
    let Some(value) = handle() else {
        return ExitCode::FAILURE;
    };
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &value).is_ok() && out.flush().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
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
