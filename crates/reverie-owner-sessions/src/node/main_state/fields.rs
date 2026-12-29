//! Opaque, single-use edit handles keep expected revisions out of JS numbers.
use super::OfficeStateSessions;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_store::main_state::{
    ApplicationKey, FieldCheckpoint, FieldEdit, FieldGroup, FieldRollback,
};

#[napi]
pub struct OfficeFieldEdit(Option<FieldEdit>);

#[napi]
pub struct OfficeFieldCheckpoint(Option<FieldCheckpoint>);

#[napi]
pub struct OfficeFieldRollback(Option<FieldRollback>);

fn invalid() -> napi::Error {
    napi::Error::from_reason("Application field changed or invalid selection")
}

fn field(key: &str) -> napi::Result<ApplicationKey> {
    ApplicationKey::parse(key).ok_or_else(invalid)
}

#[napi]
impl OfficeStateSessions {
    #[napi]
    pub fn read_field(
        &self,
        key: String,
        row: Option<Utf16String>,
    ) -> napi::Result<Option<String>> {
        Ok(self.1.read(field(&key)?, row.as_deref()))
    }

    #[napi]
    pub fn select_field(
        &self,
        key: String,
        row: Option<Utf16String>,
    ) -> napi::Result<OfficeFieldEdit> {
        let selection = self
            .1
            .select(field(&key)?, row.map(|id| id.to_vec()))
            .ok_or_else(invalid)?;
        Ok(OfficeFieldEdit(Some(selection)))
    }

    #[napi]
    pub fn patch_field(
        &mut self,
        edit: &mut OfficeFieldEdit,
        json: Option<String>,
    ) -> napi::Result<()> {
        self.1
            .patch(edit.0.take().ok_or_else(invalid)?, json.as_deref())
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn checkpoint_fields(&self, scope: String) -> napi::Result<OfficeFieldCheckpoint> {
        let group = match scope.as_str() {
            "config" => FieldGroup::Configuration,
            "watcher" => FieldGroup::Watcher,
            _ => return Err(invalid()),
        };
        Ok(OfficeFieldCheckpoint(Some(self.1.checkpoint(group))))
    }

    #[napi]
    pub fn seal_fields(
        &self,
        checkpoint: &mut OfficeFieldCheckpoint,
    ) -> napi::Result<OfficeFieldRollback> {
        let rollback = checkpoint
            .0
            .take()
            .and_then(|saved| self.1.seal(saved))
            .ok_or_else(invalid)?;
        Ok(OfficeFieldRollback(Some(rollback)))
    }

    #[napi]
    pub fn rollback_fields(&mut self, rollback: &mut OfficeFieldRollback) -> bool {
        rollback
            .0
            .take()
            .is_some_and(|change| self.1.rollback(change))
    }
}
