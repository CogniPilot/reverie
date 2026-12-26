//! What a browser may be handed to show in place. Everything else is a download.
//!
//! Only raster images, and video whose bytes really start like the declared container, are served under
//! their own type, so HTML, SVG or a script is never rendered from the store.

/// Bytes of a file that decide whether it is the video container it claims to be.
pub const VIDEO_SNIFF_BYTES: usize = 12;

/// Top-level atoms a QuickTime file can open on.
const QUICKTIME_ATOMS: [&[u8]; 6] = [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip"];

/// The raster image type to serve inline.
pub fn inline_image(kind: &str) -> Option<&'static str> {
    match kind.to_lowercase().as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// The video type to serve inline, trusted only when `head` starts like that container. M4V is the MP4
/// container and is served as MP4.
pub fn inline_video(kind: &str, head: &[u8]) -> Option<&'static str> {
    let atom = (head.len() >= VIDEO_SNIFF_BYTES).then(|| &head[4..8]);
    match kind.to_lowercase().as_str() {
        "video/mp4" | "video/x-m4v" if atom == Some(b"ftyp") => Some("video/mp4"),
        "video/quicktime" if atom.is_some_and(|atom| QUICKTIME_ATOMS.contains(&atom)) => {
            Some("video/quicktime")
        }
        "video/webm" if head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) => Some("video/webm"),
        "video/ogg" if head.starts_with(b"OggS") => Some("video/ogg"),
        _ => None,
    }
}

/// The type an emote image is stored and served under, with its file extension.
pub(super) fn emote_type(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind.to_lowercase().as_str() {
        "image/png" => Some(("image/png", "png")),
        "image/gif" => Some(("image/gif", "gif")),
        "image/webp" => Some(("image/webp", "webp")),
        "image/jpeg" => Some(("image/jpeg", "jpg")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_raster_images_are_inline() {
        assert_eq!(inline_image("IMAGE/PNG"), Some("image/png"));
        assert_eq!(inline_image("image/webp"), Some("image/webp"));
        for kind in ["image/svg+xml", "text/html", "application/pdf", ""] {
            assert_eq!(inline_image(kind), None, "{kind}");
        }
    }

    #[test]
    fn video_is_inline_only_when_the_bytes_are_that_container() {
        let mp4 = b"\0\0\0\x18ftypmp42";
        let quicktime = b"\0\0\0\x08wide\0\0\0\0";
        let webm = [0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0];
        assert_eq!(inline_video("video/mp4", mp4), Some("video/mp4"));
        assert_eq!(inline_video("video/x-m4v", mp4), Some("video/mp4"));
        assert_eq!(
            inline_video("Video/QuickTime", mp4),
            Some("video/quicktime")
        );
        assert_eq!(
            inline_video("video/quicktime", quicktime),
            Some("video/quicktime")
        );
        assert_eq!(inline_video("video/webm", &webm), Some("video/webm"));
        assert_eq!(inline_video("video/ogg", b"OggS"), Some("video/ogg"));
        assert_eq!(inline_video("video/mp4", quicktime), None);
        assert_eq!(inline_video("video/mp4", &mp4[..11]), None);
        assert_eq!(inline_video("video/mp4", b"<html><script>x"), None);
        assert_eq!(inline_video("video/webm", mp4), None);
        assert_eq!(inline_video("video/x-matroska", &webm), None);
    }
}
