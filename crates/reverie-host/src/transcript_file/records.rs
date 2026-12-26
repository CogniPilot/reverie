use super::TranscriptFile;
use reverie_contracts::js_json;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

const BATCH_BYTES: u64 = 512 * 1024;
const BATCH_LINES: usize = 128;

pub struct Records {
    pub lines: Vec<String>,
    pub position: u64,
    pub more: bool,
}

impl TranscriptFile {
    /// Read from one file snapshot. Positions count original bytes, including CRLF and invalid UTF-8.
    pub fn records_at(&mut self, offset: u64) -> io::Result<Records> {
        self.file.seek(SeekFrom::Start(offset))?;
        let reader = BufReader::new((&mut self.file).take(self.length.saturating_sub(offset)));
        collect(reader, offset, self.length)
    }
}

fn collect(mut reader: impl BufRead, offset: u64, end: u64) -> io::Result<Records> {
    let mut position = offset;
    let mut lines = Vec::new();
    let mut bytes = Vec::new();
    while lines.len() < BATCH_LINES && position - offset < BATCH_BYTES {
        bytes.clear();
        let count = reader.read_until(b'\n', &mut bytes)?;
        if count == 0 {
            return Ok(Records {
                lines,
                position,
                more: false,
            });
        }
        let newline = bytes.last() == Some(&b'\n');
        let line = String::from_utf8_lossy(bytes.strip_suffix(b"\n").unwrap_or(&bytes));
        // A valid last record can be published before its newline. Leave an incomplete record
        // at its original byte offset so a later append can finish it.
        if !newline && js_json::parse(&line, 512).is_err() {
            return Ok(Records {
                lines,
                position,
                more: false,
            });
        }
        position += count as u64;
        lines.push(line.into_owned());
    }
    Ok(Records {
        lines,
        position,
        more: position < end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8], offset: usize) -> Records {
        collect(&bytes[offset..], offset as u64, bytes.len() as u64).unwrap()
    }

    #[test]
    fn preserves_byte_offsets_across_crlf_lossy_utf8_and_a_partial_record() {
        let prefix = b"\"one\xff\"\r\n";
        let mut bytes = prefix.to_vec();
        bytes.extend_from_slice(b"{\"text\":");
        let first = read(&bytes, 0);
        assert_eq!(first.position, prefix.len() as u64);
        assert_eq!(first.lines, ["\"one\u{fffd}\"\r"]);
        assert!(!first.more);

        bytes.extend_from_slice(b"1}");
        let second = read(&bytes, prefix.len());
        assert_eq!(second.lines, ["{\"text\":1}"]);
        assert_eq!(second.position, bytes.len() as u64);
        bytes.extend_from_slice(b"\n2\n");
        assert_eq!(read(&bytes, second.position as usize).lines, ["", "2"]);
    }

    #[test]
    fn limits_batches_without_splitting_records() {
        let bytes = b"1\n".repeat(BATCH_LINES + 1);
        let first = read(&bytes, 0);
        assert_eq!(first.lines.len(), BATCH_LINES);
        assert!(first.more);
        let last = read(&bytes, first.position as usize);
        assert_eq!(last.lines, ["1"]);
        assert!(!last.more);
    }
}
