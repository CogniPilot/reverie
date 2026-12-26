use super::{Account, Failure, Logins, Office, Provider, View};
use serde::Serialize;
use std::sync::Arc;

#[derive(Default, Serialize)]
pub struct Batch {
    logins: Vec<View>,
    errors: Vec<Refused>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Refused {
    account_id: String,
    label: String,
    provider: Provider,
    error: &'static str,
}

impl Logins {
    pub async fn start_batch(&self, accounts: Vec<Account>) -> Result<Batch, Failure> {
        let office = self.0.clone();
        tokio::spawn(async move {
            let mut batch = Batch::default();
            for account in accounts {
                batch.include(&office, account).await;
            }
            batch
        })
        .await
        .map_err(|_| Failure::Unavailable)
    }

    async fn start_if_needed(
        office: &Arc<Office>,
        account: &Account,
    ) -> Result<Option<View>, Failure> {
        let reservation = office.starts.lock().await;
        let attempts = office.reserve(&account.id)?;
        if let Some(current) = attempts.iter().find(|entry| entry.watches(account)) {
            return current.view().map(Some);
        }
        if office
            .tools
            .signed_in(account.provider, &account.config_dir)
            .await
        {
            return Ok(None);
        }
        let entry = Self::launch(office, account.clone(), attempts).await?;
        drop(reservation);
        Self::observe(office, entry).await.map(Some)
    }
}

impl Batch {
    async fn include(&mut self, office: &Arc<Office>, account: Account) {
        match Logins::start_if_needed(office, &account).await {
            Ok(Some(view)) => self.logins.push(view),
            Ok(None) => {}
            Err(reason) => self.errors.push(Refused {
                account_id: account.id,
                label: account.label,
                provider: account.provider,
                error: reason.message(),
            }),
        }
    }
}
