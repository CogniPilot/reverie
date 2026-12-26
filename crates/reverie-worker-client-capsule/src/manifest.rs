use crate::{Result, refused};
use reverie_elf_bundle::digest;
use reverie_worker_client_manifest::{Entry, MAX_FILE_BYTES, MAX_FILES, MAX_TOTAL_BYTES, Manifest};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

fn inventory(root: &Path) -> Result<Vec<Entry>> {
    let mut pending = vec![PathBuf::new()];
    let mut entries = Vec::new();
    let mut total = 0_u64;
    while let Some(relative) = pending.pop() {
        for item in fs::read_dir(root.join(relative))? {
            let path = item?.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_dir() {
                pending.push(path.strip_prefix(root)?.to_owned());
                continue;
            }
            if !metadata.is_file() {
                return Err(refused("regular client artifact files only"));
            }
            if entries.len() >= MAX_FILES {
                return Err(refused("bounded capsule file count required"));
            }
            total = total
                .checked_add(metadata.len())
                .filter(|value| *value <= MAX_TOTAL_BYTES)
                .ok_or_else(|| refused("bounded capsule total required"))?;
            entries.push(file_entry(root, &path, &metadata)?);
        }
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(entries)
}

fn file_entry(root: &Path, path: &Path, metadata: &fs::Metadata) -> Result<Entry> {
    if metadata.len() > MAX_FILE_BYTES {
        return Err(refused("bounded capsule artifact required"));
    }
    let path_name = path
        .strip_prefix(root)?
        .to_str()
        .ok_or_else(|| refused("UTF8 relative artifact path required"))?
        .to_owned();
    let mode = if metadata.permissions().mode() & 0o111 != 0 {
        0o555
    } else {
        0o444
    };
    Ok(Entry {
        path: path_name,
        sha256: digest(path)?,
        bytes: metadata.len(),
        mode,
    })
}

pub(crate) fn write(root: &Path) -> Result<()> {
    let bytes = Manifest::encode(inventory(root)?)?;
    fs::write(root.join("manifest.json"), bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests;
