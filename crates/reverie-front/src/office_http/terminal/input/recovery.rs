use super::{BUSY, CHANGED, HELD, input_reply};
use crate::office_http::{Office, Problem, Reply, read_json};
use hyper::{Request, body::Incoming};
use reverie_contracts::terminal_api::{
    InputHoldState, ReleaseTerminalInput, TerminalInputHold, valid_input_operation_id,
};
use reverie_host::{
    tmux_input::{BufferName, revoke_staged_input},
    tmux_observation::office_socket_name,
};
use reverie_store::terminal_receipts::{self, InputFlight, InputHold, Reservation};

const OPERATION: Problem = Problem::new(400, "Expected the original input operation ID");
const STALE: Problem = Problem::new(409, "This input hold changed. Read the current hold");

impl Office {
    pub(super) async fn input_hold(
        &self,
        id: String,
        token: Option<&str>,
        release: bool,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        self.recovery_selection(&id).await?;
        if !release {
            let hold = self.read_input_hold(&id).await?;
            self.require_mux_owner(token).await?;
            return Ok(input_reply(self.hold_view(&id, hold)));
        }
        let request: ReleaseTerminalInput = read_json(request).await?;
        if !valid_input_operation_id(&request.operation_id) {
            return Err(OPERATION);
        }
        let flight = self.input_owner.begin_input(&id).ok_or(HELD)?;
        let hold = self.read_input_hold(&id).await?;
        self.require_mux_owner(token).await?;
        if hold.last_retired.as_deref() != Some(request.operation_id.as_str()) {
            let pending = hold
                .pending
                .filter(|pending| pending.operation_id() == Some(request.operation_id.as_str()))
                .ok_or(STALE)?;
            if pending.is_attachment_input() {
                self.release_attachment_input(flight, pending).await?;
            } else if pending.is_paired_mux_input() {
                self.release_paired_mux_input(flight, token, pending)
                    .await?;
            } else if self.streams.is_none() {
                self.release_input_hold(id, token, pending).await?;
            } else {
                return Err(HELD);
            }
        }
        Ok(input_reply(TerminalInputHold {
            state: InputHoldState::Released,
            operation_id: Some(request.operation_id),
        }))
    }

    async fn read_input_hold(&self, id: &str) -> Result<InputHold, Problem> {
        let id = id.to_owned();
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                terminal_receipts::input_hold(root, &id).map_err(|_| ())
            })
            .await
            .map_err(|_| BUSY)
    }

    fn hold_view(&self, id: &str, hold: InputHold) -> TerminalInputHold {
        let state = if self.input_owner.input_active(id) {
            InputHoldState::InFlight
        } else if hold.pending.is_some() {
            InputHoldState::Held
        } else {
            InputHoldState::Clear
        };
        TerminalInputHold {
            state,
            operation_id: hold
                .pending
                .as_ref()
                .and_then(Reservation::operation_id)
                .map(str::to_owned),
        }
    }

    async fn release_attachment_input(
        &self,
        flight: InputFlight,
        pending: Reservation,
    ) -> Result<(), Problem> {
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                owner
                    .retire_attachment_input(&flight, &pending)
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| HELD)
    }

    async fn release_input_hold(
        &self,
        id: String,
        token: Option<&str>,
        pending: Reservation,
    ) -> Result<(), Problem> {
        let buffer = pending
            .operation_id()
            .and_then(BufferName::for_receipt)
            .ok_or(STALE)?;
        let selected = self.recovery_selection(&id).await?;
        let pane = self
            .confirm_recovery_pane(&id, &selected, token)
            .await?
            .ok_or(CHANGED)?;
        // Any tmux paste already queued by a prior Office needs this operation's buffer.
        // A late stage without a queued paste cannot type anything on its own.
        if !revoke_staged_input(&office_socket_name(), &buffer).await
            || !self.same_input_pane(&id, &selected, &pane, token).await
        {
            return Err(HELD);
        }
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                terminal_receipts::retire(root, &id, &pending).map_err(|_| ())
            })
            .await
            .map_err(|_| HELD)
    }

    async fn release_paired_mux_input(
        &self,
        flight: InputFlight,
        token: Option<&str>,
        pending: Reservation,
    ) -> Result<(), Problem> {
        let buffer = pending
            .operation_id()
            .and_then(BufferName::for_receipt)
            .ok_or(STALE)?;
        if !revoke_staged_input(&office_socket_name(), &buffer).await {
            return Err(HELD);
        }
        self.require_mux_owner(token).await?;
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                owner.retire_mux_input(&flight, &pending).map_err(|_| ())
            })
            .await
            .map_err(|_| HELD)
    }
}
