//! Shared flags for creating and editing a card. The Office validates the resulting fields.
use super::{INVALID, Result, insert, insert_nonempty};
use crate::board::{array, field, object};
use clap::Args;
use jiff::{Timestamp, civil::DateTime};
use reverie_contracts::{
    board_issues::ISSUE_STATUSES,
    js_json::{Object, Value as JsValue},
};
use serde_json::{Map, Value, json};

const BAD_TIME: (&str, &str) = (
    "invalid_card_time",
    "Use YYYY-MM-DD, YYYY-MM-DDTHH:MM, or a timestamp with an explicit UTC offset",
);

#[derive(Args)]
pub(super) struct Fields {
    /// Replace the body text.
    #[arg(long)]
    description: Option<String>,
    /// Acceptance check (repeatable; replaces the set when editing).
    #[arg(long = "accept")]
    acceptance: Vec<String>,
    /// Link (repeatable; replaces the set when editing).
    #[arg(long = "link")]
    links: Vec<String>,
    /// Employee ID or unambiguous display name.
    #[arg(long)]
    owner: Option<String>,
    /// Current status to set.
    #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(ISSUE_STATUSES))]
    status: Option<String>,
    /// Why the issue is blocked or wontdo. An empty string clears the reason.
    #[arg(long)]
    reason: Option<String>,
    /// Start time. Date-only values start at 07:00 in the company timezone.
    #[arg(long)]
    start: Option<String>,
    /// End time. Date-only values end at 22:00 in the company timezone.
    #[arg(long)]
    end: Option<String>,
    /// Timeline precision.
    #[arg(long, value_parser = ["hour", "day"])]
    scale: Option<String>,
    /// Save only if the Board is still at this revision.
    #[arg(long, value_parser = clap::value_parser!(u64).range(..=9_007_199_254_740_991))]
    if_rev: Option<u64>,
}

impl Fields {
    pub(super) fn needs_context(&self) -> bool {
        self.owner.is_some()
            || [&self.start, &self.end]
                .into_iter()
                .flatten()
                .any(|value| value.parse::<Timestamp>().is_err())
    }

    pub(super) fn body(&self, context: Option<&Object>) -> Result<Map<String, Value>> {
        let mut body = Map::new();
        insert(&mut body, "description", self.description.as_ref());
        insert_nonempty(&mut body, "acceptance", &self.acceptance);
        if !self.links.is_empty() {
            body.insert(
                "links".into(),
                json!(
                    self.links
                        .iter()
                        .map(|url| json!({"url":url}))
                        .collect::<Vec<_>>()
                ),
            );
        }
        let owner = self
            .owner
            .as_deref()
            .map(|name| member(context, name))
            .transpose()?;
        insert(&mut body, "owner", owner);
        insert(&mut body, "status", self.status.as_ref());
        insert(&mut body, "reason", self.reason.as_ref());
        insert(&mut body, "scale", self.scale.as_ref());
        insert(&mut body, "ifRev", self.if_rev);
        let zone = context.and_then(|context| field(context, "timeZone"));
        for (key, value, clock) in [("start", &self.start, "07:00"), ("end", &self.end, "22:00")] {
            let time = value
                .as_deref()
                .map(|value| millis(value, clock, zone.as_deref()))
                .transpose()?;
            insert(&mut body, key, time);
        }
        Ok(body)
    }
}

fn member(context: Option<&Object>, name: &str) -> Result<String> {
    let roster = context
        .and_then(|context| array(context, "roster"))
        .ok_or(INVALID)?;
    let wanted = name.trim().to_lowercase();
    let mut matches = roster.iter().filter_map(object).filter_map(|row| {
        let id = exact_text(row, "id")?;
        let same_name = exact_text(row, "name").is_some_and(|label| label.to_lowercase() == wanted);
        (id == name || same_name).then_some(id)
    });
    match (matches.next(), matches.next()) {
        (Some(id), None) => Ok(id),
        (Some(_), Some(_)) => Err((
            "ambiguous_owner",
            "More than one employee has that name. Use the exact employee ID.",
        )),
        _ => Err((
            "unknown_owner",
            "No visible employee matches that name or ID",
        )),
    }
}

fn exact_text(row: &Object, field: &str) -> Option<String> {
    let JsValue::String(text) = row.get(field)? else {
        return None;
    };
    String::from_utf16(text).ok()
}

fn millis(value: &str, clock: &str, zone: Option<&str>) -> Result<u64> {
    let stamp = match value.parse::<Timestamp>() {
        Ok(stamp) => stamp,
        Err(_) => local_timestamp(value, clock, zone)?,
    };
    u64::try_from(stamp.as_millisecond()).map_err(|_| BAD_TIME)
}

fn local_timestamp(value: &str, clock: &str, zone: Option<&str>) -> Result<Timestamp> {
    let wall: DateTime = if value.len() == 10 {
        format!("{value}T{clock}").parse()
    } else if value.len() == 16 {
        value.parse()
    } else {
        return Err(BAD_TIME);
    }
    .map_err(|_| BAD_TIME)?;
    let zone = zone.and_then(reverie_time_zone::load_zone).ok_or((
        "invalid_company_timezone",
        "The Office did not return an available company timezone",
    ))?;
    // Run the two-offset conversion used by Board date fields at DST transitions.
    let utc: Timestamp = wall
        .to_zoned(jiff::tz::TimeZone::UTC)
        .map_err(|_| BAD_TIME)?
        .timestamp();
    let first = offset_wall(utc, zone.to_offset(utc))?;
    offset_wall(utc, zone.to_offset(first))
}

fn offset_wall(wall: Timestamp, offset: jiff::tz::Offset) -> Result<Timestamp> {
    wall.checked_sub(jiff::SignedDuration::from_secs(i64::from(offset.seconds())))
        .map_err(|_| BAD_TIME)
}
