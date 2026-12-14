//! Custody of browser bindings for connections actually accepted by this front.
#[cfg(target_os = "linux")]
use reverie_owner_sessions::BrowserTicket;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

#[cfg(target_os = "linux")]
const MAX_BINDINGS: usize = 4;

#[derive(Clone, Default)]
pub(crate) struct OwnerStreams(Arc<Shared>);

#[derive(Default)]
struct Shared {
    entries: Mutex<Entries>,
    wake: Notify,
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use reverie_owner_sessions::OfficeSessions;
    use serde_json::{Value, json};

    fn issue(sessions: &mut OfficeSessions, scope: &str) -> BrowserTicket {
        let reply = sessions.dispatch(&json!({
            "version":1,"scope":scope,
            "request":{"op":"issue","nowMs":1,"observedEpoch":1,
                "account":{"version":1,"username":"fixture","epoch":1,"passwordChangedAt":1,
                    "mustChange":false,"password":{"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"}}},
        }).to_string()).unwrap();
        let issued: Value = serde_json::from_str(&reply).unwrap();
        sessions
            .browser(issued["token"].as_str().unwrap(), 2)
            .unwrap()
    }

    #[test]
    fn admitted_streams_can_be_revoked_without_touching_other_connections() {
        let mut sessions = OfficeSessions::default();
        let owner = issue(&mut sessions, "owner");
        let invited = issue(&mut sessions, "00000000-0000-4000-8000-000000000001");
        let streams = OwnerStreams::default();
        assert!(!streams.bind(1, owner.clone()));
        for id in 1..=3 {
            streams.open(id);
        }
        assert!(streams.bind(1, owner.clone()));
        assert!(streams.bind(1, owner.clone()));
        assert!(streams.bind(2, invited));
        let earlier = streams.next_bindings("");
        let later = streams.next_bindings(earlier[0].ticket.scope());
        assert_eq!((earlier[0].id, later[0].id), (2, 1));
        assert_eq!(later.len(), 1);
        streams.request_close(|ticket| ticket == &owner);
        assert_eq!(streams.take_close(), Some(1));
        assert!(!streams.bind(1, owner.clone()));
        streams.closed(2);
        streams.close_binding(&earlier[0]);
        assert_eq!(streams.take_close(), None);
        assert!(streams.bind(3, owner));
    }
}

#[derive(Default)]
struct Entries {
    live: BTreeMap<u64, Connection>,
    closing: BTreeSet<u64>,
}

#[derive(Default)]
struct Connection {
    #[cfg(target_os = "linux")]
    tickets: Vec<BrowserTicket>,
    #[cfg(target_os = "linux")]
    closing: bool,
}

#[cfg(target_os = "linux")]
pub(super) struct Binding {
    id: u64,
    pub(super) ticket: BrowserTicket,
}

impl OwnerStreams {
    pub(super) fn open(&self, id: u64) {
        self.0
            .entries
            .lock()
            .expect("stream registry")
            .live
            .insert(id, Connection::default());
    }

    pub(super) fn closed(&self, id: u64) {
        let mut entries = self.0.entries.lock().expect("stream registry");
        entries.live.remove(&id);
        entries.closing.remove(&id);
    }

    #[cfg(target_os = "linux")]
    pub(super) fn bind(&self, id: u64, ticket: BrowserTicket) -> bool {
        let mut entries = self.0.entries.lock().expect("stream registry");
        let Some(connection) = entries.live.get_mut(&id).filter(|conn| !conn.closing) else {
            return false;
        };
        if connection.tickets.contains(&ticket) {
            return true;
        }
        if connection.tickets.len() == MAX_BINDINGS {
            return false;
        }
        connection.tickets.push(ticket);
        true
    }

    #[cfg(target_os = "linux")]
    pub(super) fn request_close(&self, mut revoked: impl FnMut(&BrowserTicket) -> bool) {
        let mut entries = self.0.entries.lock().expect("stream registry");
        let Entries { live, closing } = &mut *entries;
        for (id, connection) in live {
            if !connection.closing && connection.tickets.iter().any(&mut revoked) {
                connection.closing = true;
                closing.insert(*id);
            }
        }
        if !closing.is_empty() {
            self.0.wake.notify_one();
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn close_binding(&self, binding: &Binding) {
        let mut entries = self.0.entries.lock().expect("stream registry");
        if let Some(connection) = entries.live.get_mut(&binding.id)
            && !connection.closing
            && connection.tickets.contains(&binding.ticket)
        {
            connection.closing = true;
            entries.closing.insert(binding.id);
            self.0.wake.notify_one();
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn next_bindings(&self, after: &str) -> Vec<Binding> {
        let entries = self.0.entries.lock().expect("stream registry");
        let active = entries
            .live
            .iter()
            .filter(|(_, connection)| !connection.closing);
        let scopes = active
            .clone()
            .flat_map(|(_, connection)| connection.tickets.iter().map(BrowserTicket::scope))
            .collect::<BTreeSet<_>>();
        let Some(scope) = scopes
            .iter()
            .find(|scope| **scope > after)
            .or_else(|| scopes.first())
            .copied()
        else {
            return Vec::new();
        };
        active
            .flat_map(|(&id, connection)| {
                connection
                    .tickets
                    .iter()
                    .filter(move |ticket| ticket.scope() == scope)
                    .map(move |ticket| Binding {
                        id,
                        ticket: ticket.clone(),
                    })
            })
            .collect()
    }

    pub(super) fn take_close(&self) -> Option<u64> {
        self.0
            .entries
            .lock()
            .expect("stream registry")
            .closing
            .pop_first()
    }

    pub(super) async fn next_close(&self) -> u64 {
        loop {
            if let Some(id) = self.take_close() {
                return id;
            }
            self.0.wake.notified().await;
        }
    }
}
