use super::{Choice, Preference, Snapshot, invalid};
use crate::{
    error::{Result, finalized},
    private_document::{Document, Snapshot as Stamp},
    private_fs::{Directory, owned_stamp},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::BTreeMap, path::Path, time::Duration};

const LEASES: Document<'static> = document("employee-alert-modes.json");
const PREFERENCES: Document<'static> = document("employee-alert-preferences.json");

const fn document(name: &'static str) -> Document<'static> {
    Document {
        name,
        lock: ".employee-alert.lock",
        temporary: ".employee-alert-",
        bound: 4 * 1024 * 1024,
        stamp: owned_stamp,
    }
}

#[derive(Deserialize, Serialize)]
struct Preferences<T> {
    schema: u8,
    employees: T,
}

pub(super) fn load(root: &Path) -> Result<Snapshot> {
    let dir = Directory::open(root)?;
    let result = (|| parse(&LEASES.load(&dir)?, &PREFERENCES.load(&dir)?))();
    finalized(finalized(result, dir.check()), dir.close())
}

fn parse(leases: &Stamp, preferences: &Stamp) -> Result<Snapshot> {
    let preferences = parse_if_present::<Preferences<BTreeMap<String, Preference>>>(preferences)?;
    let preferences = match preferences {
        Some(Preferences {
            schema: 1,
            employees,
        }) => employees,
        None => BTreeMap::new(),
        Some(_) => return Err(invalid()),
    };
    Ok(Snapshot {
        leases: parse_if_present(leases)?.unwrap_or_default(),
        preferences,
    })
}

fn parse_if_present<T: DeserializeOwned>(document: &Stamp) -> Result<Option<T>> {
    document
        .existing()
        .map(|wire| serde_json::from_slice(wire).map_err(|_| invalid()))
        .transpose()
}

pub(super) fn change(
    root: &Path,
    id: &str,
    now: f64,
    choice: Choice,
    current: impl FnOnce() -> bool,
) -> Result<Snapshot> {
    let dir = Directory::open(root)?;
    LEASES.transact(dir, Duration::from_millis(250), |dir, lock, attempted| {
        let leases = LEASES.load(dir)?;
        let preferences = PREFERENCES.load(dir)?;
        let mut data = parse(&leases, &preferences)?;
        data.change(id, now, choice);
        let confirm = || if current() { Ok(()) } else { Err(invalid()) };
        match choice {
            Choice::Timed { .. } => {
                LEASES.publish_checked(
                    dir,
                    lock,
                    &leases,
                    &encode(&data.leases)?,
                    attempted,
                    confirm,
                )?;
            }
            Choice::Lasting(_) => {
                let wire = encode(&Preferences {
                    schema: 1,
                    employees: &data.preferences,
                })?;
                PREFERENCES.publish_checked(dir, lock, &preferences, &wire, attempted, confirm)?;
                if data.leases.remove(id).is_some() {
                    // The preference has already superseded the lease, even if cleanup fails.
                    let _ = encode(&data.leases)
                        .and_then(|wire| LEASES.replace(dir, lock, &leases, &wire, attempted));
                }
            }
        }
        Ok(data)
    })
}

fn encode(data: &impl Serialize) -> Result<Vec<u8>> {
    let mut wire = serde_json::to_vec(data).map_err(|_| invalid())?;
    wire.push(b'\n');
    Ok(wire)
}
