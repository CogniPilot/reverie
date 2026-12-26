use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_host::office_worker_images::{
    ImageQualification, QualificationError,
    laptop::{self, Image, SelectionError},
    probe::{self, Failure as ProbeFailure, Probe},
};
use reverie_store::laptop_image_history::Store;
use std::path::PathBuf;

type Inspect = ThreadsafeFunction<Vec<String>, Promise<String>, Vec<String>, Status, false>;
type LaptopEffects = ThreadsafeFunction<String, Promise<String>, String, Status, false>;

#[napi]
pub struct OfficeLaptopImageHistory {
    store: Store,
    readable: bool,
}

#[napi]
impl OfficeLaptopImageHistory {
    #[napi(constructor)]
    pub fn new(root: String) -> Self {
        let (store, readable) = Store::open(PathBuf::from(root));
        Self { store, readable }
    }

    #[napi]
    pub fn readable(&self) -> bool {
        self.readable
    }

    #[napi]
    pub fn snapshot(&self) -> Result<String> {
        let history = self
            .store
            .snapshot()
            .map_err(|_| Error::from_reason("Laptop image history unavailable"))?;
        encoded(&history)
    }

    #[napi]
    pub fn update(&self, wire: String) -> bool {
        serde_json::from_str(&wire).map_or(true, |change| self.store.update(change).is_ok())
    }
}

#[napi]
pub struct OfficeWorkerToolsProbe(Probe);

#[napi]
impl OfficeWorkerToolsProbe {
    #[napi(constructor)]
    pub fn new(image: String, legacy: Option<String>) -> Result<Self> {
        let legacy = legacy
            .map(|wire| {
                serde_json::from_str(&wire)
                    .map_err(|_| Error::from_reason("Invalid legacy laptop probe program"))
            })
            .transpose()?;
        Probe::new(&image, legacy)
            .map(Self)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn name(&self) -> String {
        self.0.name().to_owned()
    }

    #[napi]
    pub fn configuration(&self) -> Result<String> {
        encoded(&self.0.configuration())
    }

    #[napi]
    pub async fn run(&self, effects: LaptopEffects) -> Result<String> {
        let effects = &effects;
        let outcome = self
            .0
            .run(|effect| async move {
                let wire = effects.call_async_catch(encoded(&effect)?).await?.await?;
                serde_json::from_str(&wire)
                    .map_err(|_| Error::from_reason("Invalid laptop probe effect reply"))
            })
            .await
            .map_err(|error| match error {
                ProbeFailure::Revoked => Error::from_reason("DOCKER_CONTINUATION_RUNTIME_CHANGED"),
                ProbeFailure::Bridge(error) => error,
            })?;
        encoded(&outcome)
    }
}

#[napi]
pub fn office_worker_tools_probe_report(output: String) -> Result<String> {
    encoded(&probe::classify(&output))
}

#[napi]
pub async fn office_qualify_worker_image(selection: String, inspect: Inspect) -> Result<String> {
    let request = ImageQualification::parse(&selection).map_err(Error::from_reason)?;
    let qualified = request
        .read(|arguments| async { inspect.call_async_catch(arguments).await?.await })
        .await
        .map_err(observation_error)?;
    encoded(&qualified)
}

#[napi]
pub async fn office_observe_laptop_image(image: String, read: Inspect) -> Result<String> {
    let image = Image::parse(&image).map_err(Error::from_reason)?;
    let metadata = image
        .observe(|arguments| async { read.call_async_catch(arguments).await?.await })
        .await
        .map_err(observation_error)?;
    encoded(&metadata)
}

#[napi]
pub async fn office_select_laptop_image(
    configured: String,
    effects: LaptopEffects,
) -> Result<String> {
    let image = Image::parse(&configured).map_err(Error::from_reason)?;
    let effects = &effects;
    let decision = laptop::select(image, |effect| async move {
        effects.call_async_catch(encoded(&effect)?).await?.await
    })
    .await
    .map_err(|error| match error {
        SelectionError::Evidence(reason) => Error::from_reason(reason),
        SelectionError::Read(error) => error,
    })?;
    encoded(&decision)
}

fn observation_error(error: QualificationError<Error>) -> Error {
    match error {
        QualificationError::Inspection(reason) => Error::from_reason(reason),
        QualificationError::Read(error) => error,
    }
}

fn encoded(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|error| Error::from_reason(error.to_string()))
}
