//! Read the signed-in browser's input journal partition.
use super::{Caller, Office, Problem, Reply, json_reply, serialize_success};
use crate::owner_identity;
use hyper::{header, header::HeaderValue};
use serde_json::json;

impl Office {
    pub(super) async fn input_identity(&self, caller: &Caller) -> Result<Reply, Problem> {
        caller.this_site()?;
        let mut reply = if caller.mixed {
            forbidden("Browser sign-in required")
        } else {
            match owner_identity::browser_input_scope(&self.reader, &self.sessions, caller.token())
                .await
                .map_err(|()| Problem::UNAVAILABLE)?
            {
                Some(scope) => serialize_success(scope)?,
                None => forbidden("Current unrestricted account enrollment is unavailable"),
            }
        };
        reply.headers_mut().insert(
            header::VARY,
            HeaderValue::from_static("Cookie, Authorization"),
        );
        Ok(reply)
    }
}

fn forbidden(message: &str) -> Reply {
    json_reply(
        403,
        &json!({"success": false, "error": {"code": "FORBIDDEN", "message": message}}),
    )
}
