//! The other addresses the console serves each of its routes at.
//!
//! The console rewrites a request's path before it routes: it strips the sub-path a reverse
//! proxy mounts the office under, then reads `/api/v1/...` as `/api/...`. The paired front
//! reads a path the same way before it looks for a claimed route, so a route Rust answers is
//! answered at every address the console served it at.
use std::borrow::Cow;

/// The console's own environment variable. `reverie web` sets it to the normalized `--base-url`
/// before it becomes the front, and reads it when no argument names one.
const BASE: &str = "REVERIE_BASE_URL";

/// The sub-path the office is mounted under: empty at the root, else `/segment[/segment]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mount(String);

impl Mount {
    pub(super) fn from_environment() -> Self {
        Self::new(&std::env::var(BASE).unwrap_or_default())
    }

    /// The console's normal form. It refuses to start on a path it cannot normalize, so such
    /// a value mounts nothing here.
    pub(crate) fn new(configured: &str) -> Self {
        let segments: Vec<_> = configured
            .trim()
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        let plain = |segment: &&str| {
            segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte))
        };
        if !segments.iter().all(plain) {
            return Self::default();
        }
        Self(segments.iter().flat_map(|segment| ["/", segment]).collect())
    }

    /// The path the console routes. A request that arrives without the mount keeps its path, as
    /// one sent straight to the port does.
    pub(super) fn route<'a>(&self, path: &'a str) -> Cow<'a, str> {
        let path = match path.strip_prefix(self.0.as_str()) {
            Some("") if !self.0.is_empty() => "/",
            Some(rest) if !self.0.is_empty() && rest.starts_with('/') => rest,
            _ => path,
        };
        match path.strip_prefix("/api/v1") {
            Some("") => Cow::Borrowed("/api"),
            Some(rest) if rest.starts_with('/') => Cow::Owned(format!("/api{rest}")),
            _ => Cow::Borrowed(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Mount;

    #[test]
    fn a_mount_is_normalized_as_the_console_normalizes_it() {
        for (configured, mount) in [
            ("", ""),
            ("/", ""),
            ("office", "/office"),
            ("/office/", "/office"),
            (" //team//office// ", "/team/office"),
            ("/a b", ""),
            ("/office?x", ""),
            ("/caf%C3%A9", ""),
        ] {
            assert_eq!(Mount::new(configured).0, mount, "{configured:?}");
        }
    }

    #[test]
    fn a_path_is_routed_without_the_mount_and_the_version_alias() {
        let root = Mount::default();
        let mounted = Mount::new("/office");
        for (mount, path, route) in [
            (&root, "/api/owner/login", "/api/owner/login"),
            (&root, "/api/v1/owner/login", "/api/owner/login"),
            (&root, "/api/v1", "/api"),
            (&root, "/api/v10/owner/login", "/api/v10/owner/login"),
            (&root, "/office/api/owner/login", "/office/api/owner/login"),
            (&mounted, "/office/api/owner/login", "/api/owner/login"),
            (&mounted, "/office/api/v1/owner/login", "/api/owner/login"),
            (&mounted, "/api/owner/login", "/api/owner/login"),
            (&mounted, "/office", "/"),
            (
                &mounted,
                "/officer/api/owner/login",
                "/officer/api/owner/login",
            ),
        ] {
            assert_eq!(mount.route(path), route, "{path}");
        }
    }
}
