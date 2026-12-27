//! Observe and stop local Claude subagents without directing signals at recycled PIDs.

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::{SubagentProcess, scan};

#[cfg(not(target_os = "linux"))]
mod unsupported {
    pub enum SubagentProcess {}

    impl SubagentProcess {
        pub fn pid(&self) -> u32 {
            match *self {}
        }

        pub fn matches(&self, _session: &str) -> bool {
            match *self {}
        }

        pub fn confirm_exit(&self) -> bool {
            match *self {}
        }

        pub fn terminate(&self, _session: &str) -> bool {
            match *self {}
        }
    }

    pub fn scan(_sessions: &[String]) -> Vec<SubagentProcess> {
        Vec::new()
    }
}

#[cfg(not(target_os = "linux"))]
pub use unsupported::{SubagentProcess, scan};
