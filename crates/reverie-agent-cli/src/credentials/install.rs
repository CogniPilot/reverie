//! `reverie agent credentials install`: one granted credential as two private local files.
use super::{
    Granted, GrantedList, Refused,
    custody::{Anchor, DIRECTORY, Existing, Pair, Root, existing, lock, publish, write_temporary},
    fetch_granted, granted_material, refusal, valid_id, valid_name,
};
use crate::{
    json::{Lookup, Value, compact, object, parse, string},
    ui::{Deps, exit},
};
use zeroize::Zeroizing;

const NOTE: &str = "Repositories are owner-declared. Revocation prevents new retrieval; it cannot recall an installed copy.";

/// Whether record bytes are this install's own record of the grant: the same id and name. The
/// repositories may differ.
fn records_grant(bytes: &[u8], grant: &Granted) -> bool {
    let value = parse(&String::from_utf8_lossy(bytes));
    matches!(value, Some(Value::Object(_)))
        && value.as_ref().field("id").is_text(&grant.id)
        && value.as_ref().field("name").is_text(&grant.name)
}

fn temporary_name(name: &str) -> Result<String, Refused> {
    let mut random = [0_u8; 16];
    getrandom::getrandom(&mut random).map_err(|_| Refused)?;
    let id = uuid::Builder::from_random_bytes(random).into_uuid();
    Ok(format!(".{name}.{}.tmp", id.hyphenated()))
}

/// What one install did, for its receipt.
struct Installed {
    list: GrantedList,
    selected: Granted,
    state: &'static str,
}

/// Once a file may have been given its final name, a failure is an unknown outcome.
#[derive(Default)]
struct Progress {
    publication: bool,
}

fn publish_pair(
    anchor: &Anchor,
    pair: &Pair<'_>,
    exists: [Existing; 2],
    progress: &mut Progress,
) -> Result<(), Refused> {
    let stem = pair.names[1].strip_suffix(".token").ok_or(Refused)?;
    for (index, name) in pair.names.iter().enumerate() {
        if exists[index] == Existing::Same {
            continue;
        }
        let temporary = temporary_name(stem)?;
        write_temporary(anchor.directory(), &temporary, pair.bytes[index])?;
        anchor.check()?;
        progress.publication = true;
        // A stale file is this install's own copy of the grant, checked under the install lock.
        publish(
            anchor.directory(),
            &temporary,
            name,
            exists[index] == Existing::Stale,
        )?;
    }
    anchor.check()?;
    if existing(anchor.directory(), pair)? != [Existing::Same; 2] {
        return Err(Refused);
    }
    Ok(())
}

fn run(
    deps: &mut Deps<'_>,
    reference: &str,
    home: &str,
    root: Root,
    progress: &mut Progress,
) -> Result<Installed, Refused> {
    if !valid_name(reference) && !valid_id(reference) {
        return Err(Refused);
    }
    let list = fetch_granted(deps, None)?;
    let mut matches = list
        .credentials
        .iter()
        .filter(|credential| credential.id == reference || credential.name == reference);
    let (Some(selected), None) = (matches.next().cloned(), matches.next()) else {
        return Err(Refused);
    };
    let anchor = Anchor::open(home, root)?;
    let token_name = format!("{}.token", selected.name);
    let record_name = format!("{}.json", selected.name);
    let _lock = lock(
        anchor.directory(),
        &format!(".{}.install.lock", selected.name),
    )?;
    let material: Zeroizing<Vec<u8>> = granted_material(deps, &list, &selected)?;
    anchor.check()?;
    let record = compact(&selected.binding()) + "\n";
    let pair = Pair {
        names: [&record_name, &token_name],
        bytes: [record.as_bytes(), &material],
        records_grant: &|bytes| records_grant(bytes, &selected),
    };
    let exists = existing(anchor.directory(), &pair)?;
    publish_pair(&anchor, &pair, exists, progress)?;
    let state = if exists == [Existing::Same; 2] {
        "ALREADY_INSTALLED"
    } else if exists.contains(&Existing::Stale) {
        "UPDATED"
    } else {
        "INSTALLED"
    };
    Ok(Installed {
        list,
        selected,
        state,
    })
}

/// Install under `home`. The command never takes a destination; fixtures pass their own.
pub(super) fn install_at(deps: &mut Deps<'_>, reference: &str, home: &str, root: Root) -> u8 {
    let mut progress = Progress::default();
    let Ok(done) = run(deps, reference, home, root, &mut progress) else {
        return refusal(deps, progress.publication);
    };
    if !deps.json {
        deps.io.out(&format!(
            "Installed named credential {} in the private GitHub credential directory.",
            done.selected.name
        ));
        return exit::OK;
    }
    let path = format!(
        "{home}/{}/{}.token",
        DIRECTORY.join("/"),
        done.selected.name
    );
    deps.out_json(&object([
        ("installed", Value::Bool(true)),
        ("state", string(done.state)),
        ("employeeId", Value::String(done.list.employee_id.clone())),
        ("sessionId", string(&done.list.session_id)),
        ("credential", done.selected.binding()),
        ("path", string(&path)),
        ("note", string(NOTE)),
    ]));
    exit::OK
}

/// `reverie agent credentials install <name-or-id>`
pub(crate) fn install(deps: &mut Deps<'_>, reference: &str) -> u8 {
    match deps.env.home() {
        Some(home) => install_at(deps, reference, &home, Root::System),
        None => refusal(deps, false),
    }
}
