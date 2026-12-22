//! Paired Office transport for retained Docker metadata.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_contracts::{
    boxed_worker_fingerprint::{Inspection, Invalid, Spelling, Subject},
    js_json::{self, Value},
};

#[napi(object, object_to_js = false)]
pub struct OfficeBoxedFingerprintSubject {
    pub employee: String,
    pub session: String,
    pub deployment: String,
    pub boxed: bool,
}

impl OfficeBoxedFingerprintSubject {
    fn subject(&self) -> Subject<'_> {
        Subject {
            employee: &self.employee,
            session: &self.session,
            deployment: &self.deployment,
            boxed: self.boxed,
        }
    }
}

#[napi]
pub fn office_boxed_storage_mounts(wire: String) -> Result<String> {
    let row = Inspection::read(&wire).map_err(refusal)?;
    Ok(encoded(&row.storage()))
}

#[napi]
pub fn office_boxed_mount_configuration(wire: String) -> Result<String> {
    let row = Inspection::read(&wire).map_err(refusal)?;
    Ok(encoded(&row.placement().map_err(refusal)?))
}

#[napi]
pub fn office_boxed_original(wire: String, scope: OfficeBoxedFingerprintSubject) -> Result<String> {
    let row = Inspection::read(&wire).map_err(refusal)?;
    Ok(encoded(&row.original(&scope.subject()).map_err(refusal)?))
}

#[napi]
pub fn office_boxed_historical_dns(
    wire: String,
    scope: OfficeBoxedFingerprintSubject,
    expected: String,
) -> Result<Vec<String>> {
    let row = Inspection::read(&wire).map_err(refusal)?;
    let expected =
        js_json::parse_unique(&expected, 128).map_err(|_| refusal(Invalid::Inspection))?;
    Ok(row
        .matching(&scope.subject(), &expected)
        .map_err(refusal)?
        .map(|spelling: Spelling| spelling.nulled().map(str::to_owned).collect())
        .unwrap_or_default())
}

fn encoded(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}

fn refusal(error: Invalid) -> Error {
    Error::from_reason(error.code())
}
