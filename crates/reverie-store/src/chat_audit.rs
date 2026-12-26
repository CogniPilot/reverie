//! Append-only chat audit records and application of one audited message transition.
use reverie_contracts::chat_message::{self, Pending, Restore};
use reverie_contracts::js_json::Object;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

static AUDIT: Mutex<()> = Mutex::new(());

/// Append an application-supplied audit record in the installed JSONL format.
pub fn append(file: &Path, record: &str) -> io::Result<()> {
    let _guard = lock()?;
    append_line(file, record)
}

/// A changed message is returned only after the associated audit append succeeds.
pub fn mutate(file: &Path, request: &str) -> io::Result<String> {
    let pending = chat_message::prepare(request).map_err(io::Error::other)?;
    match pending {
        Pending::Complete(response) => Ok(response),
        Pending::Append(change) => {
            append(file, &change.audit)?;
            Ok(change.response)
        }
        Pending::Restore(restore) => {
            let original = read_original(file, &restore).unwrap_or_default();
            match restore.finish(original) {
                Ok(change) => {
                    append(file, &change.audit)?;
                    Ok(change.response)
                }
                Err(response) => Ok(response),
            }
        }
    }
}

fn lock() -> io::Result<MutexGuard<'static, ()>> {
    AUDIT
        .lock()
        .map_err(|_| io::Error::other("Chat audit lock failed"))
}

fn append_line(file: &Path, record: &str) -> io::Result<()> {
    if record.contains('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "A chat audit record must be one line",
        ));
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(file)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular chat audit file",
        ));
    }
    let mut line = String::with_capacity(record.len() + 2);
    if metadata.len() != 0 {
        let mut end = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut end)?;
        if end != [b'\n'] {
            // Isolate a torn last record without overwriting any existing bytes.
            line.push('\n');
        }
    }
    line.push_str(record);
    line.push('\n');
    file.write_all(line.as_bytes())
}

fn read_original(file: &Path, restore: &Restore) -> io::Result<Option<Object>> {
    let file = File::open(file)?;
    let length = file.metadata()?.len();
    let mut reader = BufReader::new(file.take(length));
    let mut line = Vec::new();
    let mut original = None;
    while reader.read_until(b'\n', &mut line)? != 0 {
        if let Some(found) = restore.original(&String::from_utf8_lossy(&line)) {
            original = Some(found);
        }
        line.clear();
    }
    Ok(original)
}
