//! One reader forwards the original terminal's UTF-8 stream before exit.
use super::io_error;
use napi::{Result, Status, threadsafe_function::ThreadsafeFunction};
use reverie_core::terminal_control::TerminalFocusFilter;
use reverie_host::terminal_pty::DirectPty;

const READ_BYTES: usize = 64 * 1024;
const MAX_PENDING: usize = 3;

pub(super) type DirectPtyOutput = ThreadsafeFunction<String, (), String, Status, false>;

pub(super) async fn forward_output(
    pty: &DirectPty,
    output: &DirectPtyOutput,
    strip_form_feed: bool,
) -> Result<()> {
    let mut buffer = vec![0; READ_BYTES + MAX_PENDING];
    let mut pending = 0;
    let mut focus = TerminalFocusFilter::default();
    loop {
        let count = pty
            .read(&mut buffer[pending..pending + READ_BYTES])
            .await
            .map_err(io_error)?;
        if count == 0 {
            let mut text = focus.feed_utf8(
                String::from_utf8_lossy(&buffer[..pending]).into_owned(),
                strip_form_feed,
            );
            text.push_str(&String::from_utf8_lossy(&focus.take_pending()));
            return publish(output, text).await;
        }
        let size = pending + count;
        let complete = complete_prefix(&buffer[..size]);
        let text = focus.feed_utf8(
            String::from_utf8_lossy(&buffer[..complete]).into_owned(),
            strip_form_feed,
        );
        publish(output, text).await?;
        buffer.copy_within(complete..size, 0);
        pending = size - complete;
    }
}

async fn publish(output: &DirectPtyOutput, text: String) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    // Await the callback so only one chunk can be queued ahead of the console.
    output.call_async_catch(text).await
}

fn complete_prefix(bytes: &[u8]) -> usize {
    for (offset, &byte) in bytes.iter().rev().take(MAX_PENDING).enumerate() {
        // Hold a partial sequence through its nominal width, including
        // malformed lead bytes that the legacy decoder replaced on completion.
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
