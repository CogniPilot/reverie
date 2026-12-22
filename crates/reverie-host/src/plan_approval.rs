//! Durable private approval files for the installed Office controller.
use crate::native;
use reverie_contracts::office_plan::{Capability, CapabilityKey};
use std::{
    fmt::Write,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum Failure {
    Invalid,
    Mismatch,
    Unavailable,
}

impl Failure {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Invalid => "Invalid plan approval credential",
            Self::Mismatch => "Approval file belongs to another request or session",
            Self::Unavailable => "Approval file is unavailable or not private",
        }
    }
}

pub fn new_nonce() -> Result<String, Failure> {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| Failure::Unavailable)?;
    let mut nonce = String::with_capacity(64);
    for byte in bytes {
        write!(nonce, "{byte:02x}").map_err(|_| Failure::Unavailable)?;
    }
    Ok(nonce)
}

pub fn write(root: &Path, wire: &[u8]) -> Result<PathBuf, Failure> {
    let capability = Capability::decode(wire).map_err(|_| Failure::Invalid)?;
    let key = capability.key().map_err(|_| Failure::Invalid)?;
    native::write_capability(root, key, wire).map_err(|_| Failure::Unavailable)?;
    Ok(root.join(key.session()).join(key.filename()))
}

pub fn read(root: &Path, session: &str, request: &str) -> Result<Capability, Failure> {
    let key = CapabilityKey::new(request, session).map_err(|_| Failure::Invalid)?;
    let bytes = native::read_capability(root, key).map_err(|_| Failure::Unavailable)?;
    let capability = Capability::decode(&bytes).map_err(|_| Failure::Invalid)?;
    capability
        .matches(key)
        .then_some(capability)
        .ok_or(Failure::Mismatch)
}

pub fn remove(root: &Path, session: &str, request: &str) -> Result<(), Failure> {
    let key = CapabilityKey::new(request, session).map_err(|_| Failure::Invalid)?;
    native::remove_capability(root, key).map_err(|_| Failure::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, DirBuilder},
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "rva-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn writes_once_and_revokes_only_the_named_private_capability() {
        let fixture = Fixture::new();
        let root = fixture.0.join("caps");
        let wire = serde_json::json!({ "sessionId": "session", "requestId": "request", "nonce": "f".repeat(64) }).to_string();
        let file = write(&root, wire.as_bytes()).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert!(write(&root, wire.as_bytes()).is_err());
        assert!(read(&root, "session", "request").is_ok());
        let alias = fixture.0.join("other");
        fs::hard_link(&file, &alias).unwrap();
        assert!(read(&root, "session", "request").is_err());
        remove(&root, "session", "request").unwrap();
        remove(&root, "session", "request").unwrap();
        assert!(read(&root, "session", "request").is_err());
        assert_eq!(fs::read_to_string(alias).unwrap(), wire);
    }
}
