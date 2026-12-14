//! Admit roster writes through the current native browser authority.
use super::{ACCESS_CHANGING, Accounts, CHANGED, LOCK_WAIT, Problem, now_ms, signin};
use crate::office_http::people::validate_grants;
use crate::owner_identity::CurrentStatus;
use reverie_owner_sessions::OfficeSessions;
use reverie_store::{
    StoreError,
    owner_account::{
        Policy,
        audit::CredentialEvent,
        office_identity::{Role, administration, roster},
    },
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, MutexGuard};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::office_http) struct InviteCommand {
    pub(in crate::office_http) input: administration::Invite,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::office_http) struct EditCommand {
    pub(in crate::office_http) scope: String,
    pub(in crate::office_http) patch: roster::Patch,
    pub(in crate::office_http) own_profile: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::office_http) struct Invited {
    id: String,
    pub(in crate::office_http) one_time_password: String,
    #[serde(skip)]
    pub(in crate::office_http) person: roster::PublicPerson,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::office_http) struct Reset {
    one_time_password: String,
}

impl Accounts {
    pub(in crate::office_http) fn invite_person(
        &self,
        browser: CurrentStatus,
        command: InviteCommand,
    ) -> Result<Invited, Problem> {
        require_owner(&browser)?;
        if matches!(
            std::env::var("REVERIE_MULTIUSER").as_deref(),
            Ok("1" | "true")
        ) {
            return Err(Problem::new(
                409,
                "Shared-office accounts are unavailable in separate-workspace mode",
            ));
        }
        validate_grants(&self.root, command.input.profile.room_grants())?;
        let actor = self.roster_actor(&browser)?;
        let role = command.input.profile.role.name();
        let mut fence = None;
        let receipt =
            administration::invite(&self.root, LOCK_WAIT, command.input, now_ms(), || {
                fence = self.commit_session(&browser, &actor);
                fence.is_some()
            })
            .map_err(roster_error)?;
        drop(fence);
        let administration::Invitation::Created {
            id,
            username,
            person,
            one_time_password,
        } = receipt
        else {
            return Err(invite_refusal(receipt));
        };
        self.audit(
            &id,
            CredentialEvent::OwnerBootstrapped {
                actor: &browser.scope,
                username: &username,
                replaced: false,
                policy: Policy::Enforce,
            },
        );
        self.audit(
            "owner",
            CredentialEvent::OfficeAccountCreated {
                actor: &browser.scope,
                person: &id,
                role,
            },
        );
        Ok(Invited {
            id,
            person,
            one_time_password,
        })
    }

    pub(in crate::office_http) fn edit_person(
        &self,
        browser: CurrentStatus,
        command: EditCommand,
    ) -> Result<(), Problem> {
        if command.own_profile {
            if command.scope != browser.scope || command.patch.changes_access() {
                return Err(Problem::new(403, "Edit only your own Office profile"));
            }
            if browser.scope == "owner" {
                return Err(Problem::new(
                    409,
                    "Edit the primary owner profile from the chat profile button",
                ));
            }
        } else {
            require_owner(&browser)?;
            if let Some(rooms) = command.patch.room_grants() {
                validate_grants(&self.root, rooms)?;
            }
        }
        let fields = command.patch.fields();
        let changes_access = command.patch.changes_access();
        let scope = command.scope;
        let change = roster::Change::Edit {
            scope: scope.clone(),
            patch: command.patch,
        };
        self.publish_roster_edit(&browser, &scope, change, changes_access)?;
        if !command.own_profile {
            self.audit(
                "owner",
                CredentialEvent::OfficeAccountUpdated {
                    actor: &browser.scope,
                    person: &scope,
                    fields: &fields,
                },
            );
        }
        Ok(())
    }

    fn publish_roster_edit(
        &self,
        browser: &CurrentStatus,
        scope: &str,
        change: roster::Change,
        changes_access: bool,
    ) -> Result<(), Problem> {
        let actor = self.roster_actor(browser)?;
        let mut fence = None;
        let mut pause = None;
        let mut failure = CHANGED;
        let receipt = roster::write(&self.root, LOCK_WAIT, change, |_| {
            let Some(current) = self.commit_session(browser, &actor) else {
                return Ok(false);
            };
            if !changes_access {
                fence = Some(current);
                return Ok(true);
            }
            let Some(held) = AccessPause::begin(&self.sessions, current, scope) else {
                failure = ACCESS_CHANGING;
                return Ok(false);
            };
            pause = Some(held);
            let revoked = administration::revoke_access(&self.root, LOCK_WAIT, scope);
            if revoked.as_ref().is_ok_and(|revoked| *revoked)
                || revoked.as_ref().err().is_some_and(StoreError::is_uncertain)
            {
                self.sessions.blocking_lock().clear_browser_scope(scope);
            }
            revoked
        })
        .map_err(roster_error)?;
        drop(fence);
        drop(pause);
        if receipt == roster::Receipt::Refused {
            return Err(failure);
        }
        saved(receipt)
    }

    pub(in crate::office_http) fn advance_roster_cursor(
        &self,
        browser: CurrentStatus,
        cursor: roster::Cursor,
    ) -> Result<f64, Problem> {
        let actor = self.roster_actor(&browser)?;
        let change = roster::Change::Advance {
            scope: browser.scope.clone(),
            cursor,
            now: now_ms() as f64,
        };
        let mut fence = None;
        let receipt = roster::write(&self.root, LOCK_WAIT, change, |_| {
            fence = self.commit_session(&browser, &actor);
            Ok(fence.is_some())
        })
        .map_err(roster_error)?;
        drop(fence);
        match receipt {
            roster::Receipt::Cursor(at) => Ok(at),
            receipt => Err(roster_refusal(receipt)),
        }
    }

    pub(in crate::office_http) fn reset_person(
        &self,
        browser: CurrentStatus,
        scope: String,
    ) -> Result<Reset, Problem> {
        require_owner(&browser)?;
        let actor = self.roster_actor(&browser)?;
        let mut fence = None;
        let result = administration::reset(&self.root, LOCK_WAIT, &scope, now_ms(), || {
            fence = self.commit_session(&browser, &actor);
            fence.is_some()
        });
        if result.as_ref().err().is_some_and(StoreError::is_uncertain)
            && let Some(sessions) = &mut fence
        {
            sessions.clear_browser_scope(&scope);
        }
        let receipt = result.map_err(roster_error)?;
        match receipt {
            administration::Reset::Updated { one_time_password } => {
                fence
                    .ok_or(Problem::UNAVAILABLE)?
                    .clear_browser_scope(&scope);
                self.audit(
                    &scope,
                    CredentialEvent::PasswordReset {
                        actor: &browser.scope,
                    },
                );
                self.audit(
                    "owner",
                    CredentialEvent::OfficeAccountReset {
                        actor: &browser.scope,
                        person: &scope,
                    },
                );
                Ok(Reset { one_time_password })
            }
            administration::Reset::Missing => Err(roster_refusal(roster::Receipt::Missing)),
            administration::Reset::Changed => Err(CHANGED),
        }
    }

    fn roster_actor(&self, browser: &CurrentStatus) -> Result<signin::Candidate, Problem> {
        super::store(signin::current(&self.root, browser.scope.clone()))?
            .filter(|current| current.revision == browser.account.revision && !current.must_change)
            .ok_or(CHANGED)
    }
}

struct AccessPause<'a> {
    sessions: &'a Mutex<OfficeSessions>,
    scope: &'a str,
}

impl<'a> AccessPause<'a> {
    fn begin(
        sessions: &'a Mutex<OfficeSessions>,
        mut current: MutexGuard<'_, OfficeSessions>,
        scope: &'a str,
    ) -> Option<Self> {
        current
            .begin_access_change(scope.to_owned())
            .then(|| Self { sessions, scope })
    }
}

impl Drop for AccessPause<'_> {
    fn drop(&mut self) {
        self.sessions.blocking_lock().end_access_change(self.scope);
    }
}

pub(in crate::office_http) fn require_owner(browser: &CurrentStatus) -> Result<(), Problem> {
    if browser.account.identity.role == Role::Owner {
        Ok(())
    } else {
        Err(Problem::new(403, "Only an owner manages human accounts"))
    }
}

fn roster_error(error: StoreError) -> Problem {
    if error.is_uncertain() {
        Problem::new(
            503,
            "Office account publication is unconfirmed; refresh the roster before trying again",
        )
    } else {
        Problem::new(503, "The Office roster is unavailable")
    }
}

fn invite_refusal(receipt: administration::Invitation) -> Problem {
    match receipt {
        administration::Invitation::UsernameTaken => {
            Problem::new(409, "That login username is already in use")
        }
        administration::Invitation::InvalidUsername => Problem::new(
            400,
            "Usernames are 2-32 of a-z 0-9 _ - and start alphanumeric",
        ),
        administration::Invitation::PolicyRequired => {
            Problem::new(409, "Enable enforced owner sign-in before adding people")
        }
        administration::Invitation::Roster(receipt) => roster_refusal(receipt),
        administration::Invitation::Created { .. } => Problem::UNAVAILABLE,
    }
}

fn saved(receipt: roster::Receipt) -> Result<(), Problem> {
    if receipt == roster::Receipt::Saved {
        Ok(())
    } else {
        Err(roster_refusal(receipt))
    }
}

fn roster_refusal(receipt: roster::Receipt) -> Problem {
    match receipt {
        roster::Receipt::Missing => Problem::new(404, "No such person"),
        roster::Receipt::Full => {
            Problem::new(409, "This office has reached its human-account limit")
        }
        roster::Receipt::Duplicate => Problem::new(409, "This Office account already exists"),
        roster::Receipt::Refused => Problem::new(403, "Office roster access changed"),
        roster::Receipt::Invalid => Problem::new(400, "Invalid account or message fields"),
        _ => Problem::UNAVAILABLE,
    }
}
