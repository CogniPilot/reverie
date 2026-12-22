//! Posting permission follows the installed role and channel override order.
use super::{Caller, Error};
use crate::{
    private_document::{Document, Snapshot},
    private_fs::{Directory, private_stamp},
};
use serde::Deserialize;
use std::{io, path::Path};

const ROLES: Document<'static> = Document {
    name: "roles.json",
    lock: ".roles.lock",
    temporary: ".roles-",
    bound: 4 * 1024 * 1024,
    stamp: private_stamp,
};
const POST: &str = "messages.post";

#[derive(Deserialize)]
struct State {
    version: u8,
    roles: Vec<Role>,
    assignments: Vec<Assignment>,
}

#[derive(Deserialize)]
struct Role {
    id: String,
    rank: f64,
    permissions: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Assignment {
    employee_id: String,
    role_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Override {
    target: Target,
    allow: Vec<String>,
    deny: Vec<String>,
    set_by_rank: Option<f64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
enum Target {
    Role(String),
    Member(String),
}

pub(super) struct Roles {
    observed: Snapshot,
    state: Option<State>,
}

impl Roles {
    pub(super) fn read(root: &Path) -> Result<Self, Error> {
        let directory = Directory::open_owner_writable(root).map_err(io::Error::other)?;
        let observed = ROLES.read_from(directory).map_err(io::Error::other)?;
        let state: Option<State> = observed
            .existing()
            .map(serde_json::from_slice)
            .transpose()?;
        if state.as_ref().is_some_and(|state| state.version != 1) {
            return Err(Error::Refused("Unsupported chat role state".into()));
        }
        Ok(Self { observed, state })
    }

    pub(super) fn current(&self, root: &Path) -> Result<bool, Error> {
        let directory = Directory::open_owner_writable(root).map_err(io::Error::other)?;
        let stamp = directory.stamp(ROLES.name).map_err(io::Error::other)?;
        directory.close().map_err(io::Error::other)?;
        Ok(stamp.as_ref() == self.observed.stamp())
    }

    pub(super) fn plans_view_all(&self, employee: &str) -> bool {
        let Some((role, _)) = self.assigned(employee) else {
            return false;
        };
        match role {
            "admin" | "lead" => true,
            "moderator" | "member" => false,
            _ => self
                .state
                .as_ref()
                .and_then(|state| {
                    state
                        .roles
                        .iter()
                        .find(|entry| entry.id == role && entry.rank < 100.0)
                })
                .and_then(|entry| entry.permissions.as_ref()?.as_array())
                .is_some_and(|grants| {
                    grants
                        .iter()
                        .any(|permission| permission == "plans.view_all")
                }),
        }
    }

    pub(super) fn allows(&self, caller: &Caller, lead: bool, overrides: &[Override]) -> bool {
        let mut role_ids = vec!["member"];
        let mut rank: f64 = 0.;
        if lead {
            role_ids.push("lead");
            rank = 40.;
        }
        if let Some((id, assigned_rank)) = self.assigned(caller.employee()) {
            role_ids.push(id);
            rank = rank.max(assigned_rank);
        }
        let binds = |entry: &&Override| rank < entry.set_by_rank.unwrap_or(100.);
        let by_role = overrides.iter().filter(binds).filter(
            |entry| matches!(&entry.target, Target::Role(id) if role_ids.contains(&id.as_str())),
        );
        let by_member = overrides
            .iter()
            .filter(binds)
            .filter(|entry| matches!(&entry.target, Target::Member(id) if id == caller.session()));
        by_role.chain(by_member).fold(true, |allowed, entry| {
            entry.allow.iter().any(|permission| permission == POST)
                || (allowed && !entry.deny.iter().any(|permission| permission == POST))
        })
    }

    fn assigned(&self, employee: &str) -> Option<(&str, f64)> {
        let state = self.state.as_ref()?;
        let id = state
            .assignments
            .iter()
            .find(|entry| entry.employee_id == employee)?
            .role_id
            .as_str();
        let rank = match id {
            "admin" => 80.,
            "moderator" => 60.,
            "lead" => 40.,
            "member" => 0.,
            "owner" | "" => return None,
            custom => {
                state
                    .roles
                    .iter()
                    .find(|entry| entry.id == custom && entry.rank < 100.)?
                    .rank
            }
        };
        Some((id, rank))
    }
}
