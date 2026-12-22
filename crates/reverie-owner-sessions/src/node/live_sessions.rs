//! Adapt session registration slots to the console's in-process Session objects.
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_core::live_sessions::LiveSessions;

#[napi]
#[derive(Default)]
pub struct OfficeLiveSessions(LiveSessions);

#[napi(object, object_from_js = false)]
pub struct OfficeLiveSlot {
    pub slot: u32,
    pub id: Utf16String,
}

#[napi]
impl OfficeLiveSessions {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn size(&self) -> u32 {
        self.0.count().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn get(&self, id: Utf16String) -> Option<u32> {
        self.0.get(&id)
    }

    #[napi]
    pub fn register(&mut self, id: Utf16String) -> Result<u32> {
        self.0
            .register(id.to_vec())
            .ok_or_else(|| Error::from_reason("Live session registration is unavailable"))
    }

    #[napi]
    pub fn remove(&mut self, id: Utf16String) -> Option<u32> {
        self.0.remove(&id)
    }

    #[napi]
    pub fn clear(&mut self) {
        self.0.clear();
    }

    #[napi]
    pub fn next(&self, after: u32) -> Option<OfficeLiveSlot> {
        self.0.next(after).map(|(slot, id)| OfficeLiveSlot {
            slot,
            id: id.to_vec().into(),
        })
    }
}
