//! Node transport for the local shell and encoded tmux source. Launching a pane is a tmux effect
//! of the terminal owner behind the front.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::tmux_source;
use reverie_host::local_shell;

#[napi]
pub fn office_resolve_local_shell(configured: Option<String>) -> String {
    local_shell::resolve(configured.as_deref())
}

#[napi]
pub fn office_shell_login_args(shell: String) -> Vec<&'static str> {
    local_shell::login_args(&shell).to_vec()
}

#[napi]
pub fn office_tmux_source(commands: Vec<Vec<Utf16String>>) -> napi::Result<String> {
    let commands: Result<Vec<Vec<String>>, _> = commands
        .iter()
        .map(|args| args.iter().map(|arg| String::from_utf16(arg)).collect())
        .collect();
    let commands = commands.map_err(|_| napi::Error::from_reason(tmux_source::INVALID_ARGUMENT))?;
    tmux_source::encode(&commands).map_err(napi::Error::from_reason)
}
