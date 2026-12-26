use super::{Changes, source_name};
use std::{
    collections::BTreeMap,
    fs,
    future::Future,
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

type Files = BTreeMap<String, (u64, SystemTime)>;

pub struct DirectoryWatch {
    path: PathBuf,
    seen: Files,
}

impl DirectoryWatch {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            seen: snapshot(path)?,
        })
    }

    pub async fn observe<F, Fut>(mut self, mut publish: F) -> io::Result<()>
    where
        F: FnMut(Changes) -> Fut,
        Fut: Future<Output = bool>,
    {
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let path = self.path.clone();
            let current = tokio::task::spawn_blocking(move || snapshot(&path)).await??;
            let files: Vec<_> = current
                .iter()
                .filter(|(name, stamp)| self.seen.get(*name) != Some(*stamp))
                .map(|(name, _)| name.clone())
                .collect();
            self.seen = current;
            if !files.is_empty()
                && !publish(Changes {
                    files,
                    rescan: false,
                })
                .await
            {
                return Ok(());
            }
        }
    }
}

fn snapshot(path: &Path) -> io::Result<Files> {
    let files = fs::read_dir(path)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            if !source_name(&name) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            Some((name, (metadata.len(), metadata.modified().ok()?)))
        })
        .collect();
    Ok(files)
}
