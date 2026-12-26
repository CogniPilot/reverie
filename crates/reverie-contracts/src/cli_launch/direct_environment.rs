use super::{
    CliEnvironment, InvalidLaunch, document,
    preferences::{encode, set_text},
};
use crate::js_json::Object;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DirectEnvironment {
    Claude {
        session_id: String,
        hook_secret_file: String,
        path: String,
        cli: CliEnvironment,
    },
    Shell {
        session_id: String,
        hook_secret_file: String,
    },
    MuxAttach {
        truecolor: bool,
    },
}

pub fn render_direct_environment(
    inherited: &str,
    launch: DirectEnvironment,
) -> Result<String, InvalidLaunch> {
    let mut env = document(inherited)?;
    set_text(&mut env, "LANG", "C.UTF-8");
    set_text(&mut env, "LC_ALL", "C.UTF-8");
    match launch {
        DirectEnvironment::Claude {
            session_id,
            hook_secret_file,
            path,
            cli,
        } => {
            for (name, value) in cli.edits(&session_id, None)? {
                if let Some(value) = value {
                    set_text(&mut env, &name, &value);
                } else {
                    env.remove_named(&name);
                }
            }
            set_text(&mut env, "PATH", &path);
            set_identity(&mut env, &session_id, &hook_secret_file);
        }
        DirectEnvironment::Shell {
            session_id,
            hook_secret_file,
        } => {
            set_identity(&mut env, &session_id, &hook_secret_file);
        }
        DirectEnvironment::MuxAttach { truecolor } => {
            set_text(&mut env, "TERM", "xterm-256color");
            for key in ["TMUX", "TMUX_PANE", "CLAUDECODE"] {
                env.remove_named(key);
            }
            if truecolor {
                set_text(&mut env, "COLORTERM", "truecolor");
            } else {
                env.remove_named("COLORTERM");
            }
        }
    }
    Ok(encode(env))
}

fn set_identity(env: &mut Object, session_id: &str, hook_secret_file: &str) {
    set_text(env, "TERM", "xterm-256color");
    set_text(env, "REVERIE_MUX", "1");
    set_text(env, "REVERIE_SESSION_ID", session_id);
    set_text(env, "REVERIE_HOOK_SECRET_FILE", hook_secret_file);
}

#[cfg(test)]
mod tests;
