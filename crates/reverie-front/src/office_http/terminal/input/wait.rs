//! One terminal submission and its fresh provider observation.
use super::{
    DeliveryReply, HELD, Office, OwnedSemaphorePermit, Payload, Problem, Reply, input_reply,
    receipt_view,
};
use crate::office_http::terminal::provider_events::Options;
use reverie_contracts::terminal_api::{TerminalSignalWait, WAIT_SUBMIT_GRACE_SECONDS};
use reverie_store::terminal_receipts::State;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;

pub(super) struct Send {
    pub(super) id: String,
    pub(super) payload: Payload,
    pub(super) options: Options,
}

impl Office {
    pub(super) async fn submit_and_wait(
        self: &Arc<Self>,
        request: Send,
        token: Option<&str>,
        permit: OwnedSemaphorePermit,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        let armed = self
            .arm_provider_wait(&request.id, request.options, token)
            .await?;
        let response_budget = armed.budget() + Duration::from_secs(WAIT_SUBMIT_GRACE_SECONDS);
        let _ = long_response.try_send(response_budget);
        let (dispatch, start) = armed.for_dispatch();
        let tag = request.payload.tag.clone();
        let delivery = self.start_terminal_delivery(
            request.id,
            token,
            request.payload,
            permit,
            Some(dispatch),
        );
        let observed = armed.after_dispatch(self, token, start);
        let (sent, observed) = join_delivery(delivery, observed).await?;
        let DeliveryReply::Confirmed { duplicate } = sent else {
            return Err(HELD);
        };
        self.require_mux_owner(token).await?;
        Ok(input_reply(json!({
            "sessionId": observed.session_id,
            "delivered": true,
            "duplicate": duplicate,
            "receipt": receipt_view(&tag, State::Confirmed, false),
            "wait": observed.wait,
        })))
    }
}

async fn join_delivery(
    delivery: impl Future<Output = Result<DeliveryReply, Problem>>,
    observed: impl Future<Output = Result<TerminalSignalWait, Problem>>,
) -> Result<(DeliveryReply, TerminalSignalWait), Problem> {
    tokio::pin!(delivery, observed);
    // A refusal releases the subscription immediately. A provider observation
    // can be ready before the composer receipt has been confirmed.
    tokio::select! {
        sent = &mut delivery => Ok((sent?, observed.await?)),
        signal = &mut observed => Ok((delivery.await?, signal?)),
    }
}
