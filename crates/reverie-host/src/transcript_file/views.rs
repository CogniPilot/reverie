use super::TranscriptFile;
use reverie_contracts::js_json::{self, Value};
use serde_json::value::RawValue;
use std::{
    collections::{HashMap, VecDeque},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
};

const PARENT_TAIL_BYTES: u64 = 16 * 1024;

pub struct ParentDescription {
    pub agent: Vec<u16>,
    pub description: Vec<u16>,
}

impl TranscriptFile {
    /// Read historical entries from the same regular-file snapshot used for live reads.
    /// Return original JSON values so the caller retains JavaScript number and string semantics.
    pub fn history(&mut self, limit: Option<usize>) -> io::Result<String> {
        self.file.seek(SeekFrom::Start(0))?;
        history_json(BufReader::new((&mut self.file).take(self.length)), limit)
    }

    /// Read the task descriptions near the end of a parent transcript.
    pub fn parent_descriptions(&mut self) -> io::Result<Vec<ParentDescription>> {
        let offset = self.length.saturating_sub(PARENT_TAIL_BYTES);
        let start = offset.saturating_sub(1);
        let bytes = self.read_at(start, self.length - start)?;
        Ok(descriptions(parent_lines(&bytes, offset > 0)))
    }
}

fn history_json(mut reader: impl BufRead, limit: Option<usize>) -> io::Result<String> {
    let mut records = VecDeque::new();
    let mut bytes = Vec::new();
    let limit = limit.filter(|size| *size > 0);
    loop {
        bytes.clear();
        if reader.read_until(b'\n', &mut bytes)? == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&bytes);
        let Ok(value) = serde_json::from_str::<&RawValue>(&line) else {
            continue;
        };
        if limit == Some(records.len()) {
            records.pop_front();
        }
        records.push_back(value.get().to_owned());
    }
    let mut json = String::from("[");
    for (index, record) in records.into_iter().enumerate() {
        if index != 0 {
            json.push(',');
        }
        json.push_str(&record);
    }
    json.push(']');
    Ok(json)
}

fn parent_lines(bytes: &[u8], offset: bool) -> &[u8] {
    if !offset {
        return bytes;
    }
    let Some((previous, tail)) = bytes.split_first() else {
        return &[];
    };
    if *previous == b'\n' {
        return tail;
    }
    tail.iter()
        .position(|byte| *byte == b'\n')
        .map_or(&[], |boundary| &tail[boundary + 1..])
}

fn descriptions(bytes: &[u8]) -> Vec<ParentDescription> {
    let mut by_agent = HashMap::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        if let Some((agent, description)) = task_result(line) {
            by_agent.insert(agent, description);
        }
    }
    by_agent
        .into_iter()
        .map(|(agent, description)| ParentDescription { agent, description })
        .collect()
}

fn task_result(line: &[u8]) -> Option<(Vec<u16>, Vec<u16>)> {
    let Value::Object(mut entry) = js_json::parse(&String::from_utf8_lossy(line), 512).ok()? else {
        return None;
    };
    let (Some(Value::String(role)), Some(Value::Object(mut result))) = (
        entry.remove_named("type"),
        entry.remove_named("toolUseResult"),
    ) else {
        return None;
    };
    if !role.iter().copied().eq("user".encode_utf16()) {
        return None;
    }
    let (Some(Value::String(agent)), Some(Value::String(description))) = (
        result.remove_named("agentId"),
        result.remove_named("description"),
    ) else {
        return None;
    };
    (!agent.is_empty() && !description.is_empty()).then_some((agent, description))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_picks_last_valid_entries_and_preserves_javascript_values() {
        let input = b"1\r\nmalformed\n\"\\ud800\"\n1e400\n{\"raw\":\"\xff\"}\nnull";
        assert_eq!(
            history_json(input.as_slice(), Some(4)).unwrap(),
            "[\"\\ud800\",1e400,{\"raw\":\"\u{fffd}\"},null]"
        );
        assert_eq!(history_json(input.as_slice(), Some(1)).unwrap(), "[null]");
        assert_eq!(history_json(b"1\n2".as_slice(), Some(0)).unwrap(), "[1,2]");
    }

    #[test]
    fn parent_tail_keeps_boundary_records_and_takes_the_latest_task_description() {
        let records = br#"{"type":"user","toolUseResult":{"agentId":"a","description":"first"}}
invalid
{"type":"assistant","toolUseResult":{"agentId":"b","description":"ignore"}}
{"type":"user","toolUseResult":{"agentId":"a","description":"\ud800"}}"#;
        assert!(parent_lines(b"xno-complete-record", true).is_empty());
        assert_eq!(parent_lines(b"xpartial\ncomplete", true), b"complete");
        assert_eq!(parent_lines(b"\ncomplete", true), b"complete");
        let found = descriptions(records);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].agent, [u16::from(b'a')]);
        assert_eq!(found[0].description, [0xd800]);
    }
}
