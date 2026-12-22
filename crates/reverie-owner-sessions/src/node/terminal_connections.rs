//! The console keeps socket handles while Rust tracks terminal connection slots.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::terminal_connections::Registry;

#[napi(object)]
pub struct OfficeTerminalConnectionAdmission {
    pub id: String,
    pub replaced: Option<String>,
}

#[napi]
#[derive(Default)]
pub struct OfficeTerminalConnections {
    registry: Registry,
}

#[napi]
impl OfficeTerminalConnections {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn register(
        &mut self,
        session: Utf16String,
        client: Option<Utf16String>,
    ) -> Option<OfficeTerminalConnectionAdmission> {
        let admitted = self
            .registry
            .register(session.to_vec(), client.map(|client| client.to_vec()))?;
        Some(OfficeTerminalConnectionAdmission {
            id: admitted.id.to_string(),
            replaced: admitted.replaced.map(|id| id.to_string()),
        })
    }

    #[napi]
    pub fn unregister(&mut self, session: Utf16String, id: String) {
        if let Ok(id) = id.parse() {
            self.registry.unregister(&session, id);
        }
    }

    #[napi]
    pub fn count(&self, session: Utf16String) -> u32 {
        self.registry.count(&session) as u32
    }
}
