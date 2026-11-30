//! The local model as an optional part of its container.
//!
//! A model or projector file that is missing, a setting that is not valid, a model socket that is
//! still in use or a key that cannot be written (a full disk) makes the local model unavailable
//! and nothing else: the part `model` is published as failing with the reason, set up again after
//! the shared backoff (5 seconds, doubling up to 5 minutes), and the website, the relay, GPU
//! telemetry and private access go on. Its paths are fixed before it is first tried, so the
//! website is told them once and finds the model there as soon as it is set up.
use crate::config::{self, Front, Model, Result};
use crate::model;
use crate::parts::{self, Outcome, Reporter};
use std::fs;
use std::path::PathBuf;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Where the local model server runs, as far as this container goes.
#[derive(Clone)]
pub(crate) enum Placement {
    /// In this office container, with its private runtime directory.
    Here(PathBuf),
    /// In the model container: this office relays its model socket there.
    Relay,
    /// This is the model container: the shared directory and its own private directory.
    Container { shared: PathBuf, directory: PathBuf },
}

impl Placement {
    /// Where this office's local model runs, if it has one. None of its settings are checked.
    pub(crate) fn office(directory: &std::path::Path) -> Option<Self> {
        if config::in_model_container() {
            Some(Self::Relay)
        } else {
            config::local_model().then(|| Self::Here(directory.to_path_buf()))
        }
    }
}

/// What one successful set-up runs until the container stops.
enum Running {
    Server(model::Service),
    Relay(JoinHandle<()>),
}

impl Running {
    async fn stop(self) {
        match self {
            Self::Server(server) => server.stop().await,
            Self::Relay(relay) => relay.abort(),
        }
    }
}

fn model() -> Result<Model> {
    Model::from_env()?.ok_or_else(|| "REVERIE_LOCAL_MODEL is not set".into())
}

fn set_up(placement: &Placement) -> Result<Running> {
    match placement {
        Placement::Here(directory) => {
            let model = model()?;
            model::prepare_office(&model.key, &model.socket)?;
            let layout = model::Layout::office(&model, directory);
            Ok(Running::Server(model::start(model, layout)?))
        }
        Placement::Relay => {
            let front = Front::from_env()?.ok_or("the model container is not configured")?;
            Ok(Running::Relay(model::relay_to_container(&front)?))
        }
        Placement::Container { shared, directory } => {
            let model = model()?;
            // The office's key, given read-only. The server reads it; this never writes one.
            if !fs::metadata(&model.key).is_ok_and(|key| key.is_file()) {
                return Err("the office's model API key is not there yet".into());
            }
            let layout = model::Layout::container(shared, directory);
            Ok(Running::Server(model::start(model, layout)?))
        }
    }
}

/// One attempt of the `model` part: set the model up, then serve until the container stops.
pub(crate) async fn attempt(
    placement: Placement,
    reporter: Reporter,
    mut stop: watch::Receiver<bool>,
) -> Outcome {
    let running = match set_up(&placement) {
        Ok(running) => running,
        Err(error) => return Outcome::Failed(error.to_string()),
    };
    reporter.running();
    parts::stopping(&mut stop).await;
    running.stop().await;
    Outcome::Stopped
}
