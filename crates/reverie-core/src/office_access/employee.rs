//! Match an already authenticated agent to its current live employee record.
use crate::chat_message::trim;

pub struct Request<'a> {
    pub session: Option<&'a str>,
    pub parent: Option<&'a str>,
    pub service_present: bool,
    pub owner: Option<&'a str>,
    pub workspace: Workspace<'a>,
}

pub enum Workspace<'a> {
    Shared,
    Separate { username: &'a str, admin: bool },
}

pub struct Session<'a> {
    pub id: &'a str,
    pub owner: Option<&'a str>,
    pub pid: Option<f64>,
    pub exited: bool,
}

#[derive(Clone, Copy)]
pub struct Employee<'a> {
    pub id: &'a str,
    pub session: &'a str,
    pub owner: Option<&'a str>,
    pub stopped: bool,
    pub vacation: bool,
    pub migrating: bool,
}

/// Created from authenticated request facts and current company and terminal observations.
#[derive(Clone)]
pub struct Caller {
    owner: Option<String>,
    employee: String,
    session: String,
}

impl Caller {
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub fn employee(&self) -> &str {
        &self.employee
    }

    pub fn session(&self) -> &str {
        &self.session
    }
}

impl Request<'_> {
    pub fn admit<'a>(
        &self,
        terminal: Session<'_>,
        employees: impl Iterator<Item = Employee<'a>> + Clone,
    ) -> Option<(usize, Caller)> {
        let session = self.session?;
        if self.parent != Some(session) || self.service_present || !valid_session(session) {
            return None;
        }
        if !self.permits_terminal(session, terminal) {
            return None;
        }

        let mut matches = employees
            .clone()
            .enumerate()
            .filter(|(_, row)| row.session == session && row.owner == self.owner);
        let (index, row) = matches.next()?;
        if matches.next().is_some() || row.stopped || row.vacation || row.migrating {
            return None;
        }
        let duplicate = employees
            .filter(|other| other.id == row.id && other.owner == self.owner)
            .nth(1)
            .is_some();
        (!duplicate).then(|| {
            (
                index,
                Caller {
                    owner: self.owner.map(str::to_owned),
                    employee: row.id.to_owned(),
                    session: session.to_owned(),
                },
            )
        })
    }

    fn permits_terminal(&self, session: &str, terminal: Session<'_>) -> bool {
        if terminal.id != session || terminal.owner != self.owner || terminal.exited {
            return false;
        }
        if !terminal.pid.is_some_and(|pid| pid.is_finite() && pid > 0.0) {
            return false;
        }
        match self.workspace {
            Workspace::Shared => true,
            Workspace::Separate { username, admin } => {
                admin
                    || self
                        .owner
                        .is_some_and(|owner| !owner.is_empty() && owner == username)
            }
        }
    }
}

fn valid_session(session: &str) -> bool {
    let units: Vec<_> = session.encode_utf16().collect();
    (1..=100).contains(&units.len()) && trim(&units) == units
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_employee_requires_exact_current_parent_terminal_and_unique_company_binding() {
        let mut request = Request {
            session: Some("session"),
            parent: Some("session"),
            service_present: false,
            owner: Some("owner"),
            workspace: Workspace::Separate {
                username: "owner",
                admin: false,
            },
        };
        let terminal = || Session {
            id: "session",
            owner: Some("owner"),
            pid: Some(13.0),
            exited: false,
        };
        let employee = || Employee {
            id: "employee",
            session: "session",
            owner: Some("owner"),
            stopped: false,
            vacation: false,
            migrating: false,
        };
        let (index, caller) = request.admit(terminal(), [employee()].into_iter()).unwrap();
        assert_eq!(
            (index, caller.owner(), caller.employee(), caller.session()),
            (0, Some("owner"), "employee", "session")
        );
        assert!(
            request
                .admit(
                    terminal(),
                    [
                        employee(),
                        Employee {
                            session: "other",
                            ..employee()
                        }
                    ]
                    .into_iter()
                )
                .is_none()
        );
        assert!(
            request
                .admit(
                    terminal(),
                    [
                        employee(),
                        Employee {
                            id: "other",
                            ..employee()
                        }
                    ]
                    .into_iter()
                )
                .is_none()
        );
        assert!(
            request
                .admit(
                    terminal(),
                    [Employee {
                        migrating: true,
                        ..employee()
                    }]
                    .into_iter()
                )
                .is_none()
        );
        assert!(
            request
                .admit(
                    Session {
                        exited: true,
                        ..terminal()
                    },
                    [employee()].into_iter()
                )
                .is_none()
        );
        request.parent = Some("sess");
        assert!(
            request
                .admit(terminal(), [employee()].into_iter())
                .is_none()
        );
        request.parent = Some("session");
        request.workspace = Workspace::Separate {
            username: "foreign",
            admin: false,
        };
        assert!(
            request
                .admit(terminal(), [employee()].into_iter())
                .is_none()
        );
    }
}
