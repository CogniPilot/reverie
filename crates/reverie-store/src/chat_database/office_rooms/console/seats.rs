//! A room's members as the chat app shows them: the stored seat and what is known of its session.
use super::{super::Error, ConsoleMoment, employees::Employees};
use crate::{chat_journal::truthy, office_sessions::SavedOfficeSessions};
use reverie_contracts::{
    js_json::{Object, Value},
    tmux_panes::{self, Liveness},
};
use reverie_core::chat_room::{accent_hue, display_name};
use std::path::Path;

/// What the Office's session registry and its pane listing say of the sessions behind the seats.
pub(super) struct Sessions<'a> {
    saved: Option<SavedOfficeSessions>,
    panes: Option<&'a str>,
    employees: Employees,
}

/// A session of the primary Office that the registry binds to a pane.
struct Session {
    name: Vec<u16>,
    mode: Option<Vec<u16>>,
    /// Unknown when the pane listing could not be read or does not settle it.
    alive: Option<bool>,
}

impl<'a> Sessions<'a> {
    /// A registry that cannot be read leaves the seats with what the room stores.
    pub(super) fn read(root: &Path, moment: ConsoleMoment<'a>) -> Self {
        Self {
            saved: SavedOfficeSessions::read(root).ok(),
            panes: moment.panes,
            employees: Employees::read(root, moment.now),
        }
    }

    fn session(&self, id: &[u16]) -> Option<Session> {
        let seat = self.saved.as_ref()?.seat(&String::from_utf16(id).ok()?)?;
        // Another console owner's session is not this Office's to describe.
        if seat.binding.owner().is_some() {
            return None;
        }
        let alive = match tmux_panes::liveness(self.panes, &seat.binding.mux_name) {
            Liveness::Live(pid) => Some(pid == seat.binding.pid),
            Liveness::Missing | Liveness::Dead => Some(false),
            Liveness::Unreadable | Liveness::Ambiguous => None,
        };
        let name = seat.name.encode_utf16().collect::<Vec<_>>();
        Some(Session {
            name: display_name(&name),
            mode: (!seat.mode.is_empty()).then(|| seat.mode.encode_utf16().collect()),
            alive,
        })
    }

    /// The member views of one room record, in seat order.
    pub(super) fn views(&self, record: &Object) -> Result<Value, Error> {
        let members = match record.get("members") {
            Some(Value::Array(members)) => members.as_slice(),
            None => &[],
            Some(_) => return Err(invalid()),
        };
        // An archived room shows no one at work.
        let working = !truthy(record.get("archivedAt"));
        members
            .iter()
            .map(|member| match member {
                Value::Object(seat) => self.view(seat, working).map(Value::Object),
                _ => Err(invalid()),
            })
            .collect::<Result<_, _>>()
            .map(Value::Array)
    }

    fn view(&self, seat: &Object, working: bool) -> Result<Object, Error> {
        let Some(Value::String(id)) = seat.get("sessionId") else {
            return Err(invalid());
        };
        let session = self.session(id);
        let employee = self.employees.of(id);
        let live_name = session.as_ref().map(|session| session.name.as_slice());
        let mut view = seat.clone();
        view.set("name", Value::String(name(seat, id, live_name)));
        let (mode, alive) = session.map_or((None, None), |session| (session.mode, session.alive));
        let (focus, more) = employee
            .filter(|_| working)
            .and_then(|employee| self.employees.focus(employee))
            .map_or((None, None), |(focus, more)| (Some(focus), more));
        let optional = [
            ("mode", mode.map(Value::String)),
            ("alertMode", self.employees.alert_mode(employee)),
            ("alive", alive.map(Value::Bool)),
            ("hue", Some(Value::Number(f64::from(accent_hue(id))))),
            (
                "pronouns",
                employee.and_then(|employee| employee.pronouns.clone().map(Value::String)),
            ),
            ("focus", focus),
            ("focusMore", more),
        ];
        for (key, value) in optional {
            if let Some(value) = value {
                view.set(key, value);
            }
        }
        Ok(view)
    }
}

/// The session's own name, the name last kept on the seat, or the short session ID.
fn name(seat: &Object, session: &[u16], live: Option<&[u16]>) -> Vec<u16> {
    let kept = match seat.get("lastName") {
        Some(Value::String(name)) => display_name(name),
        _ => Vec::new(),
    };
    match live {
        Some(live) if !live.is_empty() => live.to_vec(),
        _ if !kept.is_empty() => kept,
        _ => session[..session.len().min(8)].to_vec(),
    }
}

fn invalid() -> Error {
    Error::Refused("Invalid chat room member".into())
}
