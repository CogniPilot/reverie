//! Closed evidence checks for Docker's local terminal viewer.
//! Callers still own the live process read, binding and effect admission.
mod command;
mod filesystem;
mod pane;
mod process;

pub use command::Command;
pub use filesystem::{Manifest, socket_stamp};
pub use pane::{ClientServer, Issue, Pane, Witness};
pub use process::{Identity, Observation, ViewerKind};

fn decimal(value: &str) -> Option<u64> {
    if value.is_empty()
        || (value.starts_with('0') && value.len() > 1)
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}
