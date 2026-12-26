use napi::{Error, Result};
use napi_derive::napi;
use reverie_contracts::plan_move_recipe;
use reverie_contracts::provider_launch::BLOCKED_ENVIRONMENT_KEYS;

#[napi]
pub fn office_blocked_launch_environment_keys() -> Vec<&'static str> {
    BLOCKED_ENVIRONMENT_KEYS.to_vec()
}

#[napi]
pub fn office_plan_move_recipe(wire: String) -> Result<String> {
    plan_move_recipe::render(&wire).map_err(|error| Error::from_reason(error.reason()))
}
