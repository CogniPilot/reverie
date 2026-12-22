//! Assignment availability is indexed once for each committed Board revision.
use super::{Object, Snapshot, Units, Value, as_object, card_id, number, stringify, text};
use reverie_core::assignment_goal::prompt::{self, Card, Prompt};
use std::{cmp::Ordering, collections::HashMap};

const NO_DUE: f64 = 9_007_199_254_740_991.0;
const WAIT_TAGS: &[&str] = &[
    "wait:review",
    "wait:merge",
    "wait:ci",
    "wait:owner",
    "wait:capacity",
];

#[derive(Default)]
pub(super) struct Index(HashMap<Units, Queue>);

#[derive(Default)]
struct Queue {
    available: Vec<usize>,
    waiting: usize,
    deferred: usize,
    completed: Option<(usize, f64)>,
}

impl Index {
    pub(super) fn new(cards: &[Value]) -> Self {
        let mut by_owner: HashMap<Units, Queue> = HashMap::new();
        for (index, value) in cards.iter().enumerate() {
            let Some(card) = as_object(value) else {
                continue;
            };
            let Some(owner) = text(card.get("owner")).filter(|owner| !owner.is_empty()) else {
                continue;
            };
            if let Some(status) = Status::of(card) {
                let queue = by_owner.entry(owner.to_vec()).or_default();
                queue.add(index, card, status);
            }
        }
        for queue in by_owner.values_mut() {
            queue
                .available
                .sort_by(|a, b| compare(&cards[*a], &cards[*b]));
        }
        Self(by_owner)
    }

    pub(super) fn summary(&self, owner: &[u16], cards: &[Value]) -> Value {
        let mut summary = Object::default();
        let queue = self.0.get(owner);
        let mut active = Vec::new();
        summary.set(
            "waiting",
            Value::Number(queue.map_or(0, |queue| queue.waiting) as f64),
        );
        summary.set(
            "deferred",
            Value::Number(queue.map_or(0, |queue| queue.deferred) as f64),
        );
        for card in self.available(owner, cards) {
            let Some(id) = card_id(card) else { continue };
            if as_object(card).and_then(Status::of) == Some(Status::Doing) {
                active.push(Value::String(id.to_vec()));
            } else {
                summary.set("next", Value::String(id.to_vec()));
                break;
            }
        }
        summary.set("activeCards", Value::Array(active));
        Value::Object(summary)
    }

    fn available<'a>(
        &'a self,
        owner: &[u16],
        cards: &'a [Value],
    ) -> impl Iterator<Item = &'a Value> {
        self.0
            .get(owner)
            .into_iter()
            .flat_map(|queue| queue.available.iter())
            .map(|&index| &cards[index])
    }

    fn completed<'a>(&self, owner: &[u16], cards: &'a [Value]) -> Option<&'a Object> {
        let (index, _) = self.0.get(owner)?.completed?;
        as_object(&cards[index])
    }
}

impl Queue {
    fn add(&mut self, index: usize, card: &Object, status: Status) {
        match status {
            Status::Blocked => self.waiting += 1,
            Status::Done => {
                let updated = number(card.get("updatedAt")).unwrap_or(0.0);
                if self.completed.is_none_or(|(_, prior)| updated > prior) {
                    self.completed = Some((index, updated));
                }
            }
            Status::Doing | Status::Todo if tagged(card, WAIT_TAGS) => self.waiting += 1,
            Status::Doing | Status::Todo if tagged(card, &["wait:queue"]) => self.deferred += 1,
            Status::Doing | Status::Todo => self.available.push(index),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Doing,
    Todo,
    Blocked,
    Done,
}

impl Status {
    fn of(card: &Object) -> Option<Self> {
        let status = text(card.get("status"))?;
        [
            ("doing", Self::Doing),
            ("todo", Self::Todo),
            ("blocked", Self::Blocked),
            ("done", Self::Done),
        ]
        .into_iter()
        .find(|(name, _)| status.iter().copied().eq(name.encode_utf16()))
        .map(|(_, status)| status)
    }
}

fn tagged(card: &Object, options: &[&str]) -> bool {
    let Some(Value::Array(tags)) = card.get("tags") else {
        return false;
    };
    tags.iter().filter_map(|tag| text(Some(tag))).any(|tag| {
        options
            .iter()
            .any(|option| tag.iter().copied().eq(option.encode_utf16()))
    })
}

fn compare(a: &Value, b: &Value) -> Ordering {
    let (Some(a), Some(b)) = (as_object(a), as_object(b)) else {
        return Ordering::Equal;
    };
    Status::of(a)
        .cmp(&Status::of(b))
        .then_with(|| compare_number(a, b, "end", NO_DUE))
        .then_with(|| compare_number(a, b, "createdAt", 0.0))
        .then_with(|| {
            compare_id(
                text(a.get("id")).unwrap_or_default(),
                text(b.get("id")).unwrap_or_default(),
            )
        })
}

fn compare_number(a: &Object, b: &Object, key: &str, default: f64) -> Ordering {
    number(a.get(key))
        .unwrap_or(default)
        .partial_cmp(&number(b.get(key)).unwrap_or(default))
        .unwrap_or(Ordering::Equal)
}

// Board IDs are ASCII. Use the installed console's en-US collation for their
// allowed punctuation and letters so queues have the same order on every host.
fn compare_id(a: &[u16], b: &[u16]) -> Ordering {
    fn weight(unit: u16) -> u16 {
        match unit {
            95 => 0, // _
            45 => 1, // -
            58 => 2, // :
            46 => 3, // .
            65..=90 => unit + 32,
            _ => unit,
        }
    }
    a.iter()
        .copied()
        .map(weight)
        .cmp(b.iter().copied().map(weight))
        .then_with(|| {
            let upper = |unit: &u16| (65..=90).contains(unit);
            a.iter().map(upper).cmp(b.iter().map(upper))
        })
}

impl Snapshot {
    pub(super) fn assignment_index(&self) -> &Index {
        self.assignments.get_or_init(|| Index::new(&self.cards))
    }

    pub fn open_assignments(&self, owner: &[u16]) -> String {
        let cards = self
            .assignment_index()
            .available(owner, &self.cards)
            .filter_map(as_object)
            .filter_map(|card| assignment_card(card, usize::MAX))
            .collect();
        stringify(&Value::Array(cards))
    }

    pub fn goal_prompt(&self, owner: &[u16]) -> Option<Prompt<'_>> {
        let cards: Vec<_> = self
            .assignment_index()
            .available(owner, &self.cards)
            .filter_map(as_object)
            .filter_map(|card| {
                Some(Card {
                    id: text(card.get("id"))?,
                    title: text(card.get("title"))?,
                    status: match Status::of(card)? {
                        Status::Doing => "doing",
                        Status::Todo => "todo",
                        _ => return None,
                    },
                })
            })
            .collect();
        prompt::assemble(&cards)
    }

    pub fn resume_assignment(&self, owner: &[u16]) -> String {
        let index = self.assignment_index();
        let active = index
            .available(owner, &self.cards)
            .next()
            .and_then(as_object)
            .and_then(|card| assignment_card(card, 100))
            .unwrap_or(Value::Null);
        let completed = index
            .completed(owner, &self.cards)
            .and_then(resume_completion)
            .unwrap_or(Value::Null);
        let mut data = Object::default();
        data.set("activeCard", active);
        data.set("lastRecordedCompletion", completed);
        stringify(&Value::Object(data))
    }
}

fn assignment_card(card: &Object, title_limit: usize) -> Option<Value> {
    let mut data = Object::default();
    data.set("id", card.get("id")?.clone());
    data.set("status", card.get("status")?.clone());
    let title = text(card.get("title"))?;
    data.set(
        "title",
        Value::String(title[..title.len().min(title_limit)].to_vec()),
    );
    Some(Value::Object(data))
}

fn resume_completion(card: &Object) -> Option<Value> {
    let mut data = Object::default();
    data.set("id", card.get("id")?.clone());
    data.set(
        "at",
        card.get("doneAt")
            .or_else(|| card.get("updatedAt"))?
            .clone(),
    );
    Some(Value::Object(data))
}

/// A card in progress, for a view of what its owner is doing.
pub struct Doing<'a> {
    pub id: &'a [u16],
    pub title: &'a [u16],
    pub owner: &'a [u16],
    /// When the card is due to end, if it says.
    pub end: Option<f64>,
}

impl Snapshot {
    /// Every card in progress that has an owner, in Board order.
    pub fn doing(&self) -> impl Iterator<Item = Doing<'_>> {
        self.cards.iter().filter_map(as_object).filter_map(|card| {
            (Status::of(card)? == Status::Doing).then_some(())?;
            Some(Doing {
                id: text(card.get("id"))?,
                title: text(card.get("title"))?,
                owner: text(card.get("owner")).filter(|owner| !owner.is_empty())?,
                end: number(card.get("end")).filter(|end| end.is_finite()),
            })
        })
    }
}
