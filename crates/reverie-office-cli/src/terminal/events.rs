//! Decode bounded Office events across HTTP chunk boundaries.
use super::{PlainText, refusal};
use crate::{Failure, OfficeRequest, Result, WatchRequest, chat_failure};
use reverie_contracts::terminal_api::{OUTPUT_EVENT, Output, READY_EVENT};
use serde_json::json;
use std::{
    io::{self, Write},
    process::ExitCode,
};

// A tmux batch can contain 256 KiB. JSON can expand an input byte to six bytes.
const MAX_LINE: usize = 2 * 1024 * 1024;
const INVALID: Failure = ("invalid_stream", "Invalid terminal stream from the Office");

enum Event {
    Ready,
    Output(String),
    Closed,
}

#[derive(Default)]
struct Events {
    ready: bool,
    line: Vec<u8>,
    event: Option<&'static str>,
    data: Option<Vec<u8>>,
}

impl Events {
    fn receive(
        &mut self,
        bytes: &[u8],
        mut emit: impl FnMut(Event) -> io::Result<()>,
    ) -> std::result::Result<(), Stop> {
        for segment in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.line.len() + segment.len() > MAX_LINE {
                return Err(Stop::Invalid);
            }
            self.line.extend(segment);
            if !self.line.ends_with(b"\n") {
                continue;
            }
            let mut line = std::mem::take(&mut self.line);
            line.pop();
            let bytes = line.strip_suffix(b"\r").unwrap_or(&line);
            let event = self.parse_line(bytes).map_err(|_| Stop::Invalid)?;
            line.clear();
            self.line = line;
            if let Some(event) = event {
                emit(event).map_err(Stop::Write)?;
            }
        }
        Ok(())
    }

    fn parse_line(&mut self, line: &[u8]) -> Result<Option<Event>> {
        if line.is_empty() {
            return self.event();
        }
        if line.starts_with(b":") {
            return Ok(None);
        }
        if let Some(kind) = line.strip_prefix(b"event: ")
            && self.event.is_none()
        {
            self.event = [READY_EVENT, OUTPUT_EVENT]
                .into_iter()
                .find(|tag| tag.as_bytes() == kind);
            self.event.ok_or(INVALID)?;
            return Ok(None);
        }
        if let Some(data) = line.strip_prefix(b"data: ")
            && self.data.is_none()
        {
            self.data = Some(data.to_vec());
            return Ok(None);
        }
        Err(INVALID)
    }

    fn event(&mut self) -> Result<Option<Event>> {
        match (self.event.take(), self.data.take(), self.ready) {
            (None, None, _) => Ok(None),
            (Some(READY_EVENT), Some(data), false) if data == b"{}" => {
                self.ready = true;
                Ok(Some(Event::Ready))
            }
            (Some(OUTPUT_EVENT), Some(data), true) => {
                let output: Output<String> = serde_json::from_slice(&data).map_err(|_| INVALID)?;
                Ok(Some(Event::Output(output.data)))
            }
            _ => Err(INVALID),
        }
    }

    fn complete(&self) -> bool {
        self.ready && self.line.is_empty() && self.event.is_none() && self.data.is_none()
    }
}

enum Stop {
    Invalid,
    Write(io::Error),
}

pub(super) fn watch(json: bool, input: OfficeRequest<'_>, watch: Option<WatchRequest>) -> ExitCode {
    let Some(watch) = watch else {
        return chat_failure(
            json,
            "unavailable",
            "Terminal watch requires the installed host CLI",
            4,
        );
    };
    let mut events = Events::default();
    let mut text = PlainText::default();
    let mut failure = None;
    let mut stdout = io::stdout().lock();
    let outcome = watch(input, &mut |bytes| {
        failure = events
            .receive(bytes, |event| display(event, json, &mut text, &mut stdout))
            .err();
        failure.is_none()
    });
    if let Some(Stop::Write(error)) = failure {
        return write_status(error);
    }
    if matches!(failure, Some(Stop::Invalid)) || outcome.is_ok() && !events.complete() {
        drop(stdout);
        return chat_failure(json, INVALID.0, INVALID.1, 4);
    }
    if let Err(error) = outcome {
        drop(stdout);
        return refusal(json, error);
    }
    match display(Event::Closed, json, &mut text, &mut stdout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => write_status(error),
    }
}

fn write_status(error: io::Error) -> ExitCode {
    if error.kind() == io::ErrorKind::BrokenPipe {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(4)
    }
}

fn display(
    event: Event,
    as_json: bool,
    text: &mut PlainText,
    out: &mut impl Write,
) -> io::Result<()> {
    let (name, data) = match &event {
        Event::Ready => (READY_EVENT, None),
        Event::Output(data) => (OUTPUT_EVENT, Some(data.as_str())),
        Event::Closed => ("closed", None),
    };
    if as_json {
        writeln!(
            out,
            "{}",
            json!({"version":1,"success":true,"event":name,"data":data})
        )?;
        return out.flush();
    }
    match event {
        Event::Ready => eprintln!("Following terminal output. Press Ctrl-C to stop."),
        Event::Output(data) => out.write_all(text.read(&data).as_bytes())?,
        Event::Closed => eprintln!("Terminal stream closed."),
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_split_lines_heartbeats_and_data_after_ready() {
        let mut events = Events::default();
        let wire = "event: ready\r\ndata: {}\r\n\r\n: office\n\nevent: output\ndata: {\"data\":\"🙂\\n\"}\n\n";
        let mut shown = Vec::new();
        for byte in wire.as_bytes() {
            assert!(
                events
                    .receive(&[*byte], |event| {
                        shown.push(event);
                        Ok(())
                    })
                    .is_ok()
            );
        }
        assert!(events.complete());
        assert!(matches!(shown.as_slice(), [Event::Ready, Event::Output(text)] if text == "🙂\n"));
    }

    #[test]
    fn refuses_output_without_ready_and_bounds_unfinished_input() {
        let mut events = Events::default();
        assert!(matches!(
            events.receive(b"event: output\ndata: {\"data\":\"early\"}\n\n", |_| Ok(())),
            Err(Stop::Invalid)
        ));
        assert!(matches!(
            events.receive(&vec![b'x'; MAX_LINE + 1], |_| Ok(())),
            Err(Stop::Invalid)
        ));
    }
}
