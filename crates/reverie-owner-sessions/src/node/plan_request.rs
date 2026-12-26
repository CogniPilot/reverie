//! Paired-office transport for reconciling an original approved request.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_core::plan_move::request::{
    MoveIdentity, MoveObservation, Reconciliation, RequestPhase, reconcile,
};

#[napi(object, object_to_js = false)]
pub struct OfficePlanRequestMoveIdentity {
    pub id: String,
    pub employee: String,
    pub source_session: String,
    pub target_session: Option<String>,
    pub source_account: String,
    pub target_account: String,
}

impl<'a> From<&'a OfficePlanRequestMoveIdentity> for MoveIdentity<'a> {
    fn from(identity: &'a OfficePlanRequestMoveIdentity) -> Self {
        Self {
            id: &identity.id,
            employee: &identity.employee,
            source_session: &identity.source_session,
            target_session: identity.target_session.as_deref(),
            source_account: &identity.source_account,
            target_account: &identity.target_account,
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficePlanRequestMoveObservation {
    pub identity: OfficePlanRequestMoveIdentity,
    pub phase: String,
    pub adopted_existing: bool,
    pub original_handoff_submitted: bool,
    pub source_cleanup_verified: bool,
    pub progress_changed: bool,
}

impl<'a> TryFrom<&'a OfficePlanRequestMoveObservation> for MoveObservation<'a> {
    type Error = Error;

    fn try_from(observed: &'a OfficePlanRequestMoveObservation) -> Result<Self> {
        Ok(Self {
            identity: (&observed.identity).into(),
            phase: observed.phase.parse().map_err(Error::from_reason)?,
            adopted_existing: observed.adopted_existing,
            original_handoff_submitted: observed.original_handoff_submitted,
            source_cleanup_verified: observed.source_cleanup_verified,
            progress_changed: observed.progress_changed,
        })
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanRequestReconciliation {
    pub follow: bool,
    pub phase: Option<&'static str>,
    pub error: Option<&'static str>,
    pub persist: bool,
}

#[napi]
pub fn office_reconcile_plan_request(
    phase: String,
    request: OfficePlanRequestMoveIdentity,
    observed: Option<OfficePlanRequestMoveObservation>,
) -> Result<Option<OfficePlanRequestReconciliation>> {
    let phase = match phase.as_str() {
        "recovery-required" => RequestPhase::Held,
        "executing" => RequestPhase::Executing,
        _ => {
            return Err(Error::from_reason(
                "The plan request cannot follow a move in this phase",
            ));
        }
    };
    let observed = observed
        .as_ref()
        .map(MoveObservation::try_from)
        .transpose()?;
    Ok(Some(match reconcile(phase, &(&request).into(), observed) {
        Reconciliation::Keep => return Ok(None),
        Reconciliation::MissingExecution => OfficePlanRequestReconciliation {
            follow: false,
            phase: Some("failed"),
            error: Some(
                "Execution did not start. Inspect the current session before requesting again.",
            ),
            persist: true,
        },
        Reconciliation::Follow { phase, persist } => OfficePlanRequestReconciliation {
            follow: true,
            phase: phase.map(|phase| phase.as_str()),
            error: None,
            persist,
        },
    }))
}
