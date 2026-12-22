//! The console's read of when the owner last signed a plan in on the Plans page.
//!
//! The Rust Office runs the sign-ins and records each one that ended signed in. The console's
//! plan fallback asks here, so it holds no sign-in registry of its own.
use napi_derive::napi;
use reverie_store::plan_sign_ins;
use std::path::Path;

/// Milliseconds since the epoch of the last Plans page sign-in of `account` recorded in the
/// data directory `root`. Nothing when there is none or the record cannot be read.
#[napi]
pub fn office_plan_signed_in_at(root: String, account: String) -> Option<f64> {
    plan_sign_ins::signed_in_at(Path::new(&root), &account)
        .ok()
        .flatten()
        .map(|at| at as f64)
}
