//! One reader forwards the original terminal's UTF-8 stream before exit.
use super::{OutputError, TerminalEvents};
use reverie_core::terminal_control::TerminalFocusFilter;
use reverie_host::terminal_pty::DirectPty;

const READ_BYTES: usize = 64 * 1024;
const MAX_PENDING: usize = 3;

pub(super) async fn forward_output<E: TerminalEvents>(
    pty: &DirectPty,
    events: &E,
    strip_form_feed: bool,
) -> Option<OutputError> {
    let mut buffer = vec![0; READ_BYTES + MAX_PENDING];
    let mut pending = 0;
    let mut focus = TerminalFocusFilter::default();
    loop {
        let count = match pty.read(&mut buffer[pending..pending + READ_BYTES]).await {
            Ok(count) => count,
            Err(error) => return Some(OutputError::Io(error)),
        };
        if count == 0 {
            let mut text = focus.feed_utf8(
                String::from_utf8_lossy(&buffer[..pending]).into_owned(),
                strip_form_feed,
            );
            text.push_str(&String::from_utf8_lossy(&focus.take_pending()));
            return publish(events, text)
                .await
                .err()
                .map(|error| OutputError::Delivery(error.to_string()));
        }
        let size = pending + count;
        let complete = complete_prefix(&buffer[..size]);
        let text = focus.feed_utf8(
            String::from_utf8_lossy(&buffer[..complete]).into_owned(),
            strip_form_feed,
        );
        if let Err(error) = publish(events, text).await {
            return Some(OutputError::Delivery(error.to_string()));
        }
        buffer.copy_within(complete..size, 0);
        pending = size - complete;
    }
}

async fn publish<E: TerminalEvents>(events: &E, text: String) -> Result<(), E::Error> {
    if text.is_empty() {
        return Ok(());
    }
    // Await delivery so only one chunk can be queued ahead of the client.
    events.output(text).await
}

fn complete_prefix(bytes: &[u8]) -> usize {
    for (offset, &byte) in bytes.iter().rev().take(MAX_PENDING).enumerate() {
        let width = match byte {
            0x80..=0xbf => continue,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };
        let available = offset + 1;
        if available < width {
            return bytes.len() - available;
        }
        break;
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::complete_prefix;

    #[test]
    fn defers_only_the_unfinished_suffix_of_each_chunk() {
        assert_eq!(complete_prefix(b"ready\xf0\x9f\x98"), 5);
        assert_eq!(complete_prefix(b"\xf0\x9f\x98\x80"), 4);
        assert_eq!(complete_prefix(b"\xe2\x82!\xe2"), 3);
        assert_eq!(complete_prefix(b"\xed\xa0"), 0);
        assert_eq!(complete_prefix(b"\xe2\x82"), 0);
        assert_eq!(complete_prefix(b"\x80\x80\x80"), 3);
    }
}
