//! Issuer and live-binding custody for the installed worker request protocol.
use reverie_contracts::docker_worker_credential::{
    InvalidCredential, WorkerBinding, WorkerCredentialIssuer, token_matches_digest,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    sync::{Arc, Weak},
};

const TOKEN: &str = "x-reverie-worker-identity";
const PARENT: &str = "x-reverie-parent-session";
const FORBIDDEN: [&str; 3] = [
    "authorization",
    "x-reverie-service-token",
    "x-reverie-recovery-assertion",
];

/// Observations from the owning transport, preserving repeated names and non-scalar headers.
/// `key_current` comes from the captured instance key owner, never the HTTP client.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestEvidence {
    pub headers: Vec<(String, Option<String>)>,
    pub browser: bool,
    pub key_current: bool,
}

#[derive(PartialEq)]
enum Field<'a> {
    Absent,
    Single(&'a str),
    Invalid,
}

impl RequestEvidence {
    fn field(&self, name: &str) -> Field<'_> {
        let mut rows = self
            .headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name));
        match (rows.next(), rows.next()) {
            (None, _) => Field::Absent,
            (Some((_, Some(text))), None) => Field::Single(text),
            _ => Field::Invalid,
        }
    }

    fn token(&self) -> Option<&str> {
        if !self.key_current
            || self.browser
            || self.headers.iter().any(|(name, _)| {
                FORBIDDEN
                    .iter()
                    .any(|header| name.eq_ignore_ascii_case(header))
            })
        {
            return None;
        }
        match self.field(TOKEN) {
            Field::Single(token) if !token.is_empty() => Some(token),
            _ => None,
        }
    }
}

pub struct WorkerRequests {
    signer: WorkerCredentialIssuer,
    open: Arc<()>,
}

impl WorkerRequests {
    pub fn new(instance: String, key: &[u8]) -> Result<Self, InvalidCredential> {
        Ok(Self {
            signer: WorkerCredentialIssuer::new(instance, key)?,
            open: Arc::new(()),
        })
    }

    pub fn issue(&self, binding: &WorkerBinding) -> Result<String, InvalidCredential> {
        self.signer.issue(binding).map(|token| token.to_string())
    }

    pub fn matches_digest(
        &self,
        binding: &WorkerBinding,
        digest: &[u8; 32],
    ) -> Result<bool, InvalidCredential> {
        self.signer.matches_digest(binding, digest)
    }

    pub fn present(&self, evidence: &RequestEvidence) -> Option<WorkerRequest> {
        let token = evidence.token()?;
        let binding = self.signer.decode(token)?;
        let parent = match evidence.field(PARENT) {
            Field::Absent => false,
            Field::Single(parent) if parent == binding.session_id => true,
            _ => return None,
        };
        Some(WorkerRequest {
            open: Arc::downgrade(&self.open),
            binding,
            token_digest: Sha256::digest(token.as_bytes()).into(),
            parent,
            admitted: Cell::new(false),
            revoked: Cell::new(false),
            issuer_revoked: Cell::new(false),
        })
    }
}

/// Authenticated claims still require an exact live selection before acting.
/// Losing either issuer or binding custody is sticky for this request.
pub struct WorkerRequest {
    open: Weak<()>,
    binding: WorkerBinding,
    token_digest: [u8; 32],
    parent: bool,
    admitted: Cell<bool>,
    revoked: Cell<bool>,
    issuer_revoked: Cell<bool>,
}

impl WorkerRequest {
    pub fn binding(&self) -> &WorkerBinding {
        &self.binding
    }

    /// This comparison can identify a selected worker that is still reconnecting.
    /// It does not admit a request or recheck issuer custody.
    pub fn matches(&self, selected: &WorkerBinding) -> bool {
        &self.binding == selected
    }

    /// An already-authorized plan request may retain issuer custody while its own plan
    /// journal separately proves the permitted change in binding.
    pub fn current_issuer(&self, observe: impl FnOnce() -> Option<RequestEvidence>) -> bool {
        self.admitted.get()
            && self.check_issuer(|| observe().is_some_and(|facts| self.same_request(&facts)))
    }

    fn check_issuer(&self, matches: impl FnOnce() -> bool) -> bool {
        if self.issuer_revoked.get() {
            return false;
        }
        let open = self.open.strong_count() != 0 && matches() && self.open.strong_count() != 0;
        if !open {
            self.issuer_revoked.set(true);
        }
        !self.issuer_revoked.get()
    }

    pub fn current(
        &self,
        selected: impl FnOnce() -> Result<Option<WorkerBinding>, ()>,
        observe: impl FnOnce() -> Option<RequestEvidence>,
    ) -> bool {
        self.current_with(
            || selected().map(|value| value.as_ref().is_some_and(|binding| self.matches(binding))),
            || observe().is_some_and(|facts| self.same_request(&facts)),
        )
    }

    pub fn current_borrowed<'a>(
        &self,
        selected: impl FnOnce() -> Option<&'a WorkerBinding>,
        evidence: &RequestEvidence,
        key_current: impl FnOnce() -> bool,
    ) -> bool {
        self.current_with(
            || Ok(selected().is_some_and(|binding| self.matches(binding))),
            || key_current() && self.same_request(evidence),
        )
    }

    fn current_with(
        &self,
        selected: impl FnOnce() -> Result<bool, ()>,
        matches: impl FnOnce() -> bool,
    ) -> bool {
        if self.revoked.get() {
            return false;
        }
        let open =
            selected().is_ok_and(|binding_matches| self.check_issuer(matches) && binding_matches);
        if !open {
            self.revoked.set(true);
        }
        if self.revoked.get() {
            return false;
        }
        self.admitted.set(true);
        true
    }

    fn same_request(&self, observation: &RequestEvidence) -> bool {
        let parent = if self.parent {
            Field::Single(&self.binding.session_id)
        } else {
            Field::Absent
        };
        observation.field(PARENT) == parent
            && observation
                .token()
                .is_some_and(|token| token_matches_digest(token, &self.token_digest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTANCE: &str = "11111111-1111-4111-8111-111111111111";
    const SESSION: &str = "22222222-2222-4222-8222-222222222222";

    fn binding() -> WorkerBinding {
        WorkerBinding {
            employee_id: "33333333-3333-4333-8333-333333333333".into(),
            session_id: SESSION.into(),
            session_generation: 1,
            owner: None,
            container_id: "a".repeat(64),
            credential_id: "44444444-4444-4444-8444-444444444444".into(),
        }
    }

    fn fixture() -> (WorkerRequests, String) {
        let issuer = WorkerRequests::new(INSTANCE.into(), &[42; 32]).unwrap();
        let token = issuer.issue(&binding()).unwrap();
        (issuer, token)
    }

    fn facts(token: &str, parent: bool) -> RequestEvidence {
        let mut headers = vec![(TOKEN.into(), Some(token.into()))];
        if parent {
            headers.push((PARENT.into(), Some(SESSION.into())));
        }
        RequestEvidence {
            headers,
            browser: false,
            key_current: true,
        }
    }

    #[test]
    fn refuses_ambiguous_or_mixed_worker_evidence_and_pins_original_parent() {
        let (issuer, token) = fixture();
        for header in [
            "Authorization",
            "X-Reverie-Service-Token",
            "X-Reverie-Recovery-Assertion",
            "X-Reverie-Worker-Identity",
            "X-Reverie-Parent-Session",
        ] {
            let mut mixed = facts(&token, true);
            mixed.headers.push((header.into(), None));
            assert!(issuer.present(&mixed).is_none(), "accepted {header}");
        }
        let mut browser = facts(&token, true);
        browser.browser = true;
        assert!(issuer.present(&browser).is_none());
        let proof = issuer.present(&facts(&token, false)).unwrap();
        assert!(!proof.current_issuer(|| panic!("unselected claims acquired a continuation")));
        assert!(proof.current(|| Ok(Some(binding())), || Some(facts(&token, false))));
        assert!(!proof.current(|| Ok(Some(binding())), || Some(facts(&token, true))));
        assert!(!proof.current_issuer(|| Some(facts(&token, false))));
    }

    #[test]
    fn a_lost_selection_stays_revoked_while_the_original_issuer_can_be_rechecked() {
        let (issuer, token) = fixture();
        let proof = issuer.present(&facts(&token, true)).unwrap();
        let valid = || Some(facts(&token, true));
        assert!(proof.current(|| Ok(Some(binding())), valid));
        let mut next = binding();
        next.session_generation += 1;
        assert!(!proof.current(|| Ok(Some(next)), valid));
        assert!(!proof.current(|| panic!("revoked selection was retried"), valid));
        assert!(proof.current_issuer(valid));
        let mut changed = facts(&token, true);
        changed.key_current = false;
        assert!(!proof.current_issuer(|| Some(changed)));
        assert!(!proof.current_issuer(|| panic!("revoked issuer was retried")));
    }

    #[test]
    fn dropping_the_actual_issuer_revokes_outstanding_requests() {
        let (issuer, token) = fixture();
        let proof = issuer.present(&facts(&token, true)).unwrap();
        assert!(proof.current(|| Ok(Some(binding())), || Some(facts(&token, true))));
        assert!(!proof.current_issuer(|| {
            drop(issuer);
            Some(facts(&token, true))
        }));
        assert!(!proof.current(|| Ok(Some(binding())), || panic!("issuer was closed")));
    }
}
