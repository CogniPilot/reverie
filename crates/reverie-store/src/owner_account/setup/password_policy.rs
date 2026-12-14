//! Password rules for setup and subsequent owner password changes.
use serde::{Deserialize, Serialize, Serializer};
use std::collections::HashSet;
use zeroize::Zeroizing;

const WEAK_PARTS: [&str; 8] = [
    "password", "passw0rd", "qwerty", "letmein", "iloveyou", "123456", "111111", "abc123",
];

#[derive(Clone, Copy)]
pub enum PasswordProblem {
    TooShort,
    TooLong,
    ContainsUsername,
    FewCharacters,
    CommonPattern,
    EasyToGuess,
}

impl Serialize for PasswordProblem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.message())
    }
}

impl PasswordProblem {
    pub fn message(self) -> &'static str {
        match self {
            Self::TooShort => "Use at least 12 characters",
            Self::TooLong => "That password is too long",
            Self::ContainsUsername => "The password must not contain the username",
            Self::FewCharacters => "Use more different characters",
            Self::CommonPattern => "That password contains a very common pattern",
            Self::EasyToGuess => "That password is too easy to guess; make it longer",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyRequest {
    password: Box<serde_json::value::RawValue>,
    username: String,
}

impl PolicyRequest {
    pub fn check(&self) -> crate::error::Result<Option<PasswordProblem>> {
        let password =
            Zeroizing::new(super::units(Some(&self.password)).ok_or_else(super::invalid)?);
        Ok(check_password(&password, &self.username))
    }
}

pub(in crate::owner_account) fn check_password(
    password: &[u16],
    username: &str,
) -> Option<PasswordProblem> {
    if password.len() < 12 {
        return Some(PasswordProblem::TooShort);
    }
    if password.len() > 1024 {
        return Some(PasswordProblem::TooLong);
    }
    let lower = Zeroizing::new(String::from_utf16_lossy(password).to_lowercase());
    if !username.is_empty() && lower.contains(&username.to_lowercase()) {
        return Some(PasswordProblem::ContainsUsername);
    }
    let distinct = char::decode_utf16(password.iter().copied())
        .map(|unit| unit.map_or_else(|error| u32::from(error.unpaired_surrogate()), u32::from))
        .collect::<HashSet<_>>();
    if distinct.len() < 6 {
        return Some(PasswordProblem::FewCharacters);
    }
    if WEAK_PARTS.iter().any(|part| lower.contains(part)) {
        return Some(PasswordProblem::CommonPattern);
    }
    let pools = [(26., 97..=122), (26., 65..=90), (10., 48..=57)];
    let ascii: f64 = pools
        .into_iter()
        .filter(|(_, range)| password.iter().any(|&unit| range.contains(&unit)))
        .map(|(size, _)| size)
        .sum();
    let other = if password
        .iter()
        .any(|&unit| !u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric()))
    {
        33.
    } else {
        0.
    };
    let length = u16::try_from(password.len()).unwrap_or(1024);
    (f64::from(length) * (ascii + other).log2() < 50.).then_some(PasswordProblem::EasyToGuess)
}
