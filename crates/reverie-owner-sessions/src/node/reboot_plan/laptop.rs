//! Bridge the current company binding to the native reconnect pass.
use super::OfficeRebootPlan;
use napi::{
    Error, Result,
    bindgen_prelude::{Array, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::laptop_reconnect::{self, Attachment, Employee};

#[napi(object, object_to_js = false)]
pub struct OfficeLaptopBinding {
    pub id: Utf16String,
    pub owner: Option<Utf16String>,
    pub session_id: String,
    pub session_generation: f64,
    pub desired_running: bool,
    pub on_vacation: bool,
    pub binding_migration: bool,
    pub docker_binding: bool,
}

impl From<OfficeLaptopBinding> for Employee {
    fn from(value: OfficeLaptopBinding) -> Self {
        Self {
            id: value.id.to_vec(),
            owner: value.owner.map(|owner| owner.to_vec()),
            session_id: value.session_id,
            generation: value.session_generation,
            desired_running: value.desired_running,
            on_vacation: value.on_vacation,
            binding_migration: value.binding_migration,
            docker_binding: value.docker_binding,
        }
    }
}

#[napi]
pub struct OfficeLaptopAttachment(Option<Attachment>);

#[napi]
impl OfficeLaptopAttachment {
    #[napi(getter)]
    pub fn session_id(&self) -> Result<String> {
        Ok(self.active()?.session_id().to_owned())
    }

    #[napi(getter)]
    pub fn owner(&self) -> Result<Option<Utf16String>> {
        Ok(self.active()?.owner().map(|owner| owner.to_vec().into()))
    }

    #[napi]
    pub fn current(&mut self, employee: Option<OfficeLaptopBinding>) -> bool {
        self.0
            .as_mut()
            .is_some_and(|attempt| attempt.current(employee.map(Into::into)))
    }
}

impl OfficeLaptopAttachment {
    fn active(&self) -> Result<&Attachment> {
        self.0
            .as_ref()
            .ok_or_else(|| Error::from_reason("Laptop attachment already settled"))
    }
}

fn invalid_inventory() -> Error {
    Error::from_reason("The laptop manager does not provide a verified session inventory")
}

#[napi]
impl OfficeRebootPlan {
    #[napi]
    pub fn laptop_attachments(
        &mut self,
        employees: Vec<OfficeLaptopBinding>,
        now: f64,
        inventory: Option<Array>,
    ) -> Result<Vec<OfficeLaptopAttachment>> {
        let ids = inventory.ok_or_else(invalid_inventory)?;
        if ids.len() as usize > laptop_reconnect::MAX_LAPTOPS {
            return Err(invalid_inventory());
        }
        let running = (0..ids.len())
            .map(|index| {
                ids.get::<String>(index)
                    .ok()
                    .flatten()
                    .ok_or_else(invalid_inventory)
            })
            .collect::<Result<Vec<_>>>()?;
        self.0.expire(now);
        let candidates = laptop_reconnect::plan(
            &self.0,
            running,
            employees.into_iter().map(Into::into).collect(),
        )
        .map_err(|_| invalid_inventory())?;
        Ok(candidates
            .into_iter()
            .map(|item| OfficeLaptopAttachment(Some(item)))
            .collect())
    }

    #[napi]
    pub fn laptop_connected(
        &mut self,
        attempt: &mut OfficeLaptopAttachment,
        now: f64,
        employee: Option<OfficeLaptopBinding>,
    ) -> bool {
        self.0.expire(now);
        attempt
            .0
            .take()
            .is_some_and(|attachment| attachment.connected(&mut self.0, employee.map(Into::into)))
    }
}
