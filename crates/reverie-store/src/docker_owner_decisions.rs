//! The owner's durable decisions about one Docker box's shared resources: the ceiling on the CPU
//! time every employee laptop uses together, and the CPUs kept free of every laptop.
//!
//! Each decision is one line of a private append-only file beside the company store, in the
//! console's file names and line format, appended under the console's lock: the newest line for
//! this box is the current decision. A decision is data. It grants no kernel write, launch or
//! resource credit by itself: the pool's fixed writer applies a ceiling and a fresh native
//! observation reports what is enforced, both behind [`PoolCpu`]. Refusals carry the console's
//! codes.
mod company;
mod cpu_ceiling;
mod cpu_reservation;
mod journal;
#[cfg(test)]
mod tests;
mod wire;

pub use company::PoolPolicy;
pub use cpu_ceiling::{
    CeilingInput, PoolCpu, PoolCpuCeiling, PoolCpuObservation, PoolCpuWrite, Reconciled,
    Unconnected,
};
pub use cpu_reservation::{
    CpuReservation, HOST_CPU_ROOT, InForce, ReservationInput, read_host_cpu_topology,
};

/// Why a request ended without its answer, in the console's four kinds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Failure {
    /// A refusal with a stable code: HTTP 409 with that code.
    Refused(String),
    /// Input or a stored record the schema refuses: HTTP 400, `<PREFIX>_INVALID_INPUT`.
    Invalid,
    /// The caller's standing ended: HTTP 403, `<PREFIX>_REFUSED`.
    Forbidden,
    /// Anything else, such as an unreadable store, a lock that stayed busy or a write that could
    /// not be confirmed: HTTP 409, `<PREFIX>_UNCONFIRMED`.
    Unconfirmed,
}

impl Failure {
    pub(crate) fn code(code: &str) -> Self {
        Self::Refused(code.to_owned())
    }
}

/// A check that the caller's standing still holds, asked again around every step.
pub type Standing<'a> = &'a dyn Fn() -> Result<(), Failure>;

/// The box-wide scope every decision names.
const SCOPE: &str = "all-employees";

fn box_identity(box_id: &str) -> bool {
    box_id.len() == 64
        && box_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
