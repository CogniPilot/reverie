use reverie_contracts::terminal_lane_v1::{
    Number,
    session_graph::{UsageDelta, UsageReply, UsageRequest},
};
use reverie_core::session_usage::SessionUsage;

pub(super) fn dispatch(usage: &mut SessionUsage, request: UsageRequest) -> UsageReply {
    match request {
        UsageRequest::Read => {
            let totals = usage.totals();
            return UsageReply::Read {
                input_tokens: totals.input_tokens.into(),
                output_tokens: totals.output_tokens.into(),
                total_cost: totals.total_cost.into(),
                total_tokens: totals.tokens().into(),
                pending: usage.daily_delta().map(|delta| UsageDelta {
                    input_tokens: delta.input_tokens.into(),
                    output_tokens: delta.output_tokens.into(),
                }),
            };
        }
        UsageRequest::ClearTokens => usage.clear_tokens(),
        UsageRequest::ObserveTranscript { input, output } => {
            usage.observe_transcript(input.map(Number::value), output.map(Number::value))
        }
        UsageRequest::ObserveResultCost { cost } => usage.observe_result_cost(cost.value()),
        UsageRequest::FinishPrompt { cost } => {
            return UsageReply::Finished {
                cost: usage.finish_prompt(cost.map(Number::value)).into(),
            };
        }
        UsageRequest::ObserveStatus { text } => {
            let result = usage.observe_status(&String::from_utf16_lossy(&text));
            return UsageReply::Status {
                updated: result.unwrap_or(false),
                warning: result.err().map(|warning| warning.message()),
            };
        }
    }
    UsageReply::Done
}
