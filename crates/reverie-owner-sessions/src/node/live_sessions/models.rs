//! Bridge endpoint observations to the session owner's model decision.
//! The endpoint credentials and session names never cross this boundary.
use super::{OfficeLiveSessions, OfficeSessionCaller};
pub mod sweep;
pub mod watch;
use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_core::live_sessions::models::{
    ModelCheck, ModelLoad, ModelProbe, ModelRequest, ModelReview, ModelUse, RunningModel,
};

#[napi(object, object_to_js = false)]
pub struct OfficeModelTarget {
    pub endpoint_id: Utf16String,
    pub model_id: Utf16String,
    pub confirmed: Option<bool>,
    pub confirmed_context: Option<bool>,
    pub confirmed_swap: Option<bool>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeModelUse {
    pub id: Utf16String,
    pub owner: Option<Utf16String>,
    pub endpoint_id: Utf16String,
    pub model_id: Utf16String,
}

impl From<OfficeModelUse> for ModelUse {
    fn from(row: OfficeModelUse) -> Self {
        Self {
            session: row.id.to_vec(),
            owner: row.owner.map(|name| name.to_vec()),
            endpoint: row.endpoint_id.to_vec(),
            model: row.model_id.to_vec(),
        }
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRunningModel {
    pub model: Utf16String,
    pub state: String,
}

fn observations(rows: Vec<OfficeRunningModel>) -> Vec<RunningModel> {
    rows.into_iter()
        .map(|row| RunningModel {
            model: row.model.to_vec(),
            ready: row.state == "ready",
        })
        .collect()
}

#[napi]
pub struct OfficeModelProbe(Option<ModelProbe>);

#[napi]
pub struct OfficeModelLoad(Option<ModelLoad>);

#[napi(
    discriminant = "kind",
    discriminant_case = "lowercase",
    object_from_js = false
)]
pub enum OfficeModelCheck {
    Warn { minimum: u32 },
    Inspect { probe: OfficeModelProbe },
}

#[napi(
    discriminant = "kind",
    discriminant_case = "lowercase",
    object_from_js = false
)]
pub enum OfficeModelReview {
    Changed,
    Confirm {
        displaced: Utf16String,
        visible: Vec<u32>,
    },
    Ready {
        load: Option<OfficeModelLoad>,
    },
}

#[napi]
pub fn office_check_session_model(
    caller: OfficeSessionCaller,
    target: OfficeModelTarget,
    session: Utf16String,
    context: Option<f64>,
) -> OfficeModelCheck {
    let request = ModelRequest {
        caller: caller.into(),
        session: session.to_vec(),
        endpoint: target.endpoint_id.to_vec(),
        model: target.model_id.to_vec(),
    };
    match request.check(
        context,
        target.confirmed.unwrap_or(false),
        target.confirmed_context.unwrap_or(false),
        target.confirmed_swap.unwrap_or(false),
    ) {
        ModelCheck::Warn { minimum } => OfficeModelCheck::Warn { minimum },
        ModelCheck::Inspect(probe) => OfficeModelCheck::Inspect {
            probe: OfficeModelProbe(Some(probe)),
        },
    }
}

#[napi]
impl OfficeModelProbe {
    #[napi]
    pub fn review(
        &mut self,
        caller: OfficeSessionCaller,
        peers: Vec<OfficeModelUse>,
        running: Option<Vec<OfficeRunningModel>>,
    ) -> Result<OfficeModelReview> {
        let Some(probe) = self.0.take() else {
            return Ok(OfficeModelReview::Changed);
        };
        let peers: Vec<_> = peers.into_iter().map(ModelUse::from).collect();
        Ok(
            match probe.review(&caller.into(), running.map(observations).as_deref(), &peers) {
                ModelReview::Changed => OfficeModelReview::Changed,
                ModelReview::Ready(load) => OfficeModelReview::Ready {
                    load: load.map(|ticket| OfficeModelLoad(Some(ticket))),
                },
                ModelReview::Confirm { displaced, visible } => OfficeModelReview::Confirm {
                    displaced: displaced.into(),
                    visible: visible
                        .into_iter()
                        .map(u32::try_from)
                        .collect::<std::result::Result<_, _>>()
                        .map_err(|_| Error::from_reason("Invalid model peer index"))?,
                },
            },
        )
    }
}

#[napi]
impl OfficeModelLoad {
    #[napi]
    pub fn claim(
        &mut self,
        caller: OfficeSessionCaller,
        selected: OfficeModelUse,
        peers: Vec<OfficeModelUse>,
    ) -> Option<Utf16String> {
        let load = self.0.take()?;
        let peers: Vec<_> = peers.into_iter().map(ModelUse::from).collect();
        load.claim(&caller.into(), &selected.into(), &peers)
            .map(Into::into)
    }
}
