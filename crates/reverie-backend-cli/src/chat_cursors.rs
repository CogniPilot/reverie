//! Private adapter for the chat service. Cursor documents travel only on pipes.
use reverie_store::chat_cursors::{CursorFile, MAX_BYTES};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

fn run(args: &[OsString]) -> Option<()> {
    let [action, file, rest @ ..] = args else {
        return None;
    };
    let path = Path::new(file);
    let root = path.parent()?;
    let target = match path.file_name()?.to_str()? {
        "chat-last-seen.json" => CursorFile::Seen,
        "chat-digest-cursor.json" => CursorFile::Digest,
        _ => return None,
    };
    let mut out = io::stdout().lock();
    match (action.to_str()?, rest) {
        ("read", []) => {
            let snapshot = target.read(root).ok()?;
            writeln!(out, "{}", snapshot.revision()).ok()?;
            out.write_all(&snapshot.bytes).ok()?;
        }
        ("save", [expected]) => {
            let mut bytes = Vec::new();
            io::stdin()
                .lock()
                .take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            let revision = target.save(root, expected.to_str()?, &bytes).ok()?;
            writeln!(out, "{revision}").ok()?;
        }
        _ => return None,
    }
    out.flush().ok()
}

pub(super) fn entry(args: Vec<OsString>) -> ExitCode {
    if run(&args).is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
