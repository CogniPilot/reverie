//! Project the installed GPU publisher's bounded snapshot for Plans.
use serde::{Deserialize, Serialize};
use std::{env, fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::PathBuf};

const MAX_BYTES: u64 = 64 * 1024;
const MAX_AGE_MS: u64 = 60_000;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Summary {
    available: bool,
    utilization: Option<f64>,
    memory_used_mb: Option<f64>,
    memory_total_mb: Option<f64>,
    models: Vec<String>,
    last_holder: Option<()>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Published {
    updated_at: u64,
    gpus: Vec<Gpu>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gpu {
    utilization: f64,
    memory_used_mb: f64,
    memory_total_mb: f64,
}

pub(super) fn read(now: u64) -> Summary {
    snapshot(now).unwrap_or_default()
}

fn snapshot(now: u64) -> Option<Summary> {
    let path = PathBuf::from(env::var_os("REVERIE_GPU_STATUS_FILE")?);
    if !path.is_absolute() {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let source: Published = serde_json::from_slice(&bytes).ok()?;
    if now.abs_diff(source.updated_at) > MAX_AGE_MS
        || source.gpus.len() > 64
        || !source.gpus.iter().all(|gpu| {
            (0.0..=100.0).contains(&gpu.utilization)
                && (0.0..=1_000_000_000.0).contains(&gpu.memory_total_mb)
                && (0.0..=gpu.memory_total_mb).contains(&gpu.memory_used_mb)
        })
    {
        return None;
    }
    let utilization = source
        .gpus
        .iter()
        .map(|gpu| gpu.utilization)
        .reduce(f64::max)?;
    Some(Summary {
        available: true,
        utilization: Some(utilization),
        memory_used_mb: Some(source.gpus.iter().map(|gpu| gpu.memory_used_mb).sum()),
        memory_total_mb: Some(source.gpus.iter().map(|gpu| gpu.memory_total_mb).sum()),
        ..Summary::default()
    })
}
