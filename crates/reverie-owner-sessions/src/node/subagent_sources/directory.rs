use super::OfficeSubagentSources;
use napi::{
    Error, Result, Status, bindgen_prelude::spawn, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_application::office_sessions::subagent_monitor::Subscription;
use reverie_host::subagent_discovery::notifications::{Changes, DirectoryWatch};
use std::{path::PathBuf, sync::Arc};

#[napi(object, object_from_js = false)]
pub struct OfficeSubagentDirectoryChange {
    pub files: Vec<String>,
    pub rescan: bool,
    pub error: Option<String>,
}

type Listener = ThreadsafeFunction<
    OfficeSubagentDirectoryChange,
    (),
    OfficeSubagentDirectoryChange,
    Status,
    false,
    true,
>;

#[napi]
pub struct OfficeSubagentDirectoryWatch(Subscription);

#[napi]
impl OfficeSubagentDirectoryWatch {
    #[napi(getter)]
    pub fn current(&self) -> bool {
        self.0.current()
    }
}

#[napi]
impl OfficeSubagentSources {
    #[napi]
    pub fn watch_directory(
        &mut self,
        path: String,
        listener: Listener,
    ) -> Result<Option<OfficeSubagentDirectoryWatch>> {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(Error::from_reason(
                "Expected an absolute subagent directory",
            ));
        }
        self.1
            .watch_directory(path, |path| {
                let watch = DirectoryWatch::open(path)
                    .map_err(|error| Error::from_reason(error.to_string()))?;
                Ok(spawn(relay(watch, listener)))
            })
            .map(|watch| watch.map(OfficeSubagentDirectoryWatch))
    }

    #[napi]
    pub fn unwatch_directory(&mut self, watch: &OfficeSubagentDirectoryWatch) {
        self.1.unwatch_directory(&watch.0);
    }
}

async fn relay(watch: DirectoryWatch, listener: Listener) {
    let listener = Arc::new(listener);
    let changes = Arc::clone(&listener);
    let outcome = watch
        .observe(move |batch| publish(Arc::clone(&changes), batch))
        .await;
    if let Err(error) = outcome {
        let _ = listener
            .call_async_catch(OfficeSubagentDirectoryChange {
                files: Vec::new(),
                rescan: false,
                error: Some(error.to_string()),
            })
            .await;
    }
}

async fn publish(listener: Arc<Listener>, batch: Changes) -> bool {
    listener
        .call_async_catch(OfficeSubagentDirectoryChange {
            files: batch.files,
            rescan: batch.rescan,
            error: None,
        })
        .await
        .is_ok()
}
