use super::{Host, discover, join, profile, resolve};
use crate::node_path::absolute_units;
use reverie_contracts::subscription_profiles_v1::{
    self as v1, JsString, Mutation, MutationOutcome as Outcome, Platform, Profile, Provider,
    Refusal, Request, Response,
};
use reverie_store::subscription_profiles::{self as store, Update, UpdateError};
use std::path::Path;

const MISSING_PROFILE: &[u8] =
    br#"{"success":false,"error":"No such account profile","errorCode":"NOT_FOUND"}"#;

pub fn change_profile(json: &[u8]) -> Result<Response, Refusal> {
    let input = v1::decode_mutation(json)?;
    apply_profile_change(&input.request, input.mutation)
}

pub fn apply_profile_change(request: &Request, mutation: Mutation) -> Result<Response, Refusal> {
    write_profile(request, mutation, |_, outcome| {
        v1::mutation_response(outcome)
    })
}

pub fn rename_installed_profile(
    request: &Request,
    id: JsString,
    label: JsString,
    administrator: &str,
    now: u64,
) -> Result<Response, Refusal> {
    write_profile(
        request,
        Mutation::Rename { id, label },
        |root, outcome| match outcome {
            Outcome::Changed {
                profile,
                from: Some(from),
            } => {
                let _ = store::audit_rename(root, now, administrator, &profile, &from);
                v1::mutation_response(Outcome::Changed {
                    profile,
                    from: None,
                })
            }
            Outcome::Missing => Response {
                status: 404,
                body: MISSING_PROFILE.to_vec(),
            },
            outcome => v1::mutation_response(outcome),
        },
    )
}

fn write_profile(
    request: &Request,
    mutation: Mutation,
    finish: impl FnOnce(&Path, Outcome) -> Response,
) -> Result<Response, Refusal> {
    if Platform::from_node(&request.platform) != Platform::Posix {
        return Err(Refusal::Platform);
    }
    let root = resolve(&request.cwd, &request.data_dir);
    let root = Path::new(&root);
    let result = store::update(root, |maybe| {
        let mut profiles = maybe.unwrap_or_else(|| discover(request, &Host { cwd: &request.cwd }));
        let outcome = apply(&mut profiles, request, mutation);
        if matches!(outcome, Outcome::Changed { .. }) {
            Update::Write(profiles, outcome)
        } else {
            Update::Keep(outcome)
        }
    });
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(UpdateError::InvalidFile) => return Ok(v1::invalid_file()),
        Err(UpdateError::Store(error)) if error.is_uncertain() => Outcome::Unconfirmed,
        Err(UpdateError::Store(_)) => Outcome::StoreUnavailable,
    };
    Ok(finish(root, outcome))
}

fn apply(profiles: &mut Vec<Profile>, request: &Request, mutation: Mutation) -> Outcome {
    match mutation {
        Mutation::Add {
            provider,
            label,
            config_dir,
        } => add(profiles, request, provider, label, config_dir),
        Mutation::Rename { id, label } => rename(profiles, &id, label),
        Mutation::Remove { id } => {
            find(profiles, &id).map_or(Outcome::Missing, |index| Outcome::Changed {
                profile: profiles.remove(index),
                from: None,
            })
        }
    }
}

fn find(profiles: &[Profile], id: &JsString) -> Option<usize> {
    profiles.iter().position(|profile| &profile.id == id)
}

fn add(
    profiles: &mut Vec<Profile>,
    request: &Request,
    provider: Provider,
    label: JsString,
    config_dir: Option<JsString>,
) -> Outcome {
    if profiles.len() >= v1::MAX_PROFILES {
        return Outcome::Limit;
    }
    let Some(id) = unused_id(profiles, provider) else {
        return Outcome::StoreUnavailable;
    };
    let directory = join(&[&request.data_dir, "accounts", &id]);
    let mut candidate = profile(
        &id,
        "",
        provider,
        &directory,
        &join(&[&directory, "opencode-data"]),
    );
    candidate.label = label;
    if let Some(config_dir) = config_dir {
        if config_dir.units().len() > 4096 {
            return Outcome::InvalidProfile;
        }
        candidate.config_dir = config_dir;
    }
    let Some(candidate) = candidate.checked(Platform::Posix) else {
        return Outcome::InvalidProfile;
    };
    if duplicate_label(profiles.iter(), &candidate.label) {
        return Outcome::DuplicateLabel;
    }
    let path = absolute_units(candidate.config_dir.units());
    if profiles
        .iter()
        .any(|other| other.provider == provider && absolute_units(other.config_dir.units()) == path)
    {
        return Outcome::DuplicateDirectory;
    }
    profiles.push(candidate.clone());
    Outcome::Changed {
        profile: candidate,
        from: None,
    }
}

fn unused_id(profiles: &[Profile], provider: Provider) -> Option<String> {
    for _ in 0..8 {
        let mut bytes = [0; 4];
        getrandom::getrandom(&mut bytes).ok()?;
        let id = format!("{}-{:08x}", provider.as_str(), u32::from_be_bytes(bytes));
        if find(profiles, &JsString::from(id.as_str())).is_none() {
            return Some(id);
        }
    }
    None
}

fn rename(profiles: &mut [Profile], id: &JsString, label: JsString) -> Outcome {
    let Some(index) = find(profiles, id) else {
        return Outcome::Missing;
    };
    let mut candidate = profiles[index].clone();
    candidate.label = label;
    let Some(candidate) = candidate.checked(Platform::Posix) else {
        return Outcome::InvalidProfile;
    };
    if duplicate_label(
        profiles.iter().filter(|other| &other.id != id),
        &candidate.label,
    ) {
        return Outcome::DuplicateLabel;
    }
    let from = std::mem::replace(&mut profiles[index], candidate.clone()).label;
    Outcome::Changed {
        profile: candidate,
        from: Some(from),
    }
}

fn duplicate_label<'a>(mut profiles: impl Iterator<Item = &'a Profile>, label: &JsString) -> bool {
    let key = lower(label);
    profiles.any(|other| lower(&other.label) == key)
}

// JavaScript preserves an unpaired surrogate when folding a label. Lowercase
// whole scalar runs so contextual mappings such as Greek final sigma survive.
fn lower(label: &JsString) -> Vec<u16> {
    let mut lowered = Vec::new();
    let mut run = String::new();
    for unit in char::decode_utf16(label.units().iter().copied()) {
        match unit {
            Ok(scalar) => run.push(scalar),
            Err(unpaired) => {
                lowered.extend(run.to_lowercase().encode_utf16());
                run.clear();
                lowered.push(unpaired.unpaired_surrogate());
            }
        }
    }
    lowered.extend(run.to_lowercase().encode_utf16());
    lowered
}
