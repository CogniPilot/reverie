//! Bridge the paired Office's terminal capture to the native usage reader.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::provider_usage::{self, ScreenUsage};
use reverie_core::{plan_limits::Window, terminal_composer::admission::LimitSurface};

#[napi(object)]
pub struct UsageLimitDetection {
    pub reset_at: f64,
    pub matched: Utf16String,
}

#[napi]
pub fn office_usage_limit_pause(clean: Utf16String, now: f64) -> Option<UsageLimitDetection> {
    let limit = provider_usage::reset(&clean, now)?;
    Some(UsageLimitDetection {
        reset_at: limit.at as f64,
        matched: limit.matched.to_vec().into(),
    })
}

#[napi(object)]
pub struct ModelLimitReading {
    pub family: String,
    pub reset_at: Option<f64>,
    pub surface: String,
}

#[napi(object)]
pub struct AccountLimitReading {
    pub window: String,
    pub reset_at: f64,
}

#[napi]
pub fn office_provider_model_family(word: String) -> Option<&'static str> {
    reverie_core::provider_usage::model_family(&word)
}

#[napi]
pub fn office_provider_model_limit(screen: Utf16String, now: f64) -> Option<ModelLimitReading> {
    let limit = provider_usage::model_limit(&screen, now)?;
    Some(ModelLimitReading {
        family: limit.family.into(),
        reset_at: limit.reset_at.map(|at| at as f64),
        surface: match limit.surface {
            Some(LimitSurface::Menu) => "menu",
            Some(LimitSurface::Footer) => "footer",
            None => "notice",
        }
        .into(),
    })
}

#[napi]
pub fn office_provider_account_limit(screen: Utf16String, now: f64) -> Option<AccountLimitReading> {
    let limit = provider_usage::account_limit(&screen, now)?;
    Some(AccountLimitReading {
        window: match limit.window {
            Some(Window::Weekly) => "weekly",
            Some(Window::FiveHour) => "five-hour",
            None => "unnamed",
        }
        .into(),
        reset_at: limit.reset_at,
    })
}

#[napi]
pub fn office_provider_screen_usage(screen: Utf16String, now: f64) -> &'static str {
    match provider_usage::screen_usage(&screen, now) {
        ScreenUsage::Limit => "limit",
        ScreenUsage::ExtraUsage => "extra-usage",
        ScreenUsage::Clear => "clear",
    }
}

#[napi]
pub fn office_provider_bottom_rows(screen: Utf16String) -> Utf16String {
    reverie_core::plan_fallback::bottom_rows(&screen).into()
}
