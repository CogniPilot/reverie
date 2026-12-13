//! Bounded, side-effect-free plan destination assessment.
use reverie_contracts::{
    plan_fallback_v1::{MAX_BYTES, Reply, Request},
    plan_rebalance_v1::{Request as Rebalance, move_order},
    subscription_profiles_v1::{Refusal, Response},
};
use reverie_core::plan_fallback::{Candidate, Policy, decide};

pub fn assess(raw: &[u8]) -> Result<Response, Refusal> {
    if raw.len() > MAX_BYTES {
        return Err(Refusal::RequestBound);
    }
    let request: Request = serde_json::from_slice(raw).map_err(|_| Refusal::RequestSchema)?;
    let policy: Policy = request.policy.into();
    let mut plans: Vec<Candidate<'_>> = request.plans.iter().map(Into::into).collect();
    let mut projections = None;
    let mut order = None;
    let vetoes: Vec<Option<String>>;
    match request.rebalance {
        Some(Rebalance::Project {
            policy,
            plans: views,
        }) if views.len() == plans.len() => {
            let timing = policy.at(request.now);
            projections = Some(
                views
                    .into_iter()
                    .zip(&plans)
                    .map(|(input, plan)| {
                        input.map(|input| input.project((plan.weekly, plan.five_hour), timing))
                    })
                    .collect(),
            );
        }
        Some(Rebalance::Fit {
            policy: time,
            plans: transfers,
            employees,
        }) if transfers.len() == plans.len() => {
            let timing = time.at(request.now);
            vetoes = transfers
                .into_iter()
                .zip(&plans)
                .map(|(transfer, plan)| {
                    transfer.and_then(|transfer| transfer.refusal(plan, timing, &policy))
                })
                .collect();
            for (plan, refusal) in plans.iter_mut().zip(&vetoes) {
                plan.veto = plan.veto.or(refusal.as_deref());
            }
            order = employees.as_deref().map(move_order);
        }
        Some(_) => return Err(Refusal::RequestSchema),
        None => {}
    }
    let decision = decide(
        &plans,
        request.now,
        &policy,
        request.selection.as_ref().map(Into::into),
    );
    let body = serde_json::to_vec(&Reply {
        refusals: decision
            .refusals
            .into_iter()
            .map(|reason| reason.map(Into::into))
            .collect(),
        destination: decision.destination.map(Into::into),
        projections,
        order,
    })
    .map_err(|_| Refusal::ResponseBound)?;
    if body.len() > MAX_BYTES {
        return Err(Refusal::ResponseBound);
    }
    Ok(Response { status: 200, body })
}
