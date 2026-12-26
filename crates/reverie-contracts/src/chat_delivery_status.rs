//! The Office response for a worker inspecting its own chat deliveries.
use serde::{Deserialize, Serialize};

pub const PATH: &str = "/api/v1/chatrooms/delivery-status";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub blocked: bool,
    pub pending: usize,
    pub held: Vec<Pointer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_sources: Vec<Pointer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_wait: Option<Wait>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pointer {
    pub room_id: String,
    pub message_id: String,
}

#[derive(Deserialize, Serialize)]
pub struct Wait {
    pub reason: String,
    pub text: String,
    pub since: f64,
}
