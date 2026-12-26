//! Serialize observations, input and cancellation for the original provider pane.
use super::{Account, Failure, KEEP_MS, Office, TIMEOUT_MS, View, now};
use qrcode::{QrCode, render::svg};
use reverie_contracts::plan_install_receipt::{
    Provider,
    account_login::{Inputs, Snapshot, State, Status, parse_screen},
};
use reverie_host::plan_login::{Observation, Session};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::Mutex as AsyncMutex;

pub(super) struct Entry {
    selected: Account,
    session: Session,
    started: u64,
    turn: AsyncMutex<()>,
    record: Mutex<Record>,
}

struct Record {
    snapshot: Snapshot,
    url: Option<String>,
    qr_svg: Option<String>,
    code: Option<String>,
    needs_code: bool,
    finished: Option<u64>,
    /// When this sign-in ended signed in, until that time is recorded for the plan fallback.
    unrecorded: Option<u64>,
    closed: bool,
}

impl Entry {
    pub(super) fn new(selected: Account, session: Session) -> Self {
        Self {
            selected,
            session,
            started: now(),
            turn: AsyncMutex::default(),
            record: Mutex::new(Record {
                snapshot: Snapshot::starting(),
                url: None,
                qr_svg: None,
                code: None,
                needs_code: false,
                finished: None,
                unrecorded: None,
                closed: false,
            }),
        }
    }

    pub(super) fn id(&self) -> &str {
        self.session.id()
    }

    pub(super) fn account(&self) -> &str {
        &self.selected.id
    }

    pub(super) fn watches(&self, account: &Account) -> bool {
        self.selected.provider == account.provider
            && self.selected.config_dir == account.config_dir
            && self.record().is_ok_and(|r| !r.snapshot.state.terminal())
    }

    fn record(&self) -> Result<MutexGuard<'_, Record>, Failure> {
        self.record.lock().map_err(|_| Failure::Unavailable)
    }

    pub(super) fn expired(&self, now: u64) -> bool {
        self.record().is_ok_and(|record| {
            record.closed
                && record
                    .finished
                    .is_some_and(|finished| now.saturating_sub(finished) > KEEP_MS)
        })
    }

    pub(super) fn view(&self) -> Result<View, Failure> {
        let record = self.record()?;
        Ok(View {
            id: self.id().to_owned(),
            account_id: self.account().to_owned(),
            label: self.selected.label.clone(),
            provider: self.selected.provider,
            state: record.snapshot.state,
            message: record.snapshot.message.clone(),
            url: record.url.clone(),
            qr_svg: record.qr_svg.clone(),
            code: record.code.clone(),
            needs_code: record.needs_code,
            started_at: self.started,
            expires_at: self.deadline(),
        })
    }

    pub(super) async fn poll(&self, office: &Office) -> Result<bool, Failure> {
        let _turn = self.turn.lock().await;
        self.refresh(office).await
    }

    pub(super) async fn submit(&self, office: &Office, code: &str) -> Result<(), Failure> {
        if self.selected.provider != Provider::Anthropic {
            return Err(Failure::WrongProvider);
        }
        let _turn = self.turn.lock().await;
        self.record()?.require_code()?;
        self.session.submit(code).await?;
        self.record()?.snapshot.code_submitted = true;
        self.refresh(office).await?;
        Ok(())
    }

    pub(super) async fn cancel(&self, office: &Office) -> Result<(), Failure> {
        let _turn = self.turn.lock().await;
        self.record()?.snapshot.cancel();
        self.finish(office).await
    }

    pub(super) async fn close(&self) -> Result<(), Failure> {
        self.session.close().await?;
        self.record()?.closed = true;
        Ok(())
    }

    async fn refresh(&self, office: &Office) -> Result<bool, Failure> {
        if self.record()?.snapshot.state.terminal() {
            return Ok(false);
        }
        let observed = self
            .session
            .observe()
            .await
            .unwrap_or_else(|_| Observation {
                screen: parse_screen(self.selected.provider, "", Some(1)),
                credentials_changed: false,
            });
        let status = self.read_status(&observed).await;
        let at = now();
        let terminal = self
            .record()?
            .observe(observed, status, at, self.deadline());
        if terminal {
            // A completed authentication is reportable while cleanup is held.
            // The next sign-in or an explicit cancellation retries that close.
            let _ = self.finish(office).await;
        }
        Ok(!terminal)
    }

    async fn read_status(&self, observed: &Observation) -> Option<Status> {
        if observed.credentials_changed || observed.screen.exit_code == Some(0) {
            return Some(self.session.status().await);
        }
        None
    }

    fn deadline(&self) -> u64 {
        self.started.saturating_add(TIMEOUT_MS)
    }

    async fn finish(&self, office: &Office) -> Result<(), Failure> {
        let signed = {
            let mut record = self.record()?;
            if record.finished.is_none() {
                let finished = now();
                record.finished = Some(finished);
                record.unrecorded = (record.snapshot.state == State::SignedIn).then_some(finished);
            }
            record.needs_code = false;
            if record.snapshot.state == State::Cancelled {
                record.code = None;
            }
            record.unrecorded
        };
        // A time that could not be recorded stays owed: the next finish of this entry, which a
        // later sign-in of the account or a cancellation makes, records it.
        let recorded = match signed {
            Some(at) => self.record_signed_in(office, at).await,
            None => Ok(()),
        };
        self.close().await?;
        recorded
    }

    async fn record_signed_in(&self, office: &Office, at: u64) -> Result<(), Failure> {
        office.signed_in(self.account(), at).await?;
        self.record()?.unrecorded = None;
        Ok(())
    }
}

impl Record {
    fn require_code(&self) -> Result<(), Failure> {
        if self.snapshot.state.terminal() {
            return Err(Failure::Completed);
        }
        if !self.needs_code || self.snapshot.code_submitted {
            return Err(Failure::NotReady);
        }
        Ok(())
    }

    fn observe(
        &mut self,
        observed: Observation,
        status: Option<Status>,
        at: u64,
        deadline: u64,
    ) -> bool {
        let Observation {
            screen,
            credentials_changed,
        } = observed;
        if let Some(url) = screen
            .url
            .as_ref()
            .filter(|url| Some(*url) != self.url.as_ref())
        {
            self.qr_svg = QrCode::new(url.as_bytes()).ok().map(|code| {
                code.render::<svg::Color<'_>>()
                    .min_dimensions(220, 220)
                    .build()
            });
            self.url = Some(url.clone());
        }
        if let Some(code) = screen.code.as_ref() {
            self.code = Some(code.clone());
        }
        self.needs_code = screen.needs_code && !self.snapshot.code_submitted;
        self.snapshot.update(Inputs {
            screen,
            credentials_changed,
            status,
            now: at,
            deadline,
        });
        self.snapshot.state.terminal()
    }
}
