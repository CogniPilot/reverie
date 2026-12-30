//! Observe a session's original workspace and the artifacts in it.
mod boot;
mod files;
pub mod preamble;
mod restore;
mod retirement;
pub mod uploads;

pub use boot::session_boot_time;
pub use files::{FileInspection, FileLocations};
pub use restore::RestoreWorkspace;
pub use retirement::RetiredFiles;
use std::{
    fs, io,
    path::{self, Component, Path, PathBuf},
    time::{Duration, Instant},
};

pub const DEBOUNCE_MS: u64 = 200;
const BURST_LIMIT: u8 = 20;
const BURST_WINDOW: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
enum Kind {
    Popup,
    Attachment(&'static str),
}

fn kind(extension: &str) -> Option<Kind> {
    match extension {
        "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" => Some(Kind::Popup),
        "png" => Some(Kind::Attachment("image")),
        "pdf" => Some(Kind::Attachment("pdf")),
        "docx" => Some(Kind::Attachment("document")),
        "pptx" => Some(Kind::Attachment("presentation")),
        _ => None,
    }
}

fn extension(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_ascii_lowercase())
}

/// Chokidar may report relative or absolute names for the same working directory.
fn absolute(path: &Path) -> io::Result<PathBuf> {
    let mut result = PathBuf::new();
    for component in path::absolute(path)?.components() {
        match component {
            Component::ParentDir if result.file_name().is_some() => {
                result.pop();
            }
            Component::ParentDir | Component::CurDir => {}
            other => result.push(other),
        }
    }
    Ok(result)
}

pub struct Artifact {
    pub relative: PathBuf,
    pub size: u64,
    pub attachment: Option<Attachment>,
}

pub struct Attachment {
    pub extension: String,
    pub viewer: &'static str,
}

struct Window {
    started: Instant,
    count: u8,
}

pub struct SessionArtifacts {
    root: PathBuf,
    upload_dirs: Vec<String>,
    window: Option<Window>,
}

impl SessionArtifacts {
    pub fn new(root: &Path, upload_dirs: Vec<String>) -> io::Result<Self> {
        Ok(Self {
            root: absolute(root)?,
            upload_dirs,
            window: None,
        })
    }

    pub fn ignores(&self, path: &Path) -> bool {
        let Ok(absolute) = absolute(path) else {
            return true;
        };
        (!absolute.starts_with(&self.root) && !self.root.starts_with(&absolute))
            || absolute.components().any(|part| self.excluded(part))
            || extension(&absolute).is_some_and(|ext| kind(&ext).is_none())
    }

    fn excluded(&self, part: Component<'_>) -> bool {
        let Component::Normal(name) = part else {
            return false;
        };
        name.to_str().is_some_and(|name| {
            matches!(name, "node_modules" | ".git" | "dist" | ".next")
                || self.upload_dirs.iter().any(|excluded| excluded == name)
        })
    }

    fn window(&mut self, now: Instant) -> &mut Window {
        let window = self.window.get_or_insert(Window {
            started: now,
            count: 0,
        });
        if now.saturating_duration_since(window.started) > BURST_WINDOW {
            *window = Window {
                started: now,
                count: 0,
            };
        }
        window
    }

    fn candidate(&self, file: &Path) -> Option<(PathBuf, String, Kind)> {
        let absolute = absolute(file).ok()?;
        let relative = absolute.strip_prefix(&self.root).ok()?;
        if absolute.components().any(|part| self.excluded(part)) {
            return None;
        }
        let ext = extension(file)?;
        let kind = kind(&ext)?;
        Some((relative.to_path_buf(), ext, kind))
    }

    pub fn accepts(&mut self, file: &Path, now: Instant) -> bool {
        self.candidate(file).is_some() && self.window(now).count < BURST_LIMIT
    }

    /// Recheck the burst limit after the debounce, since several files can settle together.
    pub fn discover(&mut self, file: &Path, now: Instant) -> io::Result<Option<Artifact>> {
        let Some((relative, extension, kind)) = self.candidate(file) else {
            return Ok(None);
        };
        let window = self.window(now);
        if window.count >= BURST_LIMIT {
            return Ok(None);
        }
        let metadata = fs::metadata(file)?;
        if !metadata.is_file() {
            return Ok(None);
        }
        window.count += 1;
        let attachment = match kind {
            Kind::Popup => None,
            Kind::Attachment(viewer) => Some(Attachment { extension, viewer }),
        };
        Ok(Some(Artifact {
            relative,
            size: metadata.len(),
            attachment,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use reverie_core::live_sessions::{LiveSessions, RemovalEffect, SessionCleanup};

    pub(super) fn file_turn(live: &mut LiveSessions, claim: &SessionCleanup) {
        live.begin_removal(claim, false, false).unwrap();
        let driver = live.reserve_removal_driver(claim).unwrap();
        let sources = reverie_core::subagent_sources::SubagentSources::default();
        for turn in driver.take_turns().unwrap() {
            assert!(live.authorize_removal_turn(claim, &turn, Some(&sources)));
            if turn.effect() == RemovalEffect::RemoveSessionFiles {
                return;
            }
        }
        panic!("missing file-removal turn");
    }

    pub(super) fn register(live: &mut LiveSessions, id: u16, root: Option<&Path>) {
        use reverie_core::live_sessions::{SessionIdentity, SessionOrigin};
        let origin = SessionOrigin {
            working_dir: root.map(|dir| dir.to_str().unwrap().encode_utf16().collect()),
            ..Default::default()
        };
        let session = SessionIdentity::new(vec![id], origin, None, Default::default());
        live.register(session, false).unwrap();
    }

    pub(super) struct Tree(pub(super) PathBuf);

    impl Tree {
        pub(super) fn new() -> Self {
            Self(
                nix::unistd::mkdtemp(&std::env::temp_dir().join("session-artifacts-XXXXXX"))
                    .unwrap(),
            )
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn selects_attachments_and_only_accepts_paths_inside_the_watched_workspace() {
        let tree = Tree::new();
        let mut scope = SessionArtifacts::new(&tree.0, vec![".fixture-uploads".into()]).unwrap();
        let now = Instant::now();
        assert!(scope.ignores(&tree.0.join(".fixture-uploads/image.png")));
        assert!(scope.ignores(&tree.0.join("src/node_modules/image.png")));
        assert!(scope.ignores(&tree.0.join("sample.zip")));
        assert!(!scope.accepts(&tree.0.join("../foreign.jpg"), now));
        assert!(!scope.accepts(&tree.0.join(".fixture-uploads/image.png"), now));

        let file = tree.0.join("report.PDF");
        fs::write(&file, b"file").unwrap();
        assert!(scope.accepts(&file, now));
        let artifact = scope.discover(&file, now).unwrap().unwrap();
        assert_eq!(artifact.relative, Path::new("report.PDF"));
        assert_eq!(artifact.size, 4);
        let attachment = artifact.attachment.unwrap();
        assert_eq!(attachment.viewer, "pdf");
        assert_eq!(attachment.extension, "pdf");
    }

    #[test]
    fn burst_limits_apply_when_several_pending_files_settle_in_the_same_window() {
        let tree = Tree::new();
        let mut scope = SessionArtifacts::new(&tree.0, Vec::new()).unwrap();
        let now = Instant::now();
        let file = tree.0.join("screenshot.jpg");
        fs::write(&file, b"image").unwrap();
        let admitted = (0..25).filter(|_| scope.accepts(&file, now)).count();
        assert_eq!(admitted, 25);
        let previous = (0..25)
            .filter_map(|_| scope.discover(&file, now).unwrap())
            .count();
        assert_eq!(previous, usize::from(BURST_LIMIT));
        let later = now + BURST_WINDOW + Duration::from_millis(1);
        assert!(scope.discover(&file, later).unwrap().is_some());
    }
}
