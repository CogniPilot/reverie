use napi::Error;
use napi_derive::napi;
use reverie_contracts::plan_move_status::ForceRequest;

#[napi]
pub struct OfficePlanForceRequest(ForceRequest);

#[napi]
impl OfficePlanForceRequest {
    #[napi(factory)]
    pub fn parse(body: Option<String>) -> napi::Result<Self> {
        ForceRequest::parse(body.as_deref())
            .map(Self)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn input(&self) -> String {
        self.0.input_json()
    }

    #[napi]
    pub fn permits_actor(&self, owner_browser: bool) -> bool {
        self.0.permits_actor(owner_browser)
    }

    #[napi]
    pub fn source_refusal(
        &self,
        boxed: bool,
        session: String,
        generation: Option<f64>,
    ) -> Option<&'static str> {
        self.0.source_refusal(boxed, &session, generation)
    }

    #[napi]
    pub fn prepare_move(&self, source: String, mode: String) -> napi::Result<String> {
        self.0
            .prepare(&source, &mode)
            .map(|intent| intent.input_json())
            .map_err(Error::from_reason)
    }
}
