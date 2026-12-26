use serde::Serialize;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) five_hour: Option<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) seven_day: Option<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) banked_resets: Option<BankedResets>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Window {
    pub(super) used_percentage: f64,
    pub(super) reset_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BankedResets {
    pub(super) available_count: f64,
    pub(super) earliest_expires_at: Option<i64>,
}

impl Usage {
    pub fn five_hour(&self) -> Option<(f64, i64)> {
        self.five_hour
            .as_ref()
            .map(|window| (window.used_percentage, window.reset_at))
    }

    pub fn seven_day(&self) -> Option<(f64, i64)> {
        self.seven_day
            .as_ref()
            .map(|window| (window.used_percentage, window.reset_at))
    }

    pub fn banked_resets(&self) -> Option<(f64, Option<i64>)> {
        self.banked_resets
            .as_ref()
            .map(|banked| (banked.available_count, banked.earliest_expires_at))
    }

    pub(super) fn has_windows(&self) -> bool {
        self.five_hour.is_some() || self.seven_day.is_some()
    }
}
