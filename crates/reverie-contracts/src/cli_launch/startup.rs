//! Compose the tmux startup program around a rendered provider command.
use super::{InvalidLaunch, token};
use crate::js_json;
use serde::Deserialize;

// Preserve the soft-limit fallback for a pane inherited from macOS launchd.
const NOFILE: &str =
    "ulimit -Sn 2147483646 2>/dev/null || ulimit -n 2147483646 2>/dev/null || true";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliEnvironment {
    unset: Vec<String>,
    exports: Vec<Export>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    name: String,
    value: ExportValue,
    // Existing environment projection consumes unconditional declarations. Preserve
    // the registry's accepted condition field without reinterpreting old entries.
    #[serde(rename = "when")]
    _condition: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ExportValue {
    Literal(String),
    Engine { engine: EngineValue },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum EngineValue {
    SessionId,
    SessionName,
    MuxName,
    EffortLevel,
    EffortSettingsJson,
    ReveriePrefixedSessionId,
    LauncherDefaultTarget,
}

impl ExportValue {
    fn resolve(self, session: &str, mux: Option<&str>) -> Option<String> {
        match self {
            Self::Literal(value) => Some(value),
            Self::Engine { engine } => match engine {
                EngineValue::SessionId => Some(session.to_owned()),
                EngineValue::MuxName => mux.map(str::to_owned),
                EngineValue::ReveriePrefixedSessionId => Some(format!("reverie_{session}")),
                EngineValue::SessionName
                | EngineValue::EffortLevel
                | EngineValue::EffortSettingsJson
                | EngineValue::LauncherDefaultTarget => None,
            },
        }
    }
}

impl CliEnvironment {
    /// Ordered registry edits shared by a mux pane and the direct provider PTY.
    pub fn edits(
        self,
        session: &str,
        mux: Option<&str>,
    ) -> Result<Vec<(String, Option<String>)>, InvalidLaunch> {
        let mut edits = Vec::with_capacity(self.unset.len() + self.exports.len());
        for name in self.unset {
            validate_env_name(&name)?;
            edits.push((name, None));
        }
        for export in self.exports {
            validate_env_name(&export.name)?;
            if let Some(value) = export.value.resolve(session, mux) {
                edits.push((export.name, Some(value)));
            }
        }
        Ok(edits)
    }
}

fn validate_env_name(name: &str) -> Result<(), InvalidLaunch> {
    let mut bytes = name.bytes();
    let first = bytes.next().ok_or(InvalidLaunch)?;
    if name.len() <= 64
        && (first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
    {
        Ok(())
    } else {
        Err(InvalidLaunch)
    }
}

/// Values for a local pane. Only the path of the hook secret is part of this program.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalMuxStartup {
    session_id: String,
    mux_name: String,
    cli_dir: Option<String>,
    api_url: Option<String>,
    worker_socket: bool,
    hook_secret_file: String,
    cli: CliEnvironment,
}

/// Compose the command for a local pane or the CLI leg later wrapped for Docker.
pub fn render_mux_startup(
    command: &[u16],
    nice: Option<f64>,
    local: Option<LocalMuxStartup>,
) -> Result<Vec<u16>, InvalidLaunch> {
    let mut program = text(NOFILE);
    program.extend(" && ".encode_utf16());
    if let Some(local) = local {
        local.write(&mut program)?;
    }
    if let Some(priority) = nice {
        let mut value = String::new();
        if priority.is_nan() {
            value.push_str("NaN");
        } else {
            js_json::number(priority.clamp(-20.0, 19.0), &mut value);
        }
        program.extend(format!("nice -n {value} ").encode_utf16());
    }
    program.extend_from_slice(command);
    Ok(program)
}

/// tmux starts in a stable directory. Local launches enter the workspace
/// inside the shell, against the current mount table.
pub fn render_mux_pane_program(command: &[u16], local_directory: Option<&[u16]>) -> Vec<u16> {
    let Some(directory) = local_directory else {
        return command.to_vec();
    };
    let mut program = text("cd ");
    token::write_single(directory, &mut program);
    program.extend(" && ".encode_utf16());
    program.extend_from_slice(command);
    program
}

impl LocalMuxStartup {
    fn write(self, program: &mut Vec<u16>) -> Result<(), InvalidLaunch> {
        if !self.worker_socket
            && let Some(directory) = self.cli_dir.filter(|path| !path.is_empty())
        {
            program.extend("export PATH=".encode_utf16());
            token::write_single(&text(&directory), program);
            program.extend(":\"$PATH\" && ".encode_utf16());
        }
        program.extend("export LANG=C.UTF-8 && export LC_ALL=C.UTF-8 && ".encode_utf16());
        for (name, value) in self.cli.edits(&self.session_id, Some(&self.mux_name))? {
            match value {
                Some(value) => write_export(program, &name, &value),
                None => program.extend(format!("unset {name} && ").encode_utf16()),
            }
        }
        // Reserved identity comes after registry edits, as it does for the direct PTY.
        write_export(program, "REVERIE_MUX", "1");
        write_export(program, "REVERIE_SESSION_ID", &self.session_id);
        write_export(program, "REVERIE_MUX_NAME", &self.mux_name);
        if !self.worker_socket
            && let Some(url) = self.api_url.filter(|url| !url.is_empty())
        {
            write_export(program, "REVERIE_API_URL", &url);
        }
        program.extend("export REVERIE_HOOK_SECRET_FILE=".encode_utf16());
        token::write_double(&text(&self.hook_secret_file), program);
        program.extend(" && ".encode_utf16());
        Ok(())
    }
}

fn write_export(out: &mut Vec<u16>, key: &str, value: &str) {
    out.extend(format!("export {key}=").encode_utf16());
    token::write_token(&text(value), &[], out);
    out.extend(" && ".encode_utf16());
}

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[cfg(test)]
mod tests;
