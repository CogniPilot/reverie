use napi_derive::napi;
use reverie_store::owner_stop::{OwnerStop, OwnerStopJournal, valid_session};
use reverie_store::{StoreError, StoreFault};

#[napi(object)]
pub struct OfficeStopRecord {
    pub session_id: String,
    pub fence: String,
    pub not_after: f64,
}

#[napi]
pub struct OfficeOwnerStops {
    journal: OwnerStopJournal,
}

#[napi]
impl OfficeOwnerStops {
    #[napi(constructor)]
    pub fn new(path: String) -> Self {
        Self {
            journal: OwnerStopJournal::new(path.into()),
        }
    }

    #[napi]
    pub fn pending(&self, session_id: String) -> bool {
        self.journal.pending(&session_id)
    }

    #[napi]
    pub fn records(&self) -> napi::Result<Vec<OfficeStopRecord>> {
        self.journal.records().map_err(unavailable).map(|records| {
            records
                .into_iter()
                .map(|(session_id, stop)| {
                    let (fence, not_after) = stop.map_or_else(
                        || (String::new(), 0.0),
                        |stop| (stop.fence().to_owned(), stop.not_after() as f64),
                    );
                    OfficeStopRecord {
                        session_id,
                        fence,
                        not_after,
                    }
                })
                .collect()
        })
    }

    #[napi]
    pub fn record(&self, session_id: String, fence: String, not_after: f64) -> napi::Result<()> {
        let stop = OwnerStop::new(fence, not_after)
            .filter(|_| valid_session(&session_id))
            .ok_or_else(|| napi::Error::from_reason("Invalid owner stop record"))?;
        self.journal.record(&session_id, &stop).map_err(unavailable)
    }

    #[napi]
    pub fn clear(&mut self, session_id: String, fence: String) -> napi::Result<bool> {
        self.journal.clear(&session_id, &fence).map_err(unavailable)
    }
}

fn unavailable(error: StoreError) -> napi::Error {
    let message = match error {
        StoreError::Refused(StoreFault::Changed) => "Owner stop record has changed or is unsettled",
        StoreError::CommitUncertain { .. } => "Owner stop record durability is unconfirmed",
        _ => "Owner stop records are unreadable or unavailable",
    };
    napi::Error::from_reason(format!("{message} ({})", error.code()))
}
