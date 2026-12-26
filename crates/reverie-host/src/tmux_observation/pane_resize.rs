use super::{DIAGNOSTIC_BYTES, RegisteredPane, run_command};
pub use crate::tmux_client::IssuedCommand as IssuedResize;
use crate::tmux_client::{GUARD_REFUSAL, guarded, issue};
use reverie_core::session_terminal::sizing::Dimensions;

const DIMENSIONS: &str = "#{pane_width} #{pane_height}";

pub async fn pane_dimensions(socket: &str, pane: &RegisteredPane) -> Option<Dimensions> {
    let output = checked(socket, pane, &format!("display-message -p '{DIMENSIONS}'")).await?;
    parse_dimensions(output.strip_suffix('\n')?)
}

pub(super) fn parse_dimensions(value: &str) -> Option<Dimensions> {
    let (cols, rows) = value.split_once(' ')?;
    let cols = cols.parse().ok()?;
    let rows = rows.parse().ok()?;
    (cols > 0 && rows > 0).then_some(Dimensions { cols, rows })
}

/// Resolve and compare the original window and pane inside the server's own command queue.
pub fn start_resize(socket: &str, pane: &RegisteredPane, size: Dimensions) -> Option<IssuedResize> {
    if !valid(size) {
        return None;
    }
    let (name, window, condition) = pane.guard()?;
    let action = resize_command(window, size) + " ; display-message -p pane-applied";
    let command = guarded(socket, &format!("={name}:"), &condition, &action)?;
    issue(command, None, true)
}

fn valid(size: Dimensions) -> bool {
    (1..=1000).contains(&size.cols) && (1..=1000).contains(&size.rows)
}

fn resize_command(target: &str, size: Dimensions) -> String {
    format!(
        "resize-window -t {target} -x {} -y {}",
        size.cols, size.rows
    )
}

async fn checked(socket: &str, pane: &RegisteredPane, action: &str) -> Option<String> {
    let (name, _, condition) = pane.guard()?;
    let target = format!("={name}:");
    let command = guarded(socket, &target, &condition, action)?;
    let output = run_command(command, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES)
        .await
        .ok()?;
    (output.status.success() && output.bytes != GUARD_REFUSAL)
        .then(|| String::from_utf8(output.bytes).ok())
        .flatten()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::tmux_observation::{available, registered_live_pane, run, tests::Fixture};

    #[tokio::test]
    async fn guarded_resize_refuses_a_new_process_in_the_same_pane() {
        if !available().await {
            return;
        }
        let fixture = Fixture::new();
        let socket = &fixture.0;
        let name = "reverie-abcd";
        assert!(
            fixture
                .command()
                .args([
                    "new-session",
                    "-d",
                    "-s",
                    name,
                    "-x",
                    "108",
                    "-y",
                    "34",
                    "cat"
                ])
                .status()
                .unwrap()
                .success()
        );
        let initial = Dimensions {
            cols: 108,
            rows: 34,
        };
        let old = live(socket, name).await;
        assert_eq!(pane_dimensions(socket, &old).await, Some(initial));
        assert!(
            fixture
                .command()
                .args(["respawn-pane", "-k", "-t", name, "cat"])
                .status()
                .unwrap()
                .success()
        );
        let changed = Dimensions { cols: 72, rows: 21 };
        assert!(
            !start_resize(socket, &old, changed)
                .unwrap()
                .confirmed()
                .await
        );
        let current = live(socket, name).await;
        assert_eq!(pane_dimensions(socket, &current).await, Some(initial));
        assert!(
            start_resize(socket, &current, changed)
                .unwrap()
                .confirmed()
                .await
        );
        assert_eq!(pane_dimensions(socket, &current).await, Some(changed));
    }

    async fn live(socket: &str, name: &str) -> RegisteredPane {
        let output = run(
            socket,
            &["display-message", "-p", "-t", name, "#{pane_pid}"],
            DIAGNOSTIC_BYTES,
            DIAGNOSTIC_BYTES,
        )
        .await
        .unwrap();
        let pid = std::str::from_utf8(&output.bytes)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        registered_live_pane(socket, name, pid).await.unwrap()
    }
}
