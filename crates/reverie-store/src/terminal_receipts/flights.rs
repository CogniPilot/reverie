use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

/// A sender and an owner recovery cannot operate on the same session at once.
#[derive(Default)]
pub(super) struct Flights(Arc<Mutex<BTreeSet<String>>>);

impl Flights {
    pub(super) fn begin(&self, session: &str) -> Option<Flight> {
        self.0
            .lock()
            .ok()?
            .insert(session.to_owned())
            .then(|| Flight {
                sessions: self.0.clone(),
                session: session.to_owned(),
            })
    }

    pub(super) fn active(&self, session: &str) -> bool {
        self.0
            .lock()
            .map_or(true, |sessions| sessions.contains(session))
    }

    pub(super) fn owns(&self, flight: &Flight) -> bool {
        Arc::ptr_eq(&self.0, &flight.sessions)
    }
}

pub struct Flight {
    sessions: Arc<Mutex<BTreeSet<String>>>,
    session: String,
}

impl Flight {
    pub(super) fn session(&self) -> &str {
        &self.session
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.remove(&self.session);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Flights;

    #[test]
    fn an_active_send_blocks_recovery_only_for_its_own_session() {
        let flights = Flights::default();
        let first = flights.begin("first").unwrap();
        assert!(flights.active("first"));
        assert!(flights.begin("first").is_none());
        assert!(flights.begin("second").is_some());
        drop(first);
        assert!(flights.begin("first").is_some());
    }
}
