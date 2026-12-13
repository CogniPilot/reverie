//! Bounded private request from the plan sampler.
use reverie_contracts::{
    plan_burn_v1, plan_forecast_v1,
    plan_usage_history_v1::{MAX_FILE_BYTES, MAX_REQUEST_BYTES, Reply, Request, Sample},
    subscription_profiles_v1::{Refusal, Response},
};
use reverie_core::{
    plan_burn,
    plan_pace::{self, ForecastInput, UsageWindow, WeeklyWindow},
};

pub fn refresh(raw: &[u8]) -> Result<Response, Refusal> {
    if raw.len() > MAX_REQUEST_BYTES {
        return Err(Refusal::RequestBound);
    }
    let mut request: Request = serde_json::from_slice(raw).map_err(|_| Refusal::RequestSchema)?;
    let now = request.at.as_f64().ok_or(Refusal::RequestSchema)?;
    let forecasts = std::mem::take(&mut request.forecasts);
    let history_report = reverie_store::plan_usage_history::refresh(request);
    let forecasts = forecasts
        .into_iter()
        .map(|projection| {
            let samples = history_report
                .history
                .as_ref()
                .and_then(|history| history.get(&projection.account))
                .map_or(&[][..], Vec::as_slice);
            let receipt = forecast(&projection, samples, now);
            (projection.account, receipt)
        })
        .collect();
    let body = serde_json::to_vec(&Reply {
        history_report,
        forecasts,
    })
    .map_err(|_| Refusal::ResponseBound)?;
    if body.len() > 2 * MAX_FILE_BYTES + 1024 {
        return Err(Refusal::ResponseBound);
    }
    Ok(Response { status: 200, body })
}

fn forecast(
    request: &plan_forecast_v1::Request,
    samples: &[Sample],
    now: f64,
) -> plan_forecast_v1::Receipt {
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
    let (agent_burn, burn_cache) = request.burn.as_ref().map_or((None, None), |input| {
        let (report, cache) = agent_burn(input, &request.label, &samples, result.window, now);
        (Some(report), Some(cache))
    });
    let conversion = agent_burn.as_ref().map_or_else(
        || plan_burn::prior_conversion(&request.label).into(),
        |report| report.conversion,
    );
    plan_forecast_v1::Receipt {
        pace: result.into(),
        saved_reading_at: saved.map(|sample| sample.at),
        points,
        conversion,
        agent_burn,
        burn_cache,
    }
}

fn agent_burn(
    request: &plan_burn_v1::Request,
    label: &str,
    usage: &[plan_pace::Sample],
    window: WeeklyWindow,
    now: f64,
) -> (plan_burn_v1::Report, plan_burn_v1::Cache) {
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
    let cache = burn.check.into();
    (burn.into(), cache)
}

fn forecast_sample(sample: &Sample) -> Option<plan_pace::Sample> {
    Some(plan_pace::Sample {
        at: sample.at.as_f64()?,
        weekly: sample.weekly.as_f64()?,
        reset_at: sample.reset_at.as_ref().and_then(|reset| reset.as_f64()),
        misattributed: sample.misattributed.unwrap_or_default(),
    })
}
