//! Preserve JavaScript observations without JSON's non-finite-number conversion.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Number(pub [u8; 8]);

impl Number {
    pub fn value(self) -> f64 {
        f64::from_le_bytes(self.0)
    }
}

impl From<f64> for Number {
    fn from(value: f64) -> Self {
        Self(value.to_le_bytes())
    }
}
