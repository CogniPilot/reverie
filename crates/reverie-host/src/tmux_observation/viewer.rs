//! Fixed local tmux operations used to find and attach a viewer.
use super::{DIAGNOSTIC_BYTES, pane_resize::parse_dimensions, run};
use reverie_core::{session_terminal::sizing::Dimensions, terminal_reconcile::local_name_fragment};

pub async fn local_session_exists(socket: &str, name: &str) -> bool {
    let Some(target) = exact_name(name) else {
        return false;
    };
    run(
        socket,
        &["has-session", "-t", &target],
        DIAGNOSTIC_BYTES,
        DIAGNOSTIC_BYTES,
    )
    .await
    .is_ok_and(|output| output.status.success())
}

pub async fn active_pane_pid(socket: &str, name: &str) -> Option<i32> {
    let value = pane_field(socket, name, "#{pane_pid}").await?;
    value.parse().ok().filter(|pid| *pid > 0)
}

pub async fn active_pane_dead(socket: &str, name: &str) -> bool {
    pane_field(socket, name, "#{pane_dead}").await.as_deref() == Some("1")
}

/// Pin the window before attaching so the viewer starts at the existing geometry.
/// One tmux command queue applies the policy and reads back the selected window.
pub async fn prepare_viewer_window(socket: &str, name: &str) -> Option<Dimensions> {
    let target = active_target(name)?;
    let args = [
        "set-window-option",
        "-t",
        &target,
        "window-size",
        "manual",
        ";",
        "display-message",
        "-p",
        "-t",
        &target,
        "#{window_width} #{window_height}",
    ];
    parse_dimensions(&read(socket, &args).await?)
}

/// What `list-clients` reports of each client, separated by `|`: tmux turns a tab into `_` in
/// the C locale. The pane fields say what the client shows: the process of its active pane, and
/// how many windows its session and panes its window hold.
pub const CLIENT_FORMAT: &str = "#{client_pid}|#{client_tty}|#{client_name}|#{session_name}|#{pid}|#{socket_path}|#{pane_pid}|#{session_windows}|#{window_panes}";

/// The most bytes of one client census.
const CENSUS_BYTES: usize = 64 * 1024;

/// The server's process id and socket path as `PID|PATH`.
pub async fn server_socket(socket: &str) -> Option<String> {
    read(socket, &["display-message", "-p", "#{pid}|#{socket_path}"]).await
}

/// Every client of the socket in [`CLIENT_FORMAT`], one per line.
pub async fn clients(socket: &str) -> Option<String> {
    let output = run(
        socket,
        &["list-clients", "-F", CLIENT_FORMAT],
        CENSUS_BYTES,
        DIAGNOSTIC_BYTES,
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.bytes).ok()
}

/// Detach the client on terminal `tty`, a `/dev/pts/N`. Sends no signal (no `-P`) and selects
/// no other client.
pub async fn detach_client(socket: &str, tty: &str) -> bool {
    let Some(number) = tty.strip_prefix("/dev/pts/") else {
        return false;
    };
    if number.is_empty()
        || (number.len() > 1 && number.starts_with('0'))
        || number.len() > 10
        || !number.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    run(
        socket,
        &["detach-client", "-t", tty],
        DIAGNOSTIC_BYTES,
        DIAGNOSTIC_BYTES,
    )
    .await
    .is_ok_and(|output| output.status.success())
}

async fn pane_field(socket: &str, name: &str, field: &str) -> Option<String> {
    let target = active_target(name)?;
    read(socket, &["display-message", "-p", "-t", &target, field]).await
}

fn exact_name(name: &str) -> Option<String> {
    local_name_fragment(name).map(|_| format!("={name}"))
}

fn active_target(name: &str) -> Option<String> {
    exact_name(name).map(|target| target + ":")
}

async fn read(socket: &str, args: &[&str]) -> Option<String> {
    let output = run(socket, args, DIAGNOSTIC_BYTES, DIAGNOSTIC_BYTES)
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.bytes).ok()?;
    Some(text.strip_suffix('\n')?.to_owned())
}

#[cfg(test)]
mod tests;
