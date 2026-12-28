//! Keep incoming text appendable. Divide an outgoing answer once, outside
//! the registry lock, so each take transfers just the next owned part.
use reverie_contracts::terminal_lane_v1::split;
use std::collections::VecDeque;

pub(super) struct Pending {
    first: String,
    rest: VecDeque<String>,
    bytes: usize,
}

impl Pending {
    pub(super) fn new(text: String) -> Self {
        Self {
            bytes: text.len(),
            first: text,
            rest: VecDeque::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.bytes
    }

    pub(super) fn join(mut self) -> String {
        self.first.reserve(self.bytes - self.first.len());
        for part in self.rest {
            self.first.push_str(&part);
        }
        self.first
    }

    pub(super) fn advance(mut self) -> (String, Option<Self>) {
        let (head, mut tail) = split(&self.first);
        if !tail.is_empty() {
            // Only the original string can span more than one wire part.
            while !tail.is_empty() {
                let (part, next) = split(tail);
                self.rest.push_back(part.to_owned());
                tail = next;
            }
            self.first = head.to_owned();
        }
        let remaining = self.rest.pop_front().map(|first| Self {
            bytes: self.bytes - self.first.len(),
            first,
            rest: self.rest,
        });
        (self.first, remaining)
    }
}
