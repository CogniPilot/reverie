//! Await effects only while their native Office authorization can settle.
use napi::Result;
use reverie_core::live_sessions::effects::{Driver, Turn};
use std::future::Future;

pub(super) async fn drive<E: Copy, F: Future<Output = Result<bool>>>(
    driver: &Driver<E>,
    mut apply: impl FnMut(Turn<E>) -> F,
) -> Result<bool> {
    let Some(turns) = driver.take_turns() else {
        return Ok(false);
    };
    for turn in turns {
        let completed = apply(turn.clone()).await?;
        if !turn.acknowledge(completed) || !completed {
            return Ok(false);
        }
    }
    Ok(true)
}
