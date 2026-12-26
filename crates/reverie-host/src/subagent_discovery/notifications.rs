//! Watch the transcript and metadata files in one discovered subagent directory.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod polling;

#[cfg(target_os = "linux")]
pub use linux::DirectoryWatch;
#[cfg(not(target_os = "linux"))]
pub use polling::DirectoryWatch;

#[derive(Debug)]
pub struct Changes {
    pub files: Vec<String>,
    pub rescan: bool,
}

pub(super) fn source_name(name: &str) -> bool {
    reverie_core::subagent_sources::file_name(&name.encode_utf16().collect::<Vec<_>>()).is_some()
}
