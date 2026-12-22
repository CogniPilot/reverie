//! What a room seat shows of the employee its session is bound to.
use crate::{
    owner_account::office_identity::read_company,
    phone_modes::{Mode, PhoneModes, Status},
};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::chat_room::{FOCUS_CARDS, focus_title};
use serde::Deserialize;
use std::{collections::HashMap, path::Path};

#[derive(Deserialize)]
struct Company {
    #[serde(default)]
    employees: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: String,
    owner: Option<serde_json::Value>,
    session_id: Option<serde_json::Value>,
    pronouns: Option<serde_json::Value>,
}

pub(super) struct Employee {
    pub(super) id: String,
    pub(super) pronouns: Option<Vec<u16>>,
}

/// The employees of the primary Office by session, and their phone modes.
pub(super) struct Employees {
    /// A session that two records claim, or another console owner's record, binds no one.
    by_session: HashMap<String, Option<Employee>>,
    phones: Option<PhoneModes>,
    /// Each employee's cards in progress, the one that ends soonest first.
    doing: HashMap<Vec<u16>, Vec<Card>>,
    now: f64,
}

impl Employees {
    /// A company or phone-mode file that cannot be read leaves its facts unsaid.
    pub(super) fn read(root: &Path, now: f64) -> Self {
        let mut by_session = HashMap::new();
        let company = read_company::<Company>(root).ok().flatten();
        for record in company.map(|company| company.employees).unwrap_or_default() {
            let Some(serde_json::Value::String(session)) = record.session_id else {
                continue;
            };
            let employee = record.owner.is_none().then(|| Employee {
                id: record.id,
                pronouns: match record.pronouns {
                    Some(serde_json::Value::String(text)) if !text.is_empty() => {
                        Some(text.encode_utf16().collect())
                    }
                    _ => None,
                },
            });
            by_session
                .entry(session)
                .and_modify(|claimed| *claimed = None)
                .or_insert(employee);
        }
        let mut phones = PhoneModes::new(Some(root.to_owned()));
        let phones = phones.reload(now).is_ok().then_some(phones);
        Self {
            by_session,
            phones,
            doing: doing(root),
            now,
        }
    }

    pub(super) fn of(&self, session: &[u16]) -> Option<&Employee> {
        let session = String::from_utf16(session).ok()?;
        self.by_session.get(&session)?.as_ref()
    }

    /// How a message reaches the seat's phone: the employee's choice, where an
    /// employee starts on vibrate, or a ring for a session that is no employee's.
    pub(super) fn alert_mode(&self, employee: Option<&Employee>) -> Option<Value> {
        let phones = self.phones.as_ref()?;
        let status = match employee {
            Some(employee) => phones.status(&employee.id, self.now, Mode::Vibrate),
            None => Status::Default { mode: Mode::Ring },
        };
        js_json::parse(&serde_json::to_string(&status).ok()?, 4).ok()
    }
}

/// A Board card as a seat shows it.
struct Card {
    id: Vec<u16>,
    title: Vec<u16>,
    end: Option<f64>,
}

/// A Board that cannot be read shows no cards.
fn doing(root: &Path) -> HashMap<Vec<u16>, Vec<Card>> {
    let mut doing = HashMap::<_, Vec<Card>>::new();
    let Ok(board) = crate::board::read_issues(root) else {
        return doing;
    };
    for card in board.doing() {
        doing.entry(card.owner.to_vec()).or_default().push(Card {
            id: card.id.to_vec(),
            title: focus_title(card.title),
            end: card.end,
        });
    }
    for cards in doing.values_mut() {
        cards.sort_by(|left, right| {
            let end = |card: &Card| card.end.unwrap_or(f64::INFINITY);
            end(left)
                .total_cmp(&end(right))
                .then_with(|| left.id.cmp(&right.id))
        });
    }
    doing
}

impl Employees {
    /// What the employee is doing: its first cards in progress, and how many more there are.
    pub(super) fn focus(&self, employee: &Employee) -> Option<(Value, Option<Value>)> {
        let id: Vec<u16> = employee.id.encode_utf16().collect();
        let cards = self.doing.get(&id)?;
        let shown = cards.iter().take(FOCUS_CARDS).map(|card| {
            let mut view = Object::default();
            view.set("id", Value::String(card.id.clone()));
            view.set("title", Value::String(card.title.clone()));
            if let Some(end) = card.end {
                view.set("end", Value::Number(end));
            }
            Value::Object(view)
        });
        let more = cards
            .len()
            .checked_sub(FOCUS_CARDS)
            .filter(|more| *more > 0);
        Some((
            Value::Array(shown.collect()),
            more.map(|more| Value::Number(more as f64)),
        ))
    }
}
