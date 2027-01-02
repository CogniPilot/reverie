//! Wire messages for the browser's bidirectional terminal socket.
mod input;

pub use input::{ClientFrame, Input, Keystrokes, parse};

use crate::js_json;

pub const OUTPUT_INTERVAL_MS: u32 = 8;
/// Compatibility marker for receipt-aware terminal input transports. It does
/// not authenticate a caller or establish that an input was delivered.
pub const INPUT_PROTOCOL_VERSION: &str = "2";
pub const INPUT_PROTOCOL_HEADER: &str = "x-reverie-input-protocol";
pub const INPUT_PROTOCOL_QUERY: &str = "inputProtocol";
const OUTPUT_FLUSH_UNITS: usize = 16_384;
const SYNC_START: &str = "\x1b[?2026h";
const SYNC_END: &str = "\x1b[?2026l";

/// Accumulate a viewer's output in UTF-16, the browser's unit of length.
/// The socket adapter starts and cancels the timer.
#[derive(Default)]
pub struct OutputBatch(Vec<u16>);

impl OutputBatch {
    /// A batch over the limit is sent without waiting for the next timer tick.
    pub fn append(&mut self, output: &[u16]) -> Option<String> {
        if self.0.is_empty() {
            self.0.extend(SYNC_START.encode_utf16());
        }
        self.0.extend_from_slice(output);
        if self.0.len() > OUTPUT_FLUSH_UNITS + SYNC_START.len() {
            return self.flush();
        }
        None
    }

    pub fn flush(&mut self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        self.0.extend(SYNC_END.encode_utf16());
        let mut message = String::from(r#"{"t":"o","d":"#);
        js_json::quote(&mut message, &self.0);
        message.push('}');
        self.discard();
        Some(message)
    }

    pub fn discard(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests;
