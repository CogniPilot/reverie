//! Exchange exactly one chat-read transaction with the installed agent frontend.
use super::{Event, Options, ReadFlow, wire};
use crate::frames::{MAX_RESPONSE, receive};
use std::{
    io::{self, BufRead},
    process::ExitCode,
};

#[derive(serde::Deserialize)]
pub(super) struct Response {
    pub(super) status: u16,
    pub(super) raw: String,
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
            let Response { status, raw } = receive(&mut input, MAX_RESPONSE)?;
            flow.received(status, &raw)
        } else {
            if !receive::<bool>(&mut input, 16)? {
                return None;
            }
            flow.displayed()
        };
    }
}

/// Read bounded inputs and drive a single read. The frontend owns HTTP and output.
pub fn protocol_entry() -> ExitCode {
    entry(false)
}

/// Use a separate entry so a worker with an older binary cannot turn pins into a cursor-advancing history read.
pub fn pins_protocol_entry() -> ExitCode {
    entry(true)
}

fn entry(pins: bool) -> ExitCode {
    let mut input = io::stdin().lock();
    let Some(mut options) = receive::<Options>(&mut input, 4096) else {
        return ExitCode::from(2);
    };
    options.pins = pins;
    if exchange(input, io::stdout().lock(), options).is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    }
}
