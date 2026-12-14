//! Exchange exactly one chat-read transaction with the installed agent frontend.
use super::{Event, Options, ReadFlow, wire};
use serde::de::DeserializeOwned;
use std::{
    io::{self, BufRead, Read as _},
    process::ExitCode,
};

const MAX_FRAME: u64 = 32 * 1024 * 1024;

fn frame<T: DeserializeOwned>(input: &mut impl BufRead, limit: u64) -> Option<T> {
    let mut line = Vec::new();
    let size = input.take(limit).read_until(b'\n', &mut line).ok()?;
    if size == 0 || line.last() != Some(&b'\n') {
        return None;
    }
    serde_json::from_slice(&line).ok()
}

#[derive(serde::Deserialize)]
struct Response {
    status: u16,
    raw: String,
}

fn exchange(mut input: impl BufRead, mut output: impl io::Write, options: Options) -> Option<()> {
    let (mut flow, mut event) = ReadFlow::start(options);
    loop {
        let finished = matches!(event, Event::Done { .. });
        let request = matches!(event, Event::Request(_));
        writeln!(output, "{}", wire::event_json(event)).ok()?;
        output.flush().ok()?;
        if finished {
            return Some(());
        }
        event = if request {
            let Response { status, raw } = frame(&mut input, MAX_FRAME)?;
            flow.received(status, &raw)
        } else {
            if !frame::<bool>(&mut input, 16)? {
                return None;
            }
            flow.displayed()
        };
    }
}

/// Read bounded inputs and drive a single read. The frontend owns HTTP and output.
pub fn protocol_entry() -> ExitCode {
    let mut input = io::stdin().lock();
    let Some(options) = frame::<Options>(&mut input, 4096) else {
        return ExitCode::from(2);
    };
    if exchange(input, io::stdout().lock(), options).is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    }
}
