//! Rust-owned listeners, browser-session state and child-process supervision.
pub mod budget;
#[cfg(unix)]
pub mod channel;
#[cfg(unix)]
mod network;
#[cfg(target_os = "linux")]
pub mod office_http;
pub mod outbox;
#[cfg(target_os = "linux")]
mod owner_identity;
#[cfg(unix)]
mod owner_sessions;
#[cfg(target_os = "linux")]
mod owner_stream_probe;
#[cfg(unix)]
mod owner_streams;
#[cfg(unix)]
pub mod process;
#[cfg(unix)]
pub mod session;
#[cfg(unix)]
pub mod supervisor;
#[cfg(target_os = "linux")]
mod terminal_lane;
#[cfg(unix)]
pub mod tls;

pub const MAX_CONNECTIONS: usize = 4096;
pub const DIRECTION_BYTES: usize = 32 << 20;
pub const CONTROL_BYTES: usize = 1 << 20;
