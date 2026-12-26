use super::{Header, SLASH, SessionFile, paths, root};
use crate::office_sessions::transcripts::{
    observations::{jsonl_objects, modified_ms, object},
    response_wire::{block_text, named, trim},
};
use reverie_contracts::js_json::Value;

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ROWS: usize = 2000;
const SPACE: &[u16] = &[b' ' as u16];

pub struct History {
    pub session_id: Vec<u16>,
    pub working_dir: Vec<u16>,
    pub size_bytes: u64,
    pub modified_ms: f64,
    pub first_prompt: Option<Vec<u16>>,
    pub last_prompt: Option<Vec<u16>>,
}

pub fn history(home: &[u16]) -> Vec<History> {
    paths(&root(home))
        .into_iter()
        .filter(|directory| directory.is_dir())
        .flat_map(|directory| paths(&directory))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .filter_map(SessionFile::observe)
        .filter_map(parse)
        .take(MAX_ROWS)
        .collect()
}

fn parse(file: SessionFile) -> Option<History> {
    if file.length == 0 || file.length > MAX_BYTES {
        return None;
    }
    let bytes = file.read(MAX_BYTES)?;
    let mut header = None;
    let mut first_prompt = None;
    let mut last_prompt = None;
    for row in jsonl_objects(&bytes) {
        if let Some(found) = Header::read(&row).filter(|header| header.cwd.first() == Some(&SLASH))
        {
            header = Some(found);
        } else if named(&row, "type", "message")
            && let Some(prompt) = user_prompt(row.get("message"))
        {
            if first_prompt.is_none() {
                first_prompt = Some(prompt.clone());
            }
            last_prompt = Some(prompt);
        }
    }
    let header = header.filter(|header| !header.id.is_empty())?;
    Some(History {
        session_id: header.id,
        working_dir: header.cwd,
        size_bytes: file.length,
        modified_ms: modified_ms(file.modified),
        first_prompt,
        last_prompt,
    })
}

fn user_prompt(message: Option<&Value>) -> Option<Vec<u16>> {
    let user = object(message).filter(|message| named(message, "role", "user"))?;
    let content = user
        .get("content")
        .filter(|content| matches!(content, Value::Array(_)))?;
    let parts = block_text(Some(content), &["text"], SPACE);
    let prompt = trim(&parts);
    (!prompt.is_empty()).then(|| prompt.to_vec())
}
