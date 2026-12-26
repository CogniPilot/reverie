use super::{REFUSED, Result};
use nix::{
    sys::statfs::{PROC_SUPER_MAGIC, statfs},
    unistd::getuid,
};
use reverie_contracts::boxed_provider::PROGRAM;
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
};

pub(super) const TMUX: &str = "/opt/reverie-worker-tools/bin/tmux";

fn worker_tools_directory() -> Result<()> {
    for path in ["/", "/opt", "/opt/reverie-worker-tools"] {
        root_directory(&fs::symlink_metadata(path)?)?;
    }
    Ok(())
}

pub(super) fn shipped_tools() -> Result<bool> {
    worker_tools_directory()?;
    let Some(bin) = fixed_metadata(Path::new("/opt/reverie-worker-tools/bin"))? else {
        return Ok(false);
    };
    root_directory(&bin)?;
    let Some(tool) = fixed_metadata(Path::new(TMUX))? else {
        return Ok(false);
    };
    root_executable(&tool)?;
    Ok(true)
}

pub(super) fn validate_running_helper() -> Result<()> {
    worker_tools_directory()?;
    let named = fs::symlink_metadata(PROGRAM)?;
    root_executable(&named)?;
    let running = fs::metadata("/proc/self/exe")?;
    if getuid().is_root() || (named.dev(), named.ino()) != (running.dev(), running.ino()) {
        return Err(REFUSED);
    }
    Ok(())
}

pub(super) fn validate_claude_launcher() -> Result<()> {
    root_executable(&fs::metadata("/bin/claude")?)
}

fn root_executable(metadata: &fs::Metadata) -> Result<()> {
    if !metadata.is_file()
        || metadata.uid() != 0
        || metadata.mode() & 0o222 != 0
        || metadata.mode() & 0o111 == 0
    {
        return Err(REFUSED);
    }
    Ok(())
}

fn root_directory(metadata: &fs::Metadata) -> Result<()> {
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return Err(REFUSED);
    }
    Ok(())
}

fn fixed_metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn validate_proc() -> Result<()> {
    if statfs("/proc").map_err(io::Error::from)?.filesystem_type() != PROC_SUPER_MAGIC {
        return Err(REFUSED);
    }
    let status = bounded_text("/proc/self/status", 65536)?;
    check_privileges(&status)
}

fn check_privileges(status: &str) -> Result<()> {
    let field = |key| {
        status.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name == key).then(|| value.trim_ascii())
        })
    };
    if field("NoNewPrivs") != Some("1")
        || !["CapInh", "CapPrm", "CapEff", "CapAmb"]
            .into_iter()
            .all(|key| {
                field(key).is_some_and(|value| {
                    !value.is_empty() && value.bytes().all(|byte| byte == b'0')
                })
            })
    {
        return Err(REFUSED);
    }
    Ok(())
}

pub(super) fn socket_path(label: &str) -> PathBuf {
    PathBuf::from(format!("/tmp/tmux-{}/{label}", getuid().as_raw()))
}

pub(super) fn checked_socket(label: &str) -> Result<Option<PathBuf>> {
    let path = socket_path(label);
    let Some(dir) = fixed_metadata(path.parent().ok_or(REFUSED)?)? else {
        return Ok(None);
    };
    let uid = getuid().as_raw();
    if !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o022 != 0 {
        return Err(REFUSED);
    }
    let Some(socket) = fixed_metadata(&path)? else {
        return Ok(None);
    };
    if !socket.file_type().is_socket() || socket.uid() != uid {
        return Err(REFUSED);
    }
    Ok(Some(path))
}

pub(super) fn bounded_text(path: impl AsRef<Path>, cap: usize) -> Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((cap + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > cap {
        return Err(REFUSED);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_requires_no_new_privileges_and_no_active_capabilities() {
        let allowed = "NoNewPrivs:\t1\nCapInh:\t0\nCapPrm:\t000\nCapEff:\t00\nCapAmb:\t0\n";
        assert!(check_privileges(allowed).is_ok());
        assert!(check_privileges(&allowed.replace("CapEff:\t00", "CapEff:\t02")).is_err());
        assert!(check_privileges(&allowed.replace("NoNewPrivs:\t1", "NoNewPrivs:\t0")).is_err());
    }
}
