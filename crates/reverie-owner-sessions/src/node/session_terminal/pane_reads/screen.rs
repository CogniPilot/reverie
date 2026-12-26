use super::OfficeSessionTerminal;
use napi::{
    Error, Result,
    bindgen_prelude::{
        Either3, Env, Function, FunctionRef, Null, PromiseRaw, Unknown, Utf16String,
    },
};
use napi_derive::napi;
use reverie_core::session_terminal::{PaneScreenRead, PaneScreenReadStart};
use std::{collections::HashMap, sync::Arc};
use tokio::sync::watch;

type Frame = Either3<Utf16String, Null, ()>;
type FrameDelivery = Option<Arc<Result<Option<Utf16String>>>>;
type CurrentTransport = FunctionRef<(), bool>;

#[napi]
pub struct OfficePaneScreenRead(PaneScreenRead);

#[napi(object, object_from_js = false)]
pub struct OfficePaneScreenStart<'env> {
    pub capture: Option<OfficePaneScreenRead>,
    pub result: Option<PromiseRaw<'env, Frame>>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePaneScreenJoin<'env> {
    pub id: u32,
    pub current: Function<'env, (), bool>,
}

#[derive(Default)]
pub(in super::super) struct ScreenReplies(HashMap<u32, PendingScreen>);

struct PendingScreen {
    delivery: watch::Sender<FrameDelivery>,
    current: Option<CurrentTransport>,
}

impl PendingScreen {
    fn new(current: Option<CurrentTransport>) -> Self {
        let (delivery, _) = watch::channel(None);
        Self { delivery, current }
    }

    fn subscribe<'env>(&self, env: &'env Env) -> Result<PromiseRaw<'env, Frame>> {
        let mut receiver = self.delivery.subscribe();
        env.spawn_future(async move {
            if receiver.changed().await.is_err() {
                return Ok(Either3::C(()));
            }
            let delivery = receiver.borrow_and_update();
            decode_frame(delivery.as_deref())
        })
    }

    fn deliver(self, frame: Result<Option<Utf16String>>) {
        let _ = self.delivery.send_replace(Some(Arc::new(frame)));
    }
}

fn decode_frame(delivery: Option<&Result<Option<Utf16String>>>) -> Result<Frame> {
    match delivery {
        Some(Ok(Some(frame))) => Ok(Either3::A(frame.to_vec().into())),
        Some(Ok(None)) => Ok(Either3::B(Null)),
        Some(Err(error)) => Err(error.try_clone().unwrap_or_else(|failure| failure)),
        None => Ok(Either3::C(())),
    }
}

#[napi]
impl OfficeSessionTerminal {
    #[napi]
    pub fn shared_pane_screen<'env>(
        &self,
        env: &'env Env,
        styled: bool,
    ) -> Result<Option<OfficePaneScreenJoin<'env>>> {
        let Some(id) = self.terminal.shared_pane_screen_read(styled) else {
            return Ok(None);
        };
        let Some(transport) = self
            .screen_replies
            .0
            .get(&id)
            .and_then(|screen| screen.current.as_ref())
        else {
            return Ok(None);
        };
        Ok(Some(OfficePaneScreenJoin {
            id,
            current: transport.borrow_back(env)?,
        }))
    }

    #[napi]
    pub fn begin_pane_screen_read<'env>(
        &mut self,
        env: &'env Env,
        share: bool,
        styled: bool,
        current_shared: Option<u32>,
    ) -> Result<Option<OfficePaneScreenStart<'env>>> {
        let current_shared = current_shared.filter(|id| self.screen_replies.0.contains_key(id));
        let Some(start) = self
            .terminal
            .begin_pane_screen_read(share, styled, current_shared)
        else {
            return Ok(None);
        };
        let start = match start {
            PaneScreenReadStart::Join(id) => OfficePaneScreenStart {
                capture: None,
                result: self
                    .screen_replies
                    .0
                    .get(&id)
                    .map(|screen| screen.subscribe(env))
                    .transpose()?,
            },
            PaneScreenReadStart::Capture(read) => OfficePaneScreenStart {
                capture: Some(OfficePaneScreenRead(read)),
                result: None,
            },
        };
        Ok(Some(start))
    }

    #[napi]
    pub fn await_pane_screen_read<'env>(
        &mut self,
        env: &'env Env,
        read: &OfficePaneScreenRead,
        current: Option<CurrentTransport>,
    ) -> Result<Option<PromiseRaw<'env, Frame>>> {
        if !self.terminal.pane_screen_read_current(&read.0)
            || self.screen_replies.0.contains_key(&read.0.id())
        {
            return Ok(None);
        }
        let pending = PendingScreen::new(current);
        let result = pending.subscribe(env)?;
        self.screen_replies.0.insert(read.0.id(), pending);
        Ok(Some(result))
    }

    #[napi]
    pub fn finish_pane_screen_read(
        &mut self,
        read: &mut OfficePaneScreenRead,
        transport_current: bool,
    ) -> bool {
        self.take_screen_reply(read, transport_current).0
    }

    #[napi]
    pub fn publish_pane_screen_read(
        &mut self,
        read: &mut OfficePaneScreenRead,
        transport_current: bool,
        frame: Option<Utf16String>,
    ) {
        if let (true, Some(pending)) = self.take_screen_reply(read, transport_current) {
            pending.deliver(Ok(frame));
        }
    }

    #[napi]
    pub fn reject_pane_screen_read(&mut self, read: &mut OfficePaneScreenRead, error: Unknown<'_>) {
        if let (_, Some(pending)) = self.take_screen_reply(read, false) {
            pending.deliver(Err(Error::from_unknown_without_coercion(error)));
        }
    }

    #[napi]
    pub fn discard_pane_screen_reads(&mut self) {
        self.terminal.discard_pane_screen_reads();
        self.screen_replies.0.clear();
    }

    fn take_screen_reply(
        &mut self,
        read: &mut OfficePaneScreenRead,
        transport_current: bool,
    ) -> (bool, Option<PendingScreen>) {
        if !self.terminal.owns_pane_screen_read(&read.0) {
            return (false, None);
        }
        let accepted = self
            .terminal
            .finish_pane_screen_read(&mut read.0, transport_current);
        (accepted, self.screen_replies.0.remove(&read.0.id()))
    }
}
