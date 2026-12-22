//! Confirm the Office's actual installed worker/client pair before a plan move.
use crate::command_capture;
use reverie_contracts::plan_install_receipt::verify_protocol;
use reverie_worker_client_manifest::{ENTRY, Observation, PREFIX, inspect};
use std::{path::Path, time::Duration};
use tokio::{process::Command, task::spawn_blocking};

const TIMEOUT: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: usize = 8192;

/// A read-only observation. The caller must still prove the operation's authority.
pub async fn verify_installed(digest: String) -> bool {
    verify_installed_pair(digest).await.is_some()
}

async fn verify_installed_pair(digest: String) -> Option<()> {
    let (digest, before) = spawn_blocking(move || {
        let before = observe(&digest)?;
        Some((digest, before))
    })
    .await
    .ok()??;

    let mut command = Command::new(ENTRY);
    command
        .args([
            "worker-client",
            "plan-protocol",
            "--expected-digest",
            &digest,
        ])
        .env_clear()
        .envs([
            ("PATH", "/bin"),
            ("HOME", "/home/agent"),
            ("LANG", "C.UTF-8"),
            ("LC_ALL", "C.UTF-8"),
        ]);
    if !read(command).await {
        return None;
    }
    spawn_blocking(move || {
        before.require_installed().ok()?;
        observe(&digest)?;
        Some(())
    })
    .await
    .ok()?
}

fn observe(digest: &str) -> Option<Observation> {
    let observation = inspect(Path::new(PREFIX), digest).ok()?;
    observation.require_installed().ok()?;
    Some(observation)
}

async fn read(command: Command) -> bool {
    let Ok(reply) = command_capture::read(command, TIMEOUT, OUTPUT_LIMIT, OUTPUT_LIMIT).await
    else {
        return false;
    };
    reply.status.success() && std::str::from_utf8(&reply.bytes).is_ok_and(verify_protocol)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reverie_contracts::plan_install_receipt::{PLAN_PROTOCOL, RECEIPT_FIELDS};
    use serde_json::json;

    #[tokio::test]
    async fn requires_a_successful_exact_worker_reply() {
        let wire = json!({
            "version": 1,
            "protocol": PLAN_PROTOCOL,
            "purpose": "reverie-plan-protocol-v1",
            "receiptFields": RECEIPT_FIELDS,
        });
        let print = |text: String| {
            let mut command = Command::new("printf");
            command.args(["%s\n", &text]);
            command
        };
        assert!(read(print(wire.to_string())).await);
        assert!(!read(print("unconfirmed".into())).await);
        assert!(!read(print("x".repeat(OUTPUT_LIMIT + 1))).await);
        assert!(!read(Command::new("false")).await);
    }
}
