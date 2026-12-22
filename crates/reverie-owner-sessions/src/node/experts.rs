//! Node transport for the console's hiring code over the Rust `experts.json` store.
//!
//! The console keeps no copy of the file. Each read is the checked state now on disk, and each
//! change replaces exactly the state the console read, under the lock the Office writes under.
use napi_derive::napi;
use reverie_store::{
    cli_registry,
    experts::{self, Error},
};
use std::path::{Path, PathBuf};

/// A failure in the console's words. `uncertain` means the write may have reached the disk.
#[napi(object)]
pub struct OfficeExpertsProblem {
    pub status: u32,
    pub message: String,
    pub uncertain: bool,
}

impl From<Error> for OfficeExpertsProblem {
    fn from(error: Error) -> Self {
        if let Some(refusal) = error.refusal() {
            return Self {
                status: refusal.status.into(),
                message: refusal.message,
                uncertain: false,
            };
        }
        let uncertain = matches!(&error, Error::Store(store) if store.is_uncertain());
        Self {
            status: 503,
            message: if uncertain {
                experts::UNCONFIRMED.into()
            } else {
                experts::UNAVAILABLE.into()
            },
            uncertain,
        }
    }
}

#[napi(object)]
pub struct OfficeExpertsRead {
    /// The whole checked state as JSON.
    pub state: Option<String>,
    pub problem: Option<OfficeExpertsProblem>,
}

#[napi(object)]
pub struct OfficeExpertsReplaced {
    /// False with no problem: the state changed since it was read and nothing was written.
    pub replaced: bool,
    pub problem: Option<OfficeExpertsProblem>,
}

fn seed(directory: Option<&String>) -> Option<&Path> {
    directory
        .filter(|directory| !directory.is_empty())
        .map(Path::new)
}

/// The state of `experts.json` in the data directory `root`, seeded when the file is missing.
#[napi]
pub fn office_experts_read(
    root: String,
    seed_directory: Option<String>,
    now: f64,
) -> OfficeExpertsRead {
    match experts::read(Path::new(&root), seed(seed_directory.as_ref()), now) {
        Ok(state) => OfficeExpertsRead {
            state: Some(state.text()),
            problem: None,
        },
        Err(error) => OfficeExpertsRead {
            state: None,
            problem: Some(error.into()),
        },
    }
}

/// Write `next` in place of the state read as `expected`, if that is still the state on disk.
#[napi]
pub fn office_experts_replace(
    root: String,
    seed_directory: Option<String>,
    now: f64,
    expected: String,
    next: String,
) -> OfficeExpertsReplaced {
    let outcome = experts::replace(
        Path::new(&root),
        seed(seed_directory.as_ref()),
        now,
        &expected,
        &next,
    );
    match outcome {
        Ok(replaced) => OfficeExpertsReplaced {
            replaced,
            problem: None,
        },
        Err(error) => OfficeExpertsReplaced {
            replaced: false,
            problem: Some(error.into()),
        },
    }
}

/// Record which custom CLI ids the console's registry accepted in the `clis.json` whose bytes
/// hash to `registry` (absent when there is no file), for the Office's expert mode check.
#[napi]
pub fn office_publish_cli_modes(
    root: String,
    registry: Option<String>,
    custom: Vec<String>,
) -> napi::Result<()> {
    cli_registry::publish_modes(&PathBuf::from(root), registry.as_deref(), &custom)
        .map_err(|error| napi::Error::from_reason(error.to_string()))
}
