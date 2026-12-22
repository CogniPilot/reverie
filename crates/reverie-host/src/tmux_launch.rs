//! Start an admitted local tmux pane effect with an opaque provider program.
use crate::tmux_client::{IssuedCommand, command, escape_tmux_separator, issue};
use reverie_contracts::tmux_source;
use reverie_core::terminal_reconcile::local_name_fragment;
use std::collections::HashMap;

pub struct PaneLaunch {
    pub program: String,
    pub only_if_dead: bool,
    pub boxed: bool,
    pub environment: HashMap<String, String>,
}

/// Start the child before the caller yields its live launch admission.
pub fn start(socket: &str, name: &str, launch: PaneLaunch) -> Option<IssuedCommand> {
    local_name_fragment(name)?;
    let mut client = command(socket)?;
    client.env_clear().envs(&launch.environment);
    let (only_if_dead, boxed) = (launch.only_if_dead, launch.boxed);
    let target = format!("={name}:");
    let args = arguments(&target, launch.program, only_if_dead, boxed)?;
    let input = if boxed {
        client.args(["source-file", "-"]);
        Some(tmux_source::encode(&[args]).ok()?)
    } else {
        client.args(args.into_iter().map(escape_tmux_separator));
        None
    };
    issue(client, input, false)
}

fn arguments(
    target: &str,
    program: String,
    only_if_dead: bool,
    boxed: bool,
) -> Option<Vec<String>> {
    if program.contains('\0') {
        return None;
    }
    let mut args = vec!["respawn-pane".to_owned()];
    if !only_if_dead {
        args.push("-k".into());
    }
    // The pane program changes into the workspace after starting. Mounts in
    // transition can make a workspace unsuitable as the tmux launch directory.
    args.extend(
        [
            "-c",
            "/tmp",
            "-t",
            target,
            if boxed { "/bin/bash" } else { "bash" },
            "-c",
        ]
        .map(str::to_owned),
    );
    args.push(program);
    Some(args)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::tmux_observation::{available, tests::Fixture};
    use std::time::Duration;
    use std::{fs, path::Path};

    const NAME: &str = "reverie-abcd";
    const OUTPUT: &str = "literal $PATH `tick` $(sub) ; 語";

    #[tokio::test]
    async fn launch_keeps_the_provider_program_opaque_and_respects_dead_only() {
        if !available().await {
            return;
        }
        for boxed in [false, true]
            .into_iter()
            .filter(|boxed| !boxed || Path::new("/bin/bash").is_file())
        {
            let fixture = Fixture::new();
            assert!(
                fixture
                    .command()
                    .args(["new-session", "-d", "-s", NAME, "cat"])
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                fixture
                    .command()
                    .args(["set-option", "-t", NAME, "remain-on-exit", "on"])
                    .status()
                    .unwrap()
                    .success()
            );
            let output = std::env::temp_dir().join(format!("{}.output", fixture.0));
            let quoted_path = output.to_str().unwrap().replace('\'', "'\\''");
            let program = format!("printf '%s\\n' '{OUTPUT}' > '{quoted_path}';");
            assert!(
                !start(&fixture.0, NAME, launch(&program, true, boxed))
                    .unwrap()
                    .confirmed()
                    .await
            );
            assert!(!output.exists());
            assert!(
                start(&fixture.0, NAME, launch(&program, false, boxed))
                    .unwrap()
                    .confirmed()
                    .await
            );
            wait_for_output(&output).await;
        }
    }

    fn launch(program: &str, only_if_dead: bool, boxed: bool) -> PaneLaunch {
        PaneLaunch {
            program: program.into(),
            only_if_dead,
            boxed,
            environment: std::env::vars().collect(),
        }
    }

    async fn wait_for_output(path: &Path) {
        let expected = format!("{OUTPUT}\n");
        let result =
            tokio::time::timeout(Duration::from_secs(3), await_content(path, &expected)).await;
        let observed = fs::read_to_string(path);
        let _ = fs::remove_file(path);
        assert!(
            result.is_ok(),
            "Expected pane output, observed {observed:?}"
        );
    }

    async fn await_content(path: &Path, expected: &str) {
        while fs::read_to_string(path).as_deref().ok() != Some(expected) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
