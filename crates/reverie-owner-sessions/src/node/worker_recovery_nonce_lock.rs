//! Paired transport for the worker recovery nonce lock.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_store::worker_recovery_nonce_lock::WorkerRecoveryNonceLock;
use std::path::Path;

#[napi]
pub struct OfficeWorkerRecoveryNonceLock(Option<WorkerRecoveryNonceLock>);

#[napi]
impl OfficeWorkerRecoveryNonceLock {
    #[napi]
    pub fn close(&mut self) -> Result<()> {
        self.0.take().map_or(Ok(()), |lock| {
            lock.release()
                .map_err(|error| Error::from_reason(error.code()))
        })
    }
}

#[napi]
pub fn office_lock_worker_recovery_nonce(
    path: String,
    device: String,
    inode: String,
) -> Result<OfficeWorkerRecoveryNonceLock> {
    let dev = device
        .parse()
        .map_err(|_| Error::from_reason("Invalid lock device"))?;
    let ino = inode
        .parse()
        .map_err(|_| Error::from_reason("Invalid lock inode"))?;
    WorkerRecoveryNonceLock::acquire(Path::new(&path), dev, ino)
        .map(|lock| OfficeWorkerRecoveryNonceLock(Some(lock)))
        .map_err(|error| Error::from_reason(error.code()))
}
