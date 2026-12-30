//! An HTTP request owns its wait while the console authorizes the request and returns its grant.
use crate::office_sessions::waits::Admitted;
use reverie_contracts::terminal_lane_v1::{MAX_WAIT_REPLIES, Refusal, RequestId, WaitReply};
use reverie_core::session_waits::Capacity;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::time::Instant;

pub(super) struct WaitReservations<S>(Mutex<Table<S>>);

struct Table<S> {
    sequence: u64,
    requests: HashMap<RequestId, Option<Reserved<S>>>,
}

struct Reserved<S> {
    scope: S,
    admitted: Admitted,
    started: Instant,
}

/// Dropping the HTTP request cancels any reservation, including when the
/// console's response has not reached the front.
pub struct WaitReservation<S> {
    owner: Arc<WaitReservations<S>>,
    id: RequestId,
}

impl<S> Default for WaitReservations<S> {
    fn default() -> Self {
        Self(Mutex::new(Table {
            sequence: 0,
            requests: HashMap::new(),
        }))
    }
}

impl<S> WaitReservations<S> {
    fn table(&self) -> MutexGuard<'_, Table<S>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn begin(self: &Arc<Self>) -> Option<WaitReservation<S>> {
        let mut table = self.table();
        if table.requests.len() >= usize::from(MAX_WAIT_REPLIES) {
            return None;
        }
        let id = RequestId::try_new(table.sequence.checked_add(1)?)?;
        table.sequence = id.get();
        table.requests.insert(id, None);
        Some(WaitReservation {
            owner: self.clone(),
            id,
        })
    }
}

impl<S: Clone + PartialEq> WaitReservations<S> {
    pub(super) fn reserve(
        &self,
        id: RequestId,
        scope: S,
        admit: impl FnOnce(S) -> Result<Result<Admitted, Capacity>, Refusal>,
    ) -> Result<WaitReply, Refusal> {
        let mut table = self.table();
        let entry = table.requests.get_mut(&id).ok_or(Refusal::REPLACED)?;
        if let Some(original) = entry {
            return if original.scope == scope {
                Ok(WaitReply::Done)
            } else {
                Err(Refusal::REPLACED)
            };
        }
        let started = Instant::now();
        match admit(scope.clone())? {
            Ok(admitted) => {
                *entry = Some(Reserved {
                    scope,
                    admitted,
                    started,
                });
                Ok(WaitReply::Done)
            }
            Err(capacity) => Ok(capacity.into()),
        }
    }
}

impl<S> WaitReservation<S> {
    pub fn id(&self) -> RequestId {
        self.id
    }

    /// Consume only the wait that was reserved before the console returned this scope.
    pub fn take(self, scope: &S) -> Option<(Admitted, Instant)>
    where
        S: PartialEq,
    {
        let reserved = self.owner.table().requests.remove(&self.id).flatten()?;
        (reserved.scope == *scope).then_some((reserved.admitted, reserved.started))
    }
}

impl<S> Drop for WaitReservation<S> {
    fn drop(&mut self) {
        let removed = self.owner.table().requests.remove(&self.id);
        drop(removed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office_sessions::waits::Waits;
    use reverie_contracts::terminal_lane_v1::{AttachedSignalWait, RecordingPart, WaitRequest};
    use reverie_core::session_waits::{Limits, Outcome, Request, Signal};
    use std::time::Duration;
    use tokio::runtime::Handle;

    fn scope(timeout_ms: u32) -> AttachedSignalWait {
        AttachedSignalWait {
            registration: std::num::NonZeroU32::new(3).unwrap(),
            attachment: RequestId::try_new(1).unwrap(),
            recording: RequestId::try_new(2).unwrap(),
            wait: WaitRequest {
                session: RecordingPart::try_new(vec![65]).unwrap(),
                owner: None,
                timeout_ms,
                aborted: false,
            },
            until: vec![Signal::Stop],
            current: None,
            fresh: true,
        }
    }

    fn admit(waits: &Waits, scope: AttachedSignalWait) -> Result<Admitted, Capacity> {
        let request = Request {
            session: scope.wait.session.into_units(),
            owner: None,
            timeout_ms: scope.wait.timeout_ms,
            started_ms: 0,
            aborted: false,
        };
        let mut admitted = waits.signal_attached(
            request,
            scope.until,
            scope.current,
            scope.fresh,
            scope.attachment.get(),
        )?;
        if let Admitted::Pending(wait) = &mut admitted {
            wait.arm_before_handoff(&Handle::current());
        }
        Ok(admitted)
    }

    #[tokio::test]
    async fn dropping_the_request_releases_its_untransferred_wait() {
        let owner = Arc::new(WaitReservations::default());
        let waits = Waits::new(Limits {
            owner: 1,
            session: 1,
            total: 1,
        });
        let original = scope(10_000);
        let request = owner.begin().unwrap();
        let id = request.id();
        assert_eq!(
            owner.reserve(id, original.clone(), |scope| Ok(admit(&waits, scope))),
            Ok(WaitReply::Done)
        );
        assert_eq!(
            owner.reserve(id, original.clone(), |_| panic!(
                "read retry rearmed the wait"
            )),
            Ok(WaitReply::Done)
        );
        assert_eq!(waits.total_count(), 1);
        drop(request);
        assert_eq!(waits.total_count(), 0);
        assert_eq!(
            owner.reserve(id, original, |_| panic!("the HTTP request is gone")),
            Err(Refusal::REPLACED)
        );
    }

    #[tokio::test]
    async fn the_wait_expires_while_the_console_still_owns_input_dispatch() {
        let owner = Arc::new(WaitReservations::default());
        let waits = Waits::new(Limits {
            owner: 1,
            session: 1,
            total: 1,
        });
        let original = scope(10);
        let request = owner.begin().unwrap();
        owner
            .reserve(request.id(), original.clone(), |scope| {
                Ok(admit(&waits, scope))
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), wait_until_empty(&waits))
            .await
            .unwrap();
        let (Admitted::Pending(wait), _) = request.take(&original).unwrap() else {
            panic!("expected the original timed wait");
        };
        assert_eq!(wait.complete().await.unwrap().outcome, Outcome::TimedOut);
    }

    #[tokio::test]
    async fn a_changed_scope_cannot_take_the_reservation_or_leave_it_armed() {
        let owner = Arc::new(WaitReservations::default());
        let waits = Waits::new(Limits {
            owner: 1,
            session: 1,
            total: 1,
        });
        let original = scope(10_000);
        let request = owner.begin().unwrap();
        let id = request.id();
        owner
            .reserve(id, original.clone(), |scope| Ok(admit(&waits, scope)))
            .unwrap();
        assert_eq!(waits.total_count(), 1);
        let mut changed = original.clone();
        changed.recording = RequestId::try_new(3).unwrap();
        assert!(request.take(&changed).is_none());
        assert_eq!(waits.total_count(), 0);
        assert_eq!(
            owner.reserve(id, original, |_| panic!(
                "a mismatched claim has consumed the reservation"
            )),
            Err(Refusal::REPLACED),
        );
    }

    async fn wait_until_empty(waits: &Waits) {
        while waits.total_count() != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}
