//! Resolve the retained provider folder through the original container's bind mounts.
use super::{MAX_INSPECTION, PATH, absolute};
use reverie_core::ids::ContainerId;
use serde::Deserialize;

const UNKNOWN: &str = "DOCKER_PLAN_SOURCE_ACCOUNT_UNCONFIRMED";
const MOUNT: &str = "DOCKER_PLAN_SOURCE_ACCOUNT_MOUNT_UNCONFIRMED";

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Container<'a> {
    id: &'a str,
    config: Config,
    mounts: Vec<Mount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Config {
    env: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Mount {
    #[serde(rename = "Type")]
    kind: String,
    source: String,
    destination: String,
}

pub fn retained_account_mount(
    id: &ContainerId,
    provider: &str,
    wire: &str,
) -> Result<String, &'static str> {
    if wire.len() > MAX_INSPECTION {
        return Err(UNKNOWN);
    }
    let [container]: [Container<'_>; 1] = serde_json::from_str(wire).map_err(|_| UNKNOWN)?;
    if container.id != id.as_str() || container.mounts.len() > 64 {
        return Err(UNKNOWN);
    }
    let key = match provider {
        "anthropic" => "CLAUDE_CONFIG_DIR=",
        "openai" => "CODEX_HOME=",
        _ => return Err(UNKNOWN),
    };
    let env = container.config.env.as_deref().unwrap_or_default();
    let mut targets = env.iter().filter_map(|entry| entry.strip_prefix(key));
    let target = targets
        .next()
        .filter(|_| targets.next().is_none())
        .ok_or(UNKNOWN)?;
    if !absolute(target) {
        return Err(PATH);
    }
    resolve(&container.mounts, target)
}

fn resolve(mounts: &[Mount], target: &str) -> Result<String, &'static str> {
    let mut matching = mounts
        .iter()
        .filter_map(|mount| {
            if mount.destination == "/" {
                return None;
            }
            let suffix = target.strip_prefix(&mount.destination)?;
            (suffix.is_empty() || suffix.starts_with('/')).then_some((mount, suffix))
        })
        .collect::<Vec<_>>();
    matching.sort_by_key(|(mount, _)| std::cmp::Reverse(mount.destination.len()));
    let (mount, suffix) = matching.first().copied().ok_or(MOUNT)?;
    if mount.kind != "bind" {
        return Err(MOUNT);
    }
    if matching
        .get(1)
        .is_some_and(|(other, _)| other.destination == mount.destination)
    {
        return Err(MOUNT);
    }
    let source = format!("{}{suffix}", mount.source);
    (absolute(&mount.source) && absolute(&source))
        .then_some(source)
        .ok_or(PATH)
}
