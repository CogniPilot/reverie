use super::{CHANGED, UNAVAILABLE, route_id, session_id};
use crate::office_http::{Office, Problem, Reply, json_reply, read_json};
use hyper::{Method, Request, Uri, body::Incoming};
use reverie_contracts::terminal_api::{RESIZE_SUFFIX, ResizeRequest, ResizeResponse};
use reverie_host::tmux_observation::{office_socket_name, pane_dimensions, start_resize};

pub(in crate::office_http) fn resize_id<'a>(method: &Method, uri: &'a Uri) -> Option<&'a str> {
    if method != Method::POST {
        return None;
    }
    route_id(uri, RESIZE_SUFFIX)
}

impl Office {
    pub(in crate::office_http) async fn resize_terminal(
        &self,
        raw_id: &str,
        same_origin: bool,
        token: Option<&str>,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        if !same_origin {
            return Err(Problem::ORIGIN);
        }
        self.require_mux_owner(token).await?;
        let id = session_id(raw_id)?;
        let _permit = self
            .terminals
            .requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| UNAVAILABLE)?;
        let resize = read_json::<ResizeRequest>(request).await?;
        let desired = resize
            .dimensions()
            .ok_or(Problem::new(400, "Invalid terminal dimensions"))?;
        let selected = self.recovery_selection(&id).await?;
        let binding = selected.binding().ok_or(CHANGED)?;
        let registration = self.terminal_registration(&id, binding)?;
        let pane = self
            .confirm_recovery_pane(&id, &selected, token)
            .await?
            .ok_or(CHANGED)?;
        let socket = office_socket_name();
        let current = pane_dimensions(&socket, &pane.pane).await.ok_or(CHANGED)?;
        if desired.needs_resize(current, resize.force) {
            self.require_mux_owner(token).await?;
            let issued = {
                let recovery = self.terminals.recovery.lock().await;
                self.confirm_terminal_registration(&id, binding, registration.as_ref())?;
                recovery
                    .panes
                    .input(&id, &pane)
                    .and_then(|_| start_resize(&socket, &pane.pane, desired))
            }
            .ok_or(CHANGED)?;
            if !issued.confirmed().await {
                return Err(CHANGED);
            }
        }
        let actual = pane_dimensions(&socket, &pane.pane).await.ok_or(CHANGED)?;
        if self
            .confirm_recovery_pane(&id, &selected, token)
            .await?
            .as_ref()
            != Some(&pane)
        {
            return Err(CHANGED);
        }
        self.confirm_terminal_registration(&id, binding, registration.as_ref())?;
        Ok(json_reply(200, &ResizeResponse::from(actual)))
    }
}
