//! Exchange exactly one chat-read transaction with the installed agent frontend.
use super::{Event, Options, ReadFlow, wire};
use crate::frames::{MAX_RESPONSE, receive};
use std::{
    io::{self, BufRead},
    process::ExitCode,
};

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
    let mut input = io::stdin().lock();
    let Some(options) = receive::<Options>(&mut input, 4096) else {
        return ExitCode::from(2);
    };
    if exchange(input, io::stdout().lock(), options).is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    }
}
