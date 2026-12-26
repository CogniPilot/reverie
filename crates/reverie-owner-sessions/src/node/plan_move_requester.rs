use napi::Error;
use napi_derive::napi;
use reverie_contracts::plan_move_status::RequesterEvidence;

#[napi]
pub struct OfficePlanMoveRequesterEvidence(RequesterEvidence);

#[napi]
impl OfficePlanMoveRequesterEvidence {
    #[napi(constructor)]
    pub fn new(wire: String) -> napi::Result<Self> {
        RequesterEvidence::capture(&wire)
            .map(Self)
            .ok_or_else(|| Error::from_reason("Coherent current Docker plan binding required"))
    }

    #[napi]
    pub fn matches_subject(&self, wire: String) -> bool {
        self.0.matches_subject(&wire)
    }

    #[napi]
    pub fn matches_reservation(&self, wire: String) -> bool {
        self.0.matches_reservation(&wire)
    }

    #[napi]
    pub fn matches_journal(&self, wire: String) -> bool {
        self.0.matches_journal(&wire)
    }

    #[napi]
    pub fn matches_source_binding(&self, wire: String) -> bool {
        self.0.matches_source_binding(&wire)
    }

    #[napi]
    pub fn matches_published_binding(&self, current: String, publication: String) -> bool {
        self.0.matches_published_binding(&current, &publication)
    }

    #[napi]
    pub fn attendance_refusal(&self, wire: String, published: bool) -> Option<&'static str> {
        self.0.attendance_refusal(&wire, published)
    }

    #[napi]
    pub fn delegate_permission(&self, wire: String) -> Option<&'static str> {
        self.0.delegate_permission(&wire)
    }
}
