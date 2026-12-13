//! Bounded private request from the plan sampler.
use reverie_contracts::{
    plan_burn_v1, plan_forecast_v1,
    plan_usage_history_v1::{MAX_FILE_BYTES, MAX_REQUEST_BYTES, Reply, Request, Sample},
    subscription_profiles_v1::{Provider, Refusal, Response},
};
use reverie_core::{
    plan_burn,
    plan_pace::{self, ForecastInput, SuggestionPriority, UsageWindow, WeeklyWindow},
};
use std::collections::BTreeMap;

pub fn refresh(raw: &[u8]) -> Result<Response, Refusal> {
    if raw.len() > MAX_REQUEST_BYTES {
        return Err(Refusal::RequestBound);
    }
    let mut request: Request = serde_json::from_slice(raw).map_err(|_| Refusal::RequestSchema)?;
    let now = request.at.as_f64().ok_or(Refusal::RequestSchema)?;
    let forecasts = std::mem::take(&mut request.forecasts);
    let move_request = request.move_impact.take();
    let history_report = reverie_store::plan_usage_history::refresh(request);
    let projections: Vec<_> = forecasts
        .into_iter()
        .map(|projection| {
            let samples = history_report
                .history
                .as_ref()
                .and_then(|history| history.get(&projection.account))
                .map_or(&[][..], Vec::as_slice);
            forecast(projection, samples, now)
        })
        .collect();
    let move_impact = move_request.and_then(|request| move_impact(request, &projections, now));
    let suggestions = suggestions(&projections);
    let forecasts = projections
        .into_iter()
        .map(|plan| (plan.id, plan.receipt))
        .collect();
    let body = serde_json::to_vec(&Reply {
        history_report,
        forecasts,
        move_impact,
        suggestions,
    })
    .map_err(|_| Refusal::ResponseBound)?;
    if body.len() > 2 * MAX_FILE_BYTES + 1024 {
        return Err(Refusal::ResponseBound);
    }
    Ok(Response { status: 200, body })
}

struct ProjectedAccount {
    id: String,
    label: String,
    provider: Option<Provider>,
    suggestion: Option<SuggestionPriority>,
    conversion: plan_burn::Conversion,
    receipt: plan_forecast_v1::Receipt,
}

fn forecast(request: plan_forecast_v1::Request, samples: &[Sample], now: f64) -> ProjectedAccount {
    let samples: Vec<_> = samples.iter().filter_map(forecast_sample).collect();
    let saved = (request.allow_saved_reading && request.seven_day.is_none())
        .then(|| samples.iter().rfind(|sample| !sample.misattributed))
        .flatten();
    let weekly = request.seven_day.as_ref().map(Into::into).or_else(|| {
        saved.map(|sample| UsageWindow {
            used_percent: Some(sample.weekly),
            reset_at: sample.reset_at.filter(|reset| *reset > now),
        })
    });
    let result = plan_pace::forecast(&ForecastInput {
        signed_in: request.signed_in,
        five_hour: request.five_hour.as_ref().map(Into::into),
        seven_day: weekly,
        samples: &samples,
        banked_expiry: request.banked_expiry,
        now,
    });
    let points = request.include_points.then(|| {
        plan_pace::history_points(&samples, result.window)
            .into_iter()
            .map(Into::into)
            .collect()
    });
    let measured = request
        .burn
        .as_ref()
        .map(|input| agent_burn(input, &request.label, &samples, result.window, now));
    let conversion = measured.as_ref().map_or_else(
        || plan_burn::prior_conversion(&request.label),
        |measured| measured.conversion,
    );
    let (agent_burn, burn_cache) = measured.map_or((None, None), |measured| {
        (Some(measured.report), Some(measured.cache))
    });
    ProjectedAccount {
        id: request.account,
        label: request.label,
        provider: request.provider,
        suggestion: result.suggestion_priority(),
        conversion,
        receipt: plan_forecast_v1::Receipt {
            pace: result.into(),
            saved_reading_at: saved.map(|sample| sample.at),
            points,
            agent_burn,
            burn_cache,
        },
    }
}

fn suggestions(plans: &[ProjectedAccount]) -> BTreeMap<&'static str, String> {
    [Provider::Anthropic, Provider::Openai]
        .into_iter()
        .filter_map(|provider| {
            let picked = plans
                .iter()
                .filter(|plan| plan.provider == Some(provider))
                .filter_map(|plan| Some((plan.suggestion?, &plan.id)))
                .min_by(|(a, _), (b, _)| a.compare(*b))?;
            Some((provider.as_str(), picked.1.clone()))
        })
        .collect()
}

struct Measurement {
    report: plan_burn_v1::Report,
    cache: plan_burn_v1::Cache,
    conversion: plan_burn::Conversion,
}

fn agent_burn(
    request: &plan_burn_v1::Request,
    label: &str,
    usage: &[plan_pace::Sample],
    window: WeeklyWindow,
    now: f64,
) -> Measurement {
    let samples: Vec<Vec<_>> = request
        .sessions
        .iter()
        .map(|session| {
            session
                .costs
                .iter()
                .filter_map(plan_burn_v1::Cost::sample)
                .collect()
        })
        .collect();
    let sessions: Vec<_> = request
        .sessions
        .iter()
        .zip(&samples)
        .map(|(session, costs)| plan_burn::Session {
            id: &session.id,
            name: &session.name,
            costs,
        })
        .collect();
    let burn = plan_burn::measure(
        &plan_burn::Input {
            label,
            usage,
            sessions: &sessions,
            window,
            now,
        },
        request.cached.map(Into::into),
    );
    Measurement {
        cache: burn.check.into(),
        conversion: burn.conversion,
        report: burn.into(),
    }
}

fn move_impact(
    request: plan_forecast_v1::MoveRequest,
    projections: &[ProjectedAccount],
    now: f64,
) -> Option<plan_forecast_v1::MoveReceipt> {
    let to = projections.iter().find(|plan| plan.id == request.to_id)?;
    let (from, rate) = projections.iter().find_map(|plan| {
        let rate = plan
            .receipt
            .agent_burn
            .as_ref()?
            .session_rate(&request.session_id)?;
        Some((plan, rate))
    })?;
    if from.id == to.id {
        return None;
    }
    Some(plan_forecast_v1::MoveReceipt {
        session_id: request.session_id,
        usd_per_hour: rate,
        from: move_side(from, -rate, now),
        to: move_side(to, rate, now),
    })
}

fn move_side(
    account: &ProjectedAccount,
    work_per_hour: f64,
    now: f64,
) -> plan_forecast_v1::MoveSide {
    let plan = plan_burn::MovePlan {
        used: account.receipt.pace.weekly,
        realtime_rate: account
            .receipt
            .agent_burn
            .as_ref()
            .and_then(plan_burn_v1::Report::reported_rate),
        steady_rate: account.receipt.pace.burn_per_hour,
        conversion: account.conversion,
        budget_stop: account.receipt.pace.budget_stop,
    };
    plan_forecast_v1::MoveSide {
        id: account.id.clone(),
        label: account.label.clone(),
        conversion: account.conversion.into(),
        projection: plan_burn::project_move(plan, work_per_hour, now).into(),
    }
}

fn forecast_sample(sample: &Sample) -> Option<plan_pace::Sample> {
    Some(plan_pace::Sample {
        at: sample.at.as_f64()?,
        weekly: sample.weekly.as_f64()?,
        reset_at: sample.reset_at.as_ref().and_then(|reset| reset.as_f64()),
        misattributed: sample.misattributed.unwrap_or_default(),
    })
}
