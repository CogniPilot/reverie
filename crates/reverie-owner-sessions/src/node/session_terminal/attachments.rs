use super::OfficeSessionTerminal;
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_application::office_sessions::attachments;
use reverie_contracts::js_json::{self, Value};

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn claim_attachment_request(&mut self, key: Utf16String) -> bool {
        self.attachments.claim_request(key.to_vec())
    }

    #[napi]
    pub fn upsert_attachment(&mut self, row: String) -> Result<()> {
        self.attachments.upsert(parse(&row)?);
        Ok(())
    }

    #[napi]
    pub fn restore_attachments(&mut self, saved: String) -> Result<()> {
        self.attachments.restore(parse(&saved)?);
        Ok(())
    }

    #[napi]
    pub fn public_attachment_history(&self) -> String {
        encode(self.attachments.public_history())
    }

    #[napi]
    pub fn saved_attachment_history(&self) -> Option<String> {
        self.attachments.saved_history().map(encode)
    }
}

#[napi]
pub fn office_external_attachment_id(path: Utf16String, name: Utf16String) -> Utf16String {
    attachments::external_id(&path, &name).into()
}

#[napi]
pub fn office_public_attachment_row(wire: String) -> Result<String> {
    let Value::Object(row) = parse(&wire)? else {
        return Err(Error::from_reason("Expected an attachment object"));
    };
    Ok(encode(Value::Object(attachments::public_row(row))))
}

fn parse(wire: &str) -> Result<Value> {
    js_json::parse(wire, 128).map_err(|_| Error::from_reason("Invalid attachment history JSON"))
}

fn encode(value: Value) -> String {
    let mut output = String::new();
    js_json::stringify(&value, &mut output);
    output
}
