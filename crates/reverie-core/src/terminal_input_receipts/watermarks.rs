use std::collections::VecDeque;

const MAX_CLIENTS: usize = 256;

/// Sequences are nonnegative JavaScript safe integers on the existing wire.
#[derive(Clone, Copy)]
pub struct InputSequence(i64);

impl InputSequence {
    pub fn from_wire(value: f64) -> Option<Self> {
        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
        (value.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER).contains(&value))
            .then_some(Self(value as i64))
    }
}

/// Negative-only replay evidence, kept for the lifetime of a session.
#[derive(Default)]
pub struct InputWatermarks {
    clients: VecDeque<(Vec<u16>, i64)>,
}

impl InputWatermarks {
    pub fn last(&self, client: &[u16]) -> i64 {
        self.position(client)
            .map_or(0, |index| self.clients[index].1)
    }

    pub fn spent(&self, client: &[u16], seq: InputSequence) -> bool {
        self.position(client)
            .is_some_and(|index| seq.0 <= self.clients[index].1)
    }

    pub fn claim(&mut self, client: &[u16], seq: InputSequence) -> bool {
        if let Some(index) = self.position(client) {
            if seq.0 <= self.clients[index].1 {
                return false;
            }
            self.clients.remove(index);
        }
        self.clients.push_back((client.to_vec(), seq.0));
        if self.clients.len() > MAX_CLIENTS {
            self.clients.pop_front();
        }
        true
    }

    pub fn forget(&mut self, client: &[u16], seq: InputSequence) {
        if let Some(index) = self.position(client)
            && self.clients[index].1 == seq.0
        {
            self.clients[index].1 = seq.0 - 1;
        }
    }

    fn position(&self, client: &[u16]) -> Option<usize> {
        self.clients.iter().rposition(|entry| entry.0 == client)
    }
}
