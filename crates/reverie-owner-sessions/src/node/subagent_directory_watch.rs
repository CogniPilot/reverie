use napi::{
    Error, Result, Status, bindgen_prelude::spawn, threadsafe_function::ThreadsafeFunction,
};
use napi_derive::napi;
use reverie_host::subagent_discovery::notifications::{Changes, DirectoryWatch};
use std::{path::Path, sync::Arc};
use tokio::task::JoinHandle;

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
pub struct OfficeSubagentDirectoryWatch {
    task: JoinHandle<()>,
}

#[napi]
impl OfficeSubagentDirectoryWatch {
    #[napi]
    pub fn close(&self) {
        self.task.abort();
    }
}

impl Drop for OfficeSubagentDirectoryWatch {
    fn drop(&mut self) {
        self.close();
    }
}

#[napi]
pub fn office_watch_subagent_directory(
    path: String,
    listener: Listener,
) -> Result<OfficeSubagentDirectoryWatch> {
    let path = Path::new(&path);
    if !path.is_absolute() {
        return Err(Error::from_reason(
            "Expected an absolute subagent directory",
        ));
    }
    let watch =
        DirectoryWatch::open(path).map_err(|error| Error::from_reason(error.to_string()))?;
    Ok(OfficeSubagentDirectoryWatch {
        task: spawn(relay(watch, listener)),
    })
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
