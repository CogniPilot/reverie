use napi::Error;
use napi_derive::napi;
use reverie_contracts::resource_helper_failure::ResourceHelperFailure;
use reverie_core::ids::ContainerId;

#[napi]
pub async fn office_docker_helper_failure(container: String) -> napi::Result<&'static str> {
    let container = ContainerId::parse(&container)
        .map_err(|_| Error::from_reason("Fixed resource helper container required"))?;
    Ok(reverie_host::office_docker_logs::helper_failure(&container)
        .await
        .as_str())
}

#[napi]
pub fn office_resource_helper_failure(stderr: String) -> &'static str {
    ResourceHelperFailure::classify(&stderr).as_str()
}
