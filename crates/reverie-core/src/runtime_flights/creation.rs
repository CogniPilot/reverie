//! Process-local admission for a single internal session creation request.

#[derive(Clone, Copy)]
pub enum CreationKind {
    Session,
    DeferredQuickStart,
}

impl CreationKind {
    fn path(self) -> &'static str {
        match self {
            Self::Session => "/api/sessions",
            Self::DeferredQuickStart => "/api/quick-start",
        }
    }
}

enum State {
    Ready,
    Claimed,
    Closed,
}

pub struct CreationEvidence<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub route: &'a str,
    pub owner: Option<&'a [u16]>,
    pub payload_matches: bool,
    pub same_request: bool,
}

pub struct CreationAdmission {
    kind: CreationKind,
    owner: Option<Vec<u16>>,
    state: State,
}

impl CreationAdmission {
    pub fn new(kind: CreationKind, owner: Option<Vec<u16>>) -> Self {
        Self {
            kind,
            owner,
            state: State::Ready,
        }
    }

    pub fn deferred(&self) -> bool {
        matches!(self.kind, CreationKind::DeferredQuickStart)
    }

    pub fn claim(&mut self, evidence: &CreationEvidence<'_>) -> bool {
        if !matches!(self.state, State::Ready) || !self.matches(evidence) {
            return false;
        }
        self.state = State::Claimed;
        true
    }

    pub fn current(&self, evidence: &CreationEvidence<'_>) -> bool {
        matches!(self.state, State::Claimed) && evidence.same_request && self.matches(evidence)
    }

    pub fn close(&mut self) {
        self.state = State::Closed;
    }

    fn matches(&self, evidence: &CreationEvidence<'_>) -> bool {
        let path = self.kind.path();
        evidence.method == "POST"
            && evidence.url == path
            && evidence.route == path
            && evidence.owner == self.owner.as_deref()
            && evidence.payload_matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_admission_binds_one_exact_quick_start_request() {
        let owner = [0xd800];
        let mut admission =
            CreationAdmission::new(CreationKind::DeferredQuickStart, Some(owner.to_vec()));
        let mut evidence = CreationEvidence {
            method: "POST",
            url: "/api/quick-start",
            route: "/api/quick-start",
            owner: Some(&owner),
            payload_matches: true,
            same_request: false,
        };
        assert!(admission.deferred());
        assert!(!admission.current(&evidence));
        evidence.owner = None;
        assert!(!admission.claim(&evidence));
        evidence.owner = Some(&owner);
        evidence.route = "/api/sessions";
        assert!(!admission.claim(&evidence));
        evidence.route = evidence.url;
        evidence.payload_matches = false;
        assert!(!admission.claim(&evidence));
        evidence.payload_matches = true;
        assert!(admission.claim(&evidence));
        assert!(!admission.current(&evidence));
        evidence.same_request = true;
        assert!(admission.current(&evidence));
        assert!(!admission.claim(&evidence));
        admission.close();
        assert!(!admission.current(&evidence));
        assert!(!admission.claim(&evidence));
    }

    #[test]
    fn ordinary_creation_cannot_be_reused_as_a_quick_start() {
        let mut admission = CreationAdmission::new(CreationKind::Session, None);
        let mut evidence = CreationEvidence {
            method: "POST",
            url: "/api/quick-start",
            route: "/api/quick-start",
            owner: None,
            payload_matches: true,
            same_request: true,
        };
        assert!(!admission.deferred());
        assert!(!admission.claim(&evidence));
        evidence.url = "/api/sessions?probe=1";
        evidence.route = "/api/sessions";
        assert!(!admission.claim(&evidence));
        evidence.url = evidence.route;
        assert!(admission.claim(&evidence));
        evidence.method = "GET";
        assert!(!admission.current(&evidence));
    }
}
