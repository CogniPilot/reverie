//! Linked files: an attachment that refers to a file on the shared drive instead of holding a copy.
//!
//! The shared drive is mounted at the same path in the Office and in every laptop, so the reference is the
//! file's own path. Only a regular file under the shared drive root qualifies: no symlink below the root,
//! no hidden path, nothing the sensitive-path guard blocks. The check runs when the link is made and again
//! on every read, so a file later replaced by a symlink, moved or deleted is refused, not followed.
use super::{Refusal, Sensitive};
use std::{
    fs::File,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

/// The type a linked file is shown with; a read still sniffs images and movies before showing them inline.
const TYPES: [(&str, &str); 16] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("json", "application/json"),
    ("csv", "text/csv"),
    ("log", "text/plain"),
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("ogv", "video/ogg"),
];

/// A checked shared-drive file: the path the Office and laptops both use, and the real path to open now.
#[derive(Debug, PartialEq)]
pub struct Checked {
    pub path: String,
    pub real: String,
    pub name: String,
    pub size: u64,
    pub kind: &'static str,
}

/// The path with `.`, `..` and repeated separators resolved by name alone, as the console resolves it.
fn resolved(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// The path below `root`, when it is strictly inside it. A first name starting with two dots is outside,
/// as the console reads it.
fn inside<'a>(root: &str, path: &'a str) -> Option<&'a str> {
    let below = if root == "/" {
        path.strip_prefix('/')?
    } else {
        path.strip_prefix(root)?.strip_prefix('/')?
    };
    (!below.is_empty() && !below.starts_with("..")).then_some(below)
}

fn kind_of(real: &str) -> &'static str {
    let extension = real.to_lowercase();
    let extension = extension.rsplit('.').next().unwrap_or_default();
    TYPES
        .iter()
        .find(|(known, _)| *known == extension)
        .map_or("application/octet-stream", |(_, kind)| kind)
}

fn real_path(path: &str) -> Option<String> {
    std::fs::canonicalize(path)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}

/// Check a path offered as a link against the shared drive `root`.
pub(super) fn check(
    path: &str,
    root: Option<&Path>,
    sensitive: &Sensitive,
) -> Result<Checked, Refusal> {
    let Some(root) = root.and_then(Path::to_str) else {
        return Err(Refusal::new(
            409,
            "No shared drive is configured, so files cannot be linked. Attach a copy instead.",
        ));
    };
    let control = |character: char| matches!(character, '\0'..='\x1f' | '\x7f');
    if path.encode_utf16().count() > 4096
        || !path.starts_with('/')
        || resolved(path) != path
        || path.contains(control)
    {
        return Err(Refusal::new(
            400,
            "Link a file by its absolute path on the shared drive.",
        ));
    }
    let configured = resolved(root);
    let Some(below) = inside(&configured, path) else {
        return Err(Refusal::new(
            403,
            format!(
                "Only files on the shared drive ({configured}) can be linked. \
                 Attach a copy of a laptop-local file instead."
            ),
        ));
    };
    if below.split('/').any(|part| part.starts_with('.')) {
        return Err(Refusal::new(
            403,
            "Hidden files and folders cannot be linked.",
        ));
    }
    let missing = || Refusal::new(404, "That file does not exist on the shared drive.");
    let (real_root, real) = real_path(&configured)
        .zip(real_path(path))
        .ok_or_else(missing)?;
    // The path as written must be the file itself: a symlink below the root could point anywhere.
    if real != resolved(&format!("{real_root}/{below}")) || inside(&real_root, &real).is_none() {
        return Err(Refusal::new(
            403,
            "Symlinks cannot be linked. Link the file itself.",
        ));
    }
    if sensitive.blocks(&real) {
        return Err(Refusal::new(403, "Access to this file is blocked."));
    }
    let metadata = std::fs::symlink_metadata(&real).map_err(|_| missing())?;
    if !metadata.is_file() {
        return Err(Refusal::new(
            400,
            "Only a file can be linked, not a folder.",
        ));
    }
    Ok(Checked {
        name: real.rsplit('/').next().unwrap_or_default().to_owned(),
        size: metadata.len(),
        kind: kind_of(&real),
        path: path.to_owned(),
        real,
    })
}

/// Why a linked file is not served.
pub(super) enum Unread {
    /// The link no longer qualifies, with the console's reason.
    Blocked(Refusal),
    Missing,
}

/// Open a linked file for reading, checked now and again once it is open.
pub(super) fn open(
    link: &str,
    root: Option<&Path>,
    sensitive: &Sensitive,
) -> Result<(File, u64), Unread> {
    let refused = |refusal: Refusal| {
        if refusal.status == 403 {
            Unread::Blocked(refusal)
        } else {
            Unread::Missing
        }
    };
    let checked = check(link, root, sensitive).map_err(refused)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&checked.real)
        .map_err(|_| Unread::Missing)?;
    let opened = file.metadata().map_err(|_| Unread::Missing)?;
    // Employees write the shared drive: a folder on the path can become a symlink between the check and
    // the open. The open file must still be the file a fresh check finds, or nothing is served.
    let same = check(link, root, sensitive)
        .ok()
        .and_then(|again| std::fs::symlink_metadata(again.real).ok())
        .is_some_and(|now| now.dev() == opened.dev() && now.ino() == opened.ino());
    if !same || !opened.is_file() {
        return Err(Unread::Blocked(Refusal::new(
            403,
            "That file changed while it was opened; try again.",
        )));
    }
    Ok((file, opened.len()))
}
