//! Node transport for the installed Rust phone-mode store.
use napi_derive::napi;
use reverie_store::phone_modes::{Mode, PhoneModes};

#[napi]
pub struct OfficePhoneModes {
    modes: PhoneModes,
}

#[napi]
impl OfficePhoneModes {
    #[napi(constructor)]
    pub fn new(root: Option<String>) -> Self {
        Self {
            modes: PhoneModes::new(root.map(Into::into)),
        }
    }

    #[napi(getter)]
    pub fn held(&self) -> bool {
        self.modes.held()
    }

    #[napi]
    pub fn reload(&mut self, now: f64) -> napi::Result<()> {
        self.modes.reload(now).map_err(error)
    }

    #[napi]
    pub fn status(&self, id: String, fallback: String, now: f64) -> napi::Result<String> {
        serde_json::to_string(&self.modes.status(&id, now, mode(&fallback)?)).map_err(error)
    }

    #[napi]
    pub fn set(&mut self, id: String, value: String, duration: f64, now: f64) -> napi::Result<()> {
        self.modes
            .set(&id, mode(&value)?, duration, now)
            .map_err(error)
    }

    #[napi]
    pub fn prefer(&mut self, id: String, value: String, now: f64) -> napi::Result<()> {
        self.modes.prefer(&id, mode(&value)?, now).map_err(error)
    }
}

fn mode(value: &str) -> napi::Result<Mode> {
    Mode::parse(value).ok_or_else(|| napi::Error::from_reason("Unknown phone mode"))
}

fn error(failure: impl std::fmt::Display) -> napi::Error {
    napi::Error::from_reason(failure.to_string())
}
