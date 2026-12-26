//! Public roster and channel discovery for native human Office clients.
use super::{
    Office, Problem, Reply,
    account::roster::{EditCommand, InviteCommand, require_owner},
    read_json, serialize_success,
};
use crate::{
    owner_identity::{self, CurrentStatus, Person, Reader, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use hyper::{Method, Request, body::Incoming};
use reverie_owner_sessions::OfficeSessions;
use reverie_store::{
    chat_database::office_rooms::{self, Room},
    owner_account::office_identity::{Role, administration, primary_profile, roster},
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{collections::HashSet, path::Path};
use tokio::{sync::Mutex, time::timeout};

const ACCOUNTS: &str = "/api/office/accounts";
const UNAVAILABLE: Problem =
    Problem::new(503, "The Office roster or channel catalog is unavailable");
const BAD_GRANTS: Problem = Problem::new(400, "Choose current ordinary channels in this office");

pub(super) enum Route {
    List,
    Rooms,
    Invite,
    Edit(String),
    Profile,
    Reset(String),
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (&Method::GET, ACCOUNTS) => Some(Self::List),
            (&Method::GET, "/api/office/rooms") => Some(Self::Rooms),
            (&Method::POST, ACCOUNTS) => Some(Self::Invite),
            (&Method::PUT, "/api/office/me") => Some(Self::Profile),
            _ => Self::member(method, path.strip_prefix("/api/office/accounts/")?),
        }
    }

    fn member(method: &Method, tail: &str) -> Option<Self> {
        let (id, reset) = match *method {
            Method::PUT => (tail, false),
            Method::POST => (tail.strip_suffix("/reset-password")?, true),
            _ => return None,
        };
        (!id.is_empty() && id.len() <= 100 && !id.contains('/')).then(|| {
            if reset {
                Self::Reset(id.to_owned())
            } else {
                Self::Edit(id.to_owned())
            }
        })
    }

    fn is_read(&self) -> bool {
        matches!(self, Self::List | Self::Rooms)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    username: Box<RawValue>,
    name: Box<RawValue>,
    #[serde(default = "limited")]
    role: Role,
    #[serde(default)]
    rooms: Vec<Box<RawValue>>,
}

const fn limited() -> Role {
    Role::Limited
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    name: Box<RawValue>,
    avatar: Box<RawValue>,
}

#[derive(Serialize)]
pub(super) struct Roster {
    #[serde(rename = "self")]
    who: Person,
    people: Vec<roster::PublicPerson>,
    rooms: Vec<RoomName>,
}

#[derive(Serialize)]
struct RoomName {
    id: String,
    name: Box<RawValue>,
}

#[derive(Serialize)]
pub(super) struct Rooms {
    rooms: Vec<Room>,
}

#[derive(Serialize)]
struct Edited {
    person: roster::PublicPerson,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Invited {
    person: roster::PublicPerson,
    one_time_password: String,
}

impl Office {
    pub(super) async fn people(
        &self,
        route: Route,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let proof = self.site.admit(request.headers())?;
        if !route.is_read() && !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, proof.token, &[]).await?;
        if browser.restricted {
            return Err(Problem::new(403, "Change the one-time password first"));
        }
        if matches!(route, Route::Invite | Route::Edit(_) | Route::Reset(_)) {
            require_owner(&browser)?;
        }
        match route {
            Route::List => {
                serialize_success(roster_view(&self.reader, &self.sessions, browser).await?)
            }
            Route::Rooms => {
                serialize_success(room_view(&self.reader, &self.sessions, browser).await?)
            }
            Route::Invite => self.invite(browser, read_json(request).await?).await,
            Route::Edit(scope) => {
                self.edit(browser, scope, read_json(request).await?, false)
                    .await
            }
            Route::Profile => self.edit_profile(browser, read_json(request).await?).await,
            Route::Reset(scope) => {
                let result = self
                    .run_account(move |auth| auth.reset_person(browser, scope))
                    .await?;
                serialize_success(result)
            }
        }
    }

    async fn invite(&self, browser: CurrentStatus, input: Invite) -> Result<Reply, Problem> {
        let receipt = self
            .run_account(move |auth| {
                let profile = roster::Invitation::new(input.name, input.role, input.rooms);
                auth.invite_person(
                    browser,
                    InviteCommand {
                        input: administration::Invite::new(input.username, profile),
                    },
                )
            })
            .await?;
        serialize_success(Invited {
            person: receipt.person,
            one_time_password: receipt.one_time_password,
        })
    }

    async fn edit_profile(
        &self,
        browser: CurrentStatus,
        profile: Profile,
    ) -> Result<Reply, Problem> {
        let scope = browser.scope.clone();
        self.edit(
            browser,
            scope,
            roster::Patch::profile(profile.name, profile.avatar),
            true,
        )
        .await
    }

    async fn edit(
        &self,
        browser: CurrentStatus,
        scope: String,
        patch: roster::Patch,
        own_profile: bool,
    ) -> Result<Reply, Problem> {
        if patch.is_empty() {
            return Err(Problem::new(400, "Choose a change"));
        }
        if !own_profile && patch.has_avatar() {
            return Err(Problem::new(400, "Invalid account or message fields"));
        }
        let person = self
            .run_account(move |auth| {
                auth.edit_person(
                    browser,
                    EditCommand {
                        scope: scope.clone(),
                        patch,
                        own_profile,
                    },
                )?;
                roster::person(&auth.root, &scope)
                    .map_err(|_| UNAVAILABLE)?
                    .ok_or(UNAVAILABLE)
            })
            .await?;
        serialize_success(Edited { person })
    }
}

pub(super) async fn roster_view(
    reader: &Reader,
    sessions: &Mutex<OfficeSessions>,
    browser: CurrentStatus,
) -> Result<Roster, Problem> {
    require_owner(&browser)?;
    let scope = browser.scope.clone();
    let (people, rooms, profile) = reader
        .read_from(move |root| {
            Ok((
                roster::list_for_owner(root, &scope).map_err(|_| ())?,
                office_rooms::list(root).map_err(|_| ())?,
                if scope == "owner" {
                    primary_profile(root).unwrap_or_default()
                } else {
                    Default::default()
                },
            ))
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
    check_roster_ticket(sessions, &browser).await?;
    let people = people.ok_or(Problem::new(403, "Only an owner manages human accounts"))?;
    Ok(Roster {
        who: Person::project(&browser.scope, browser.account.identity, profile),
        people,
        rooms: rooms
            .into_iter()
            .map(|room| RoomName {
                id: room.id,
                name: room.name,
            })
            .collect(),
    })
}

pub(super) async fn room_view(
    reader: &Reader,
    sessions: &Mutex<OfficeSessions>,
    browser: CurrentStatus,
) -> Result<Rooms, Problem> {
    let scope = browser.scope.clone();
    let rooms = reader
        .read_from(move |root| {
            let rooms = match roster::room_access(root, &scope).map_err(|_| ())? {
                Some(roster::RoomAccess::All) if scope == "owner" => {
                    office_rooms::list_for_primary_owner(root)
                }
                Some(roster::RoomAccess::All) => office_rooms::list(root),
                Some(roster::RoomAccess::Granted(ids)) => office_rooms::selected(root, &ids),
                None => return Ok(None),
            };
            rooms.map(Some).map_err(|_| ())
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
    check_roster_ticket(sessions, &browser).await?;
    Ok(Rooms {
        rooms: rooms.ok_or(Problem::new(401, "Sign in first"))?,
    })
}

async fn check_roster_ticket(
    sessions: &Mutex<OfficeSessions>,
    browser: &CurrentStatus,
) -> Result<(), Problem> {
    let sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
        .await
        .map_err(|_| UNAVAILABLE)?;
    if sessions.browser_is_live(&browser.ticket, now_ms()) {
        Ok(())
    } else {
        Err(Problem::new(401, "Sign in first"))
    }
}

pub(super) fn validate_grants(root: &Path, grants: &[Box<RawValue>]) -> Result<(), Problem> {
    if grants.is_empty() {
        return Ok(());
    }
    if grants.len() > 50 {
        return Err(BAD_GRANTS);
    }
    let mut ids = HashSet::with_capacity(grants.len());
    for grant in grants {
        let id: String = serde_json::from_str(grant.get()).map_err(|_| BAD_GRANTS)?;
        if !(1..=100).contains(&id.encode_utf16().count()) || !ids.insert(id) {
            return Err(BAD_GRANTS);
        }
    }
    if office_rooms::all_current(root, &ids).map_err(|_| UNAVAILABLE)? {
        Ok(())
    } else {
        Err(BAD_GRANTS)
    }
}
