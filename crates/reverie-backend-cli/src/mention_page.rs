//! One bounded batch for the existing HTTP adapter. No files, tokens or message text.
use reverie_core::mentions::{Cursor, Direction, Scan, select};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{self, Read, Write},
    process::ExitCode,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    recent: bool,
    after: (u64, String),
    limit: usize,
    scans: Vec<(u64, String, bool)>,
    hits: Vec<(u64, String)>,
}

fn run() -> Option<()> {
    const MAX: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    if io::stdin()
        .lock()
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .ok()? as u64
        > MAX
    {
        return None;
    }
    let input: Input = serde_json::from_slice(&bytes).ok()?;
    let direction = if input.recent {
        Direction::Latest
    } else {
        Direction::Forward
    };
    let after = Cursor {
        at: input.after.0,
        id: input.after.1,
    };
    let scans: Vec<_> = input
        .scans
        .into_iter()
        .map(|(at, id, capped)| Scan {
            last: Cursor { at, id },
            capped,
        })
        .collect();
    let hits: Vec<_> = input
        .hits
        .into_iter()
        .map(|(at, id)| Cursor { at, id })
        .collect();
    let page = select(direction, &after, input.limit, &scans, &hits)?;
    let mut value = json!({"indices":page.indices,"complete":page.complete});
    if let Some(next) = page.next {
        value["next"] = json!({"at":next.at,"id":next.id});
    }
    if input.recent {
        value["olderOmitted"] = json!(page.older_omitted);
    }
    writeln!(io::stdout().lock(), "{value}").ok()
}

pub(super) fn entry() -> ExitCode {
    if run().is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
