//! Node transport for the local shell and encoded tmux source. Launching a pane is a tmux effect
//! of the terminal owner behind the front.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::tmux_source;
use reverie_core::docker_pane::DockerPane;
use reverie_host::local_shell;

#[napi(object)]
pub struct OfficeDockerPane {
    pub key: String,
    pub target: String,
    pub environment: String,
    pub record: Vec<String>,
    pub exit_evidence: Vec<Vec<String>>,
}

/// Only new launches receive a fresh marker. A reattachment can present
/// its original session key without replacing an existing pane's receipt.
#[napi]
pub fn office_docker_pane_binding(
    id: String,
    employee: bool,
    previous: Option<String>,
) -> napi::Result<OfficeDockerPane> {
    let key = if let Some(key) = previous {
        key
    } else {
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes)
            .map_err(|_| napi::Error::from_reason("Container launch identity unavailable"))?;
        format!("{:032x}", u128::from_ne_bytes(bytes))
    };
    let pane = DockerPane::checked(&id, employee, &key)
        .ok_or_else(|| napi::Error::from_reason("Invalid container launch identity"))?;
    Ok(OfficeDockerPane {
        key,
        target: pane.target().to_owned(),
        environment: pane.environment(),
        record: pane.record(),
        exit_evidence: pane.exit_evidence(),
    })
}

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
