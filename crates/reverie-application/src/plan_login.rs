//! The Office's provider sign-ins and their private, short-lived state.
//! Request authorization and account lookup belong to the Office listener.
//! A sign-in that ends signed in is recorded in the data directory (`plan_sign_ins`), where
//! the plan fallback reads when the owner last signed a plan in.
mod batch;
mod entry;

pub use batch::Batch;
use entry::Entry;
use reverie_contracts::plan_install_receipt::{Provider, account_login::State};
use reverie_host::plan_login::{Failure as HostFailure, Tools};
use reverie_store::plan_sign_ins;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Mutex as AsyncMutex, task::spawn_blocking, time::sleep};

const POLL: Duration = Duration::from_secs(1);
const TIMEOUT_MS: u64 = 15 * 60 * 1000;
const KEEP_MS: u64 = 10 * 60 * 1000;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub label: String,
    pub provider: Provider,
    pub config_dir: PathBuf,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    id: String,
    account_id: String,
    label: String,
    provider: Provider,
    state: State,
    message: String,
    url: Option<String>,
    qr_svg: Option<String>,
    code: Option<String>,
    needs_code: bool,
    started_at: u64,
    expires_at: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Missing,
    Busy,
    Completed,
    NotReady,
    WrongProvider,
    InvalidCode,
    ProviderUnavailable(Provider),
    Unavailable,
}

impl Failure {
    pub fn status(&self) -> u16 {
        match self {
            Self::Missing => 404,
            Self::Busy | Self::Completed | Self::NotReady => 409,
            Self::WrongProvider | Self::InvalidCode => 400,
            Self::ProviderUnavailable(_) | Self::Unavailable => 503,
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::Missing => "That sign-in is no longer running; start it again",
            Self::Busy => "A sign-in already owns this credential directory",
            Self::Completed => "That sign-in has already finished",
            Self::NotReady => "The provider is not waiting for a sign-in code",
            Self::WrongProvider => "This sign-in takes no code",
            Self::InvalidCode => "That does not look like a sign-in code",
            Self::ProviderUnavailable(Provider::Anthropic) => concat!(
                "Claude sign-in could not start: its CLI is missing or unavailable in this runtime. ",
                "First-start installation may still be running. Try again shortly, or run reverie-install-clis.",
            ),
            Self::ProviderUnavailable(Provider::Openai) => concat!(
                "Codex sign-in could not start: its CLI is missing or unavailable in this runtime. ",
                "First-start installation may still be running. Try again shortly, or run reverie-install-clis.",
            ),
            Self::Unavailable => "The Office could not complete the sign-in operation",
        }
    }
}

impl From<HostFailure> for Failure {
    fn from(failure: HostFailure) -> Self {
        match failure {
            HostFailure::AccountBusy => Self::Busy,
            HostFailure::Completed => Self::Completed,
            HostFailure::InvalidCode => Self::InvalidCode,
            _ => Self::Unavailable,
        }
    }
}

pub struct Logins(Arc<Office>);

struct Office {
    tools: Tools,
    /// The data directory the finished sign-ins are recorded in.
    root: PathBuf,
    starts: AsyncMutex<()>,
    state: Mutex<Registry>,
}

#[derive(Default)]
struct Registry {
    entries: HashMap<String, Arc<Entry>>,
    stopped: bool,
}

impl Logins {
    pub fn new(tools: Tools, root: PathBuf) -> Self {
        Self(Arc::new(Office {
            tools,
            root,
            starts: AsyncMutex::default(),
            state: Mutex::default(),
        }))
    }

    pub async fn start(&self, account: Account) -> Result<View, Failure> {
        // The effect must finish independently of its HTTP connection.
        let office = self.0.clone();
        tokio::spawn(async move {
            let reservation = office.starts.lock().await;
            let previous = office.reserve(&account.id)?;
            let entry = Self::launch(&office, account, previous).await?;
            drop(reservation);
            Self::observe(&office, entry).await
        })
        .await
        .map_err(|_| Failure::Unavailable)?
    }

    async fn launch(
        office: &Arc<Office>,
        account: Account,
        previous: Vec<Arc<Entry>>,
    ) -> Result<Arc<Entry>, Failure> {
        office
            .tools
            .check(account.provider)
            .await
            .map_err(|_| Failure::ProviderUnavailable(account.provider))?;
        for entry in previous {
            entry.cancel(office).await?;
        }
        let session = office
            .tools
            .open(account.provider, &account.config_dir)
            .await?;
        let entry = Arc::new(Entry::new(account, session));
        office
            .state()?
            .entries
            .insert(entry.id().to_owned(), entry.clone());
        Ok(entry)
    }

    async fn observe(office: &Arc<Office>, entry: Arc<Entry>) -> Result<View, Failure> {
        if entry.poll(office).await? {
            watch(office, entry.clone());
        }
        entry.view()
    }

    pub fn get(&self, id: &str) -> Result<Option<View>, Failure> {
        self.0.entry(id)?.map(|entry| entry.view()).transpose()
    }

    pub async fn submit(&self, id: &str, code: String) -> Result<View, Failure> {
        let office = self.0.clone();
        let entry = office.entry(id)?.ok_or(Failure::Missing)?;
        tokio::spawn(async move {
            entry.submit(&office, &code).await?;
            entry.view()
        })
        .await
        .map_err(|_| Failure::Unavailable)?
    }

    pub async fn cancel(&self, id: &str) -> Result<Option<View>, Failure> {
        let office = self.0.clone();
        let Some(entry) = office.entry(id)? else {
            return Ok(None);
        };
        tokio::spawn(async move {
            entry.cancel(&office).await?;
            entry.view().map(Some)
        })
        .await
        .map_err(|_| Failure::Unavailable)?
    }

    pub async fn stop_all(&self) -> Result<(), Failure> {
        let office = &self.0;
        let reservation = office.starts.lock().await;
        let entries: Vec<_> = {
            let mut state = office.state()?;
            state.stopped = true;
            state.entries.values().cloned().collect()
        };
        drop(reservation);
        let mut clean = Ok(());
        for entry in entries {
            if entry.cancel(office).await.is_err() {
                clean = Err(Failure::Unavailable);
            }
        }
        clean
    }
}

impl Office {
    fn state(&self) -> Result<MutexGuard<'_, Registry>, Failure> {
        self.state.lock().map_err(|_| Failure::Unavailable)
    }

    fn entry(&self, id: &str) -> Result<Option<Arc<Entry>>, Failure> {
        Ok(self.state()?.entries.get(id).cloned())
    }

    fn reserve(&self, account: &str) -> Result<Vec<Arc<Entry>>, Failure> {
        let mut state = self.state()?;
        if state.stopped {
            return Err(Failure::Unavailable);
        }
        state.entries.retain(|_, entry| !entry.expired(now()));
        Ok(state
            .entries
            .values()
            .filter(|entry| entry.account() == account)
            .cloned()
            .collect())
    }

    /// Record for the plan fallback that the owner signed `account` in at `at`.
    async fn signed_in(&self, account: &str, at: u64) -> Result<(), Failure> {
        let (root, account) = (self.root.clone(), account.to_owned());
        spawn_blocking(move || plan_sign_ins::record(&root, &account, at))
            .await
            .map_err(|_| Failure::Unavailable)?
            .map_err(|_| Failure::Unavailable)
    }
}

fn watch(office: &Arc<Office>, entry: Arc<Entry>) {
    let office = Arc::downgrade(office);
    tokio::spawn(async move {
        loop {
            sleep(POLL).await;
            let Some(office) = office.upgrade() else {
                let _ = entry.close().await;
                break;
            };
            if !entry.poll(&office).await.unwrap_or(false) {
                break;
            }
        }
    });
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}
