//! Authenticate a named service against the current owner account generation.
use super::{Files, account_location, invalid};
use crate::{error::Result, private_fs::Directory};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use subtle::ConstantTimeEq;

const MAX_TOKEN_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
struct Account {
    services: Option<Vec<Token>>,
}

#[derive(Deserialize)]
struct Token {
    name: String,
    hash: String,
}

impl Account {
    fn find_service(self, presented: &str) -> Option<String> {
        let digest = format!("{:x}", Sha256::digest(presented.as_bytes()));
        let mut name = None;
        for token in self.services.into_iter().flatten() {
            let matches = bool::from(token.hash.as_bytes().ct_eq(digest.as_bytes()));
            if matches && !token.name.is_empty() && name.is_none() {
                name = Some(token.name);
            }
        }
        name
    }
}

/// An internal principal tied to the precise account generation that recognized the token.
#[derive(Serialize)]
pub struct ServicePrincipal {
    pub name: String,
    pub generation: [String; 5],
}

pub fn verify_service(path: &Path, token: &str) -> Result<Option<ServicePrincipal>> {
    if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
        return Ok(None);
    }
    let (name, root) = account_location(path)?;
    let lock = format!("{name}.lock");
    let current = Files::new(name, &lock)
        .account
        .read_from(Directory::open_owner_writable(root)?)?;
    let Some(stamp) = current.stamp() else {
        return Ok(None);
    };
    let account: Account = serde_json::from_slice(&current.bytes).map_err(|_| invalid())?;
    Ok(account.find_service(token).map(|name| ServicePrincipal {
        name,
        generation: stamp.generation_fields(),
    }))
}
