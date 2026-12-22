use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::cli_launch::{merge_stock, render, render_fresh_claude, token_matches};

#[napi]
pub fn office_merge_cli_definition(stock: String, patch: String) -> Result<String> {
    merge_stock(&stock, &patch).map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_cli_launch_arguments(
    definition: String,
    values: String,
    engine: String,
    gates: Vec<Utf16String>,
    fresh_claude_conversation: Option<String>,
) -> Result<Utf16String> {
    let gates = gates.into_iter().map(|gate| gate.to_vec()).collect();
    let result = match fresh_claude_conversation {
        Some(id) => render_fresh_claude(&definition, &values, &engine, gates, &id),
        None => render(&definition, &values, &engine, gates),
    };
    result
        .map(Into::into)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_cli_token_matches(pattern: String, token: Utf16String) -> bool {
    token_matches(&pattern, &token)
}
