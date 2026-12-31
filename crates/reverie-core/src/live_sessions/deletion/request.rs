//! Freeze caller scope, registration and destructive intent in one registry read.
//! A missing live entry is distinct from a hidden entry or a pending cleanup.
use super::{
    DeletionIntent, LiveSessions, SelectedDeletion, SessionRegistration, SessionSubject,
    SessionTerminal,
};
use crate::live_sessions::{Id, SessionAccess};
use std::sync::Arc;

pub enum DeletionRequest {
    Delete(Id),
    Detach(Id),
    Bulk,
}

pub enum Disposition {
    Absent(Id),
    Busy,
    Detached(DetachedDeletion),
    Live(ReviewedDeletion),
    Bulk(Vec<ReviewedDeletion>),
}

/// A saved-only delete inherits the original caller and live registry. The
/// adapter cannot change its target or substitute an empty registry.
pub struct DetachedDeletion {
    id: Id,
    access: SessionAccess,
    origin: Arc<()>,
}

impl DetachedDeletion {
    pub fn id(&self) -> &[u16] {
        &self.id
    }

    pub fn allows(&self, owner: Option<&[u16]>) -> bool {
        self.access.allows(owner)
    }

    pub fn unheld(&self, live: &LiveSessions) -> bool {
        Arc::ptr_eq(&self.origin, &live.origin) && !live.protects_saved_record(&self.id)
    }
}

pub struct ReviewedDeletion {
    registration: SessionRegistration,
    intent: DeletionIntent,
}

impl ReviewedDeletion {
    pub fn id(&self) -> &[u16] {
        &self.registration.id
    }

    pub fn intent(&self) -> DeletionIntent {
        self.intent
    }

    /// Spend once on the selected subject. A console projection can supply
    /// the terminal but cannot substitute a newer registration or change intent.
    pub fn bind(
        self,
        live: &LiveSessions,
        subject: &SessionSubject,
        terminal: &SessionTerminal,
        multiplexed: bool,
    ) -> Option<SelectedDeletion> {
        live.bind_deletion(
            self.registration,
            subject,
            terminal,
            self.intent,
            multiplexed,
        )
    }
}

impl LiveSessions {
    pub fn review_deletion(&self, access: SessionAccess, request: DeletionRequest) -> Disposition {
        match request {
            DeletionRequest::Delete(id) => self.review_one(access, id, DeletionIntent::Delete),
            DeletionRequest::Detach(id) => self.review_one(access, id, DeletionIntent::Detach),
            DeletionRequest::Bulk => Disposition::Bulk(
                self.entries
                    .values()
                    .filter_map(|id| {
                        let row = self.indices.get(id)?;
                        if !access.allows(row.session.owner().as_deref()) {
                            return None;
                        }
                        Some(ReviewedDeletion {
                            registration: self.capture_registration(id.clone())?,
                            intent: DeletionIntent::BulkDelete,
                        })
                    })
                    .collect(),
            ),
        }
    }

    fn review_one(&self, access: SessionAccess, id: Id, intent: DeletionIntent) -> Disposition {
        let Some(row) = self.indices.get(&id) else {
            // A repeated detach has no live viewer left. Only a deletion
            // may proceed to retirement of the saved record.
            if intent != DeletionIntent::Delete {
                return Disposition::Absent(id);
            }
            return Disposition::Detached(DetachedDeletion {
                id,
                access,
                origin: Arc::clone(&self.origin),
            });
        };
        if !access.allows(row.session.owner().as_deref()) {
            return Disposition::Absent(id);
        }
        match self.capture_registration(id) {
            Some(registration) => Disposition::Live(ReviewedDeletion {
                registration,
                intent,
            }),
            None => Disposition::Busy,
        }
    }
}
