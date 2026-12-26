use napi::{Error, bindgen_prelude::Buffer};
use napi_derive::napi;
use reverie_host::office_docker_create::{CreateRequest, CreateResult};
use std::sync::Mutex;

#[napi]
pub struct OfficeDockerCreate {
    request: Mutex<Option<CreateRequest>>,
}

#[napi(object)]
pub struct OfficeDockerCreateResult {
    pub container_id: Option<String>,
    pub code: Option<String>,
    pub missing_mount_target: Option<String>,
}

#[napi]
impl OfficeDockerCreate {
    #[napi(constructor)]
    pub fn new(name: String, configuration: Buffer, office_model: bool) -> napi::Result<Self> {
        let request = CreateRequest::prepare(&name, &configuration, office_model)
            .map_err(Error::from_reason)?;
        Ok(Self {
            request: Mutex::new(Some(request)),
        })
    }

    #[napi]
    pub async fn issue(&self) -> OfficeDockerCreateResult {
        let request = self
            .request
            .lock()
            .ok()
            .and_then(|mut request| request.take());
        let result = match request {
            Some(request) => request.issue().await,
            None => CreateResult::Unconfirmed,
        };
        result.into()
    }
}

impl From<CreateResult> for OfficeDockerCreateResult {
    fn from(result: CreateResult) -> Self {
        let (code, missing_mount_target) = match result {
            CreateResult::Created(id) => {
                return Self {
                    container_id: Some(id.as_str().to_owned()),
                    code: None,
                    missing_mount_target: None,
                };
            }
            CreateResult::MissingBind(target) => (
                "DOCKER_CONTINUATION_CREATE_BIND_SOURCE_MISSING",
                Some(target),
            ),
            CreateResult::ConfigRejected => ("DOCKER_CONTINUATION_CREATE_CONFIG_REJECTED", None),
            CreateResult::DependencyMissing => {
                ("DOCKER_CONTINUATION_CREATE_DEPENDENCY_MISSING", None)
            }
            CreateResult::NameConflict => ("DOCKER_CONTINUATION_CREATE_NAME_CONFLICT", None),
            CreateResult::Unconfirmed => ("DOCKER_CONTINUATION_CREATE_UNCONFIRMED", None),
        };
        Self {
            container_id: None,
            code: Some(code.to_owned()),
            missing_mount_target,
        }
    }
}
