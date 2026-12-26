use crate::{INVALID, Result};
use reverie_contracts::chat_delivery_status::Status;
use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write;

pub(crate) fn report(data: &Value) -> Result<(Value, String)> {
    let status = Status::deserialize(data).map_err(|_| INVALID)?;
    let mut text = format!("{} queued", status.pending);
    if status.blocked {
        text.push_str("\nDelivery needs inspection.");
        for held in &status.held {
            let _ = write!(
                text,
                "\n  Room {:?}, message {:?}",
                held.room_id, held.message_id
            );
        }
    }
    if let Some(wait) = &status.delivery_wait {
        let _ = write!(text, "\nWait reason {:?}", wait.text);
    }
    for queued in status.queued_sources.iter().take(20) {
        let _ = write!(
            text,
            "\n  Queued in room {:?}, message {:?}",
            queued.room_id, queued.message_id
        );
    }
    Ok((data.clone(), text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shows_counts_and_original_holds_without_emitting_control_characters() {
        let input = json!({
            "blocked":true,"pending":2,
            "held":[{"roomId":"review\x1b[2J","messageId":"earlier"}],
            "deliveryWait":{"reason":"unconfirmed_unread","text":"inspection","since":120.0},
        });
        let (data, text) = report(&input).unwrap();
        assert_eq!(data, input);
        assert!(text.starts_with("2 queued\nDelivery needs inspection."));
        assert!(text.contains("earlier"));
        assert!(!text.contains('\x1b'));
        assert!(report(&json!({"blocked":"yes","pending":-1,"held":[]})).is_err());
    }
}
