//! Paired transport for the Rust plan source reader.
use napi::{
    Error, Result, Status, bindgen_prelude::Promise, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_core::ids::ContainerId;
use reverie_host::plan_source_reader::{
    Action, Failure,
    configuration::{Configuration, retained_account_mount},
    engine::{Engine, Transport},
};

#[napi(object, object_from_js = false)]
pub struct OfficePlanReaderEffect {
    pub action: &'static str,
    pub target: Option<String>,
    pub arguments: Option<Vec<String>>,
    pub configuration: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
}

type Effects = ThreadsafeFunction<
    OfficePlanReaderEffect,
    Promise<Option<String>>,
    OfficePlanReaderEffect,
    Status,
    false,
>;

impl From<Transport> for OfficePlanReaderEffect {
    fn from(effect: Transport) -> Self {
        let mut frame = Self {
            action: "",
            target: None,
            arguments: None,
            configuration: None,
            before: None,
            after: None,
        };
        frame.action = match effect {
            Transport::Create {
                name,
                configuration,
            } => {
                frame.target = Some(name);
                frame.configuration = Some(configuration);
                "create"
            }
            Transport::Run(args) => {
                frame.arguments = Some(args);
                "run"
            }
            Transport::CheckHome => "check-home",
            Transport::CheckAccount => "check-account",
            Transport::Publish(change) => {
                frame.before = Some(change.before);
                frame.after = Some(change.after);
                "publish"
            }
        };
        frame
    }
}

#[napi]
pub struct OfficePlanReaderConfiguration(Configuration);

#[napi]
impl OfficePlanReaderConfiguration {
    #[napi(constructor)]
    pub fn new(scope: String, image: String) -> Result<Self> {
        let scope = serde_json::from_str(&scope)
            .map_err(|_| Error::from_reason("DOCKER_PLAN_SOURCE_HOLDER_CONFIGURATION_CHANGED"))?;
        let configuration =
            Configuration::from_inspection(scope, &image).map_err(Error::from_reason)?;
        Ok(Self(configuration))
    }

    #[napi]
    pub async fn drive(&self, action: String, cursor: String, effects: Effects) -> Result<bool> {
        let action = match action.as_str() {
            "open" => Action::Open,
            "inspect" => Action::Inspect,
            "close" => Action::Close,
            _ => return Err(Error::from_reason("Unknown plan source reader action")),
        };
        let effects = &effects;
        Engine::new(&self.0)
            .lifecycle(action, &cursor, |effect| receive(effects, effect))
            .await
            .map_err(translate)
    }

    #[napi]
    pub async fn read(
        &self,
        cursor: String,
        arguments: Vec<String>,
        effects: Effects,
    ) -> Result<String> {
        let effects = &effects;
        Engine::new(&self.0)
            .read(&cursor, arguments, |effect| receive(effects, effect))
            .await
            .map_err(translate)
    }
}

async fn receive(effects: &Effects, effect: Transport) -> Result<Option<String>> {
    effects.call_async_catch(effect.into()).await?.await
}

fn translate(error: Failure<Error>) -> Error {
    match error {
        Failure::Evidence(reason) => Error::from_reason(reason),
        Failure::Effect(error) => error,
    }
}

#[napi]
pub fn office_plan_retained_account_mount(
    id: String,
    provider: String,
    inspection: String,
) -> Result<String> {
    let id = ContainerId::parse(&id)
        .map_err(|_| Error::from_reason("DOCKER_PLAN_SOURCE_ACCOUNT_UNCONFIRMED"))?;
    retained_account_mount(&id, &provider, &inspection).map_err(Error::from_reason)
}
