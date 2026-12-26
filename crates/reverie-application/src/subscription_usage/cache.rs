use super::{Reading, Selection, Unavailable, collect};
use reverie_contracts::plan_install_receipt::Provider;
use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tokio::{sync::Mutex as AsyncMutex, task::spawn_blocking, time::Instant};

#[derive(Default)]
pub(super) struct Cache(Mutex<HashMap<String, Arc<Slot>>>);

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Query {
    pub(super) profile: Selection,
    pub(super) codex_binary: Option<PathBuf>,
    pub(super) version: Arc<str>,
}

#[derive(PartialEq, Eq)]
pub(super) enum Credential {
    Present {
        device: u64,
        inode: u64,
        modified: Option<SystemTime>,
        length: u64,
    },
    Missing,
    Unavailable,
}

#[derive(Default)]
struct Slot {
    refresh: Arc<AsyncMutex<()>>,
    cached: Mutex<Option<Stored>>,
}

struct Stored {
    query: Query,
    credential: Credential,
    report: Arc<Reading>,
    collection: Instant,
}

impl Cache {
    pub(super) async fn observed(&self, query: Query) -> Result<Arc<Reading>, Unavailable> {
        if !query.profile.config_dir.is_absolute() {
            return Err(Unavailable);
        }
        let slot = self.slot(&query.profile.id)?;
        let credential = credential(&query.profile).await?;
        if let Some((reading, _)) = slot.get(&query, &credential)? {
            return Ok(reading);
        }
        if credential == Credential::Missing {
            return Ok(Arc::new(Reading::signed_out()));
        }
        Err(Unavailable)
    }

    pub(super) async fn read(
        &self,
        query: Query,
        cached: bool,
    ) -> Result<Arc<Reading>, Unavailable> {
        if !query.profile.config_dir.is_absolute() {
            return Err(Unavailable);
        }
        let slot = self.slot(&query.profile.id)?;
        let credential = credential(&query.profile).await?;
        if let Some((old, fresh)) = slot.get(&query, &credential)? {
            if fresh {
                return Ok(old);
            }
            if cached {
                slot.update_in_background(query);
                return Ok(old);
            }
        }
        let _guard = slot.refresh.lock().await;
        slot.refresh(query).await
    }

    fn slot(&self, id: &str) -> Result<Arc<Slot>, Unavailable> {
        Ok(self
            .0
            .lock()
            .map_err(|_| Unavailable)?
            .entry(id.to_owned())
            .or_default()
            .clone())
    }
}

impl Slot {
    fn get(
        &self,
        query: &Query,
        credential: &Credential,
    ) -> Result<Option<(Arc<Reading>, bool)>, Unavailable> {
        let saved = self.cached.lock().map_err(|_| Unavailable)?;
        Ok(saved
            .as_ref()
            .filter(|saved| &saved.credential == credential && &saved.query == query)
            .map(|saved| (saved.report.clone(), saved.fresh_at(Instant::now()))))
    }

    fn update_in_background(self: Arc<Self>, query: Query) {
        let Ok(guard) = self.refresh.clone().try_lock_owned() else {
            return;
        };
        tokio::spawn(async move {
            let _guard = guard;
            let _ = self.refresh(query).await;
        });
    }

    async fn refresh(&self, query: Query) -> Result<Arc<Reading>, Unavailable> {
        for _ in 0..2 {
            let before = credential(&query.profile).await?;
            if let Some((report, true)) = self.get(&query, &before)? {
                return Ok(report);
            }
            let collection = Instant::now();
            let report = Arc::new(collect(&query, &before).await);
            if credential(&query.profile).await? == before {
                *self.cached.lock().map_err(|_| Unavailable)? = Some(Stored {
                    query,
                    credential: before,
                    report: report.clone(),
                    collection,
                });
                return Ok(report);
            }
        }
        Err(Unavailable)
    }
}

impl Stored {
    fn fresh_at(&self, now: Instant) -> bool {
        let limit = if self.query.profile.provider == Provider::Anthropic
            && self.report.auth_state == "signed-in"
        {
            Duration::from_secs(5 * 60)
        } else {
            Duration::from_secs(15)
        };
        now.duration_since(self.collection) < limit
    }
}

async fn credential(profile: &Selection) -> Result<Credential, Unavailable> {
    let name = profile.config_dir.join(profile.provider.credential());
    spawn_blocking(move || match fs::metadata(name) {
        Ok(meta) if meta.is_file() => Credential::Present {
            device: meta.dev(),
            inode: meta.ino(),
            modified: meta.modified().ok(),
            length: meta.len(),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => Credential::Missing,
        _ => Credential::Unavailable,
    })
    .await
    .map_err(|_| Unavailable)
}

#[cfg(test)]
mod tests;
