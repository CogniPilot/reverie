//! Keep the authenticated primary owner live through the native Board write.
use super::{Accounts, CHANGED, CurrentStatus, Problem, now_ms, signin, store};
use crate::office_http::board::UNCONFIRMED;
use reverie_contracts::{board_issues::BoardError, board_state::cards::Command};
use reverie_store::{
    StoreError, board,
    owner_account::office_identity::{Role, primary_profile},
};

const UNAVAILABLE: Problem = Problem::new(503, "The committed Board is unavailable");

impl Accounts {
    pub(in crate::office_http) fn write_board_card(
        &self,
        browser: CurrentStatus,
        command: &Command,
        target: Option<&str>,
    ) -> Result<Result<String, BoardError>, Problem> {
        if browser.scope != "owner"
            || browser.restricted
            || browser.account.identity.role != Role::Owner
        {
            return Err(Problem::new(
                403,
                "Verified owner or agent session required",
            ));
        }
        let candidate = store(signin::current(&self.root, browser.scope.clone()))?
            .filter(|current| current.revision == browser.account.revision && !current.must_change)
            .ok_or(CHANGED)?;
        let name = if command.records_track() {
            primary_profile(&self.root).map_err(board_error)?.name
        } else {
            None
        }
        .unwrap_or_else(|| "owner".encode_utf16().collect());
        board::write_owner_card(
            &self.root,
            command,
            target,
            &name,
            now_ms(),
            || self.commit_session(&browser, &candidate),
            |guard| {
                guard.browser_is_live(&browser.ticket, now_ms())
                    && signin::current(&self.root, browser.scope.clone()).is_ok_and(|current| {
                        current.is_some_and(|current| candidate.unchanged(&current))
                    })
            },
        )
        .map_err(board_error)
    }
}

fn board_error(error: StoreError) -> Problem {
    if error.is_uncertain() {
        UNCONFIRMED
    } else {
        UNAVAILABLE
    }
}
