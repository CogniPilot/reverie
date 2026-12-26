//! Node transport for the native boxed runtime configuration owner.
use napi_derive::napi;
use reverie_contracts::boxed_runtime::{Configuration, decode_data};
use reverie_store::boxed_runtime::BoxedConfiguration;
use std::{fmt::Display, path::Path};

fn invalid(error: impl Display) -> napi::Error {
    napi::Error::from_reason(error.to_string())
}

#[napi]
pub fn office_parse_boxed_configuration(text: String) -> napi::Result<String> {
    Configuration::parse(&text)
        .map(|value| value.projection())
        .map_err(invalid)
}

#[napi]
pub fn office_validate_boxed_json(text: String) -> napi::Result<()> {
    decode_data(&text).map(|_| ()).map_err(invalid)
}

#[napi]
pub struct OfficeBoxedConfiguration {
    configuration: BoxedConfiguration,
}

#[napi]
impl OfficeBoxedConfiguration {
    #[napi(factory)]
    pub fn open(path: String, selected_url: Option<String>) -> napi::Result<Self> {
        BoxedConfiguration::open(Path::new(&path), selected_url)
            .map(|configuration| Self { configuration })
            .map_err(invalid)
    }

    #[napi]
    pub fn projection(&self) -> String {
        self.configuration.projection()
    }

    #[napi]
    pub fn current(&self, selected_url: Option<String>) -> bool {
        self.configuration.current(selected_url.as_deref())
    }

    #[napi]
    pub fn stamp(&self) -> String {
        self.configuration.stamp()
    }

    #[napi]
    pub fn close(&mut self) -> napi::Result<()> {
        self.configuration.close().map_err(|_| {
            napi::Error::from_reason("Boxed runtime configuration close is unconfirmed")
        })
    }
}
