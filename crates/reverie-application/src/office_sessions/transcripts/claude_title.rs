//! Mirror a manual tab rename in an existing local Claude conversation.
use reverie_contracts::js_json::quote;
use reverie_core::live_sessions::SessionTitle;
use reverie_host::transcript_file::TranscriptFile;
use std::{io, path::Path};

/// The Office has already committed the tab. Losing this optional side effect
/// must not undo that change, create a transcript or retry an uncertain write.
pub fn append(title: SessionTitle, path: &Path, conversation: &[u16]) -> io::Result<bool> {
    let Some(name) = title.current_name() else {
        return Ok(false);
    };
    let record = row(name, conversation);
    match TranscriptFile::append_existing(path, record.as_bytes(), || {
        title.current_name().is_some()
    }) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        outcome => outcome,
    }
}

fn row(name: &[u16], conversation: &[u16]) -> String {
    let mut record = String::from(r#"{"type":"custom-title","customTitle":"#);
    quote(&mut record, name);
    record.push_str(r#","sessionId":"#);
    quote(&mut record, conversation);
    record.push_str("}\n");
    record
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_preserves_javascript_escaping_and_unpaired_utf16() {
        let record = row(&[0xd800, 10, 34], &[0x61, 92]);
        assert_eq!(
            record,
            concat!(
                r#"{"type":"custom-title","customTitle":"\ud800\n\"","sessionId":"a\\"}"#,
                "\n"
            )
        );
    }
}
