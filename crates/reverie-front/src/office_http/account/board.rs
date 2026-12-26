//! Keep the authenticated primary owner live through the native Board write.
use super::{Accounts, CHANGED, CurrentStatus, Problem, now_ms, signin, store};
use crate::office_http::board::board_error;
use reverie_contracts::{board_issues::BoardError, board_state::Author};
use reverie_owner_sessions::OfficeSessions;
use reverie_store::{
    StoreError,
    board::{self, Change, Writer},
    owner_account::office_identity::{Role, primary_profile, signin::Candidate},
};
use std::path::Path;
use tokio::sync::MutexGuard;

/// The owner's browser session as the writer of one Board change.
struct Owner<'a> {
    accounts: &'a Accounts,
    browser: &'a CurrentStatus,
    candidate: &'a Candidate,
    /// The change records the owner's display name.
    named: bool,
}

impl<'a> Writer for Owner<'a> {
    type Credential = MutexGuard<'a, OfficeSessions>;

    fn admit(&self) -> Option<Self::Credential> {
        self.accounts.commit_session(self.browser, self.candidate)
    }

    fn live(&self, sessions: &Self::Credential) -> bool {
        sessions.browser_is_live(&self.browser.ticket, now_ms())
            && signin::current(&self.accounts.root, self.browser.scope.clone()).is_ok_and(
                |current| current.is_some_and(|current| self.candidate.unchanged(&current)),
            )
    }

    fn author(&self, root: &Path) -> Result<Author, StoreError> {
        let name = if self.named {
            primary_profile(root)?.name
        } else {
            None
        };
        Ok(Author::owner(
            name.unwrap_or_else(|| "owner".encode_utf16().collect()),
        ))
    }

    fn lost(&self) -> BoardError {
        BoardError::new(401, "Sign in first")
    }
}

impl Accounts {
    pub(in crate::office_http) fn write_board_change(
        &self,
        browser: CurrentStatus,
        change: Change<'_>,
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
        let owner = Owner {
            accounts: self,
            browser: &browser,
            candidate: &candidate,
            named: change.needs_name(),
        };
        board::write_change(&self.root, change, target, now_ms(), &owner).map_err(board_error)
    }
}
