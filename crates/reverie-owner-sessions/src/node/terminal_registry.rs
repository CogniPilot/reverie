//! Keep existing JS projections attached to authoritative Rust registrations.
use super::main_state::OfficeMainStateProblem;
use napi::{
    Result, Status,
    bindgen_prelude::{Either, Env, Object, ObjectFinalize, ObjectRef, Undefined, Utf16String},
    threadsafe_function::ThreadsafeFunction,
    tokio::{runtime::Handle, task::spawn_blocking, time::timeout},
};
use napi_derive::napi;
use reverie_core::terminal_registry::{
    MuxPaneObservation, MuxRegistration, MuxRegistry, PaneMutation,
};
use reverie_store::mux_metadata;
use std::{path::Path, time::Duration};

type MuxPublicationCheck = ThreadsafeFunction<(), bool, (), Status, false>;

/// Reconciliation checks run on the Office event loop. The writer reaches that
/// loop from a blocking worker, so ordinary API calls can continue during I/O.
#[napi]
pub async fn office_publish_mux_metadata(
    root: String,
    json: String,
    current: Option<MuxPublicationCheck>,
) -> Result<Option<OfficeMainStateProblem>> {
    let runtime = Handle::current();
    spawn_blocking(move || {
        mux_metadata::publish(Path::new(&root), json.as_bytes(), || {
            current
                .as_ref()
                .is_none_or(|guard| runtime.block_on(check_mux_publication(guard)))
        })
        .err()
        .map(Into::into)
    })
    .await
    .map_err(|_| napi::Error::from_reason("Mux metadata publication did not settle"))
}

async fn check_mux_publication(guard: &MuxPublicationCheck) -> bool {
    matches!(
        timeout(Duration::from_secs(5), guard.call_async_catch(())).await,
        Ok(Ok(true))
    )
}

#[napi]
pub struct OfficeMuxRegistration {
    pub(super) registration: MuxRegistration,
}

#[napi]
pub struct OfficePaneMutation {
    permit: PaneMutation,
}

#[napi(custom_finalize)]
#[derive(Default)]
pub struct OfficeMuxRegistry {
    registry: MuxRegistry<ObjectRef>,
}

impl ObjectFinalize for OfficeMuxRegistry {
    fn finalize(self, env: Env) -> Result<()> {
        let mut result = Ok(());
        for row in self.registry.into_rows() {
            result = result.and(row.unref(&env));
        }
        result
    }
}

#[napi]
impl OfficeMuxRegistry {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn size(&self) -> u32 {
        u32::try_from(self.registry.len()).unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn has(&self, id: Utf16String) -> bool {
        self.registry.get(&id).is_some()
    }

    #[napi]
    pub fn get<'env>(
        &self,
        env: &'env Env,
        id: Utf16String,
    ) -> Result<Either<Object<'env>, Undefined>> {
        match self.registry.get(&id) {
            Some(row) => row.get_value(env).map(Either::A),
            None => Ok(Either::B(())),
        }
    }

    #[napi]
    pub fn set(&mut self, env: &Env, id: Utf16String, row: Object<'_>) -> Result<()> {
        if let Some(replaced) = self.registry.insert(id.to_vec(), row.create_ref()?) {
            replaced.unref(env)?;
        }
        Ok(())
    }

    #[napi]
    pub fn delete(&mut self, env: &Env, id: Utf16String) -> Result<bool> {
        let Some(row) = self.registry.remove(&id) else {
            return Ok(false);
        };
        row.unref(env)?;
        Ok(true)
    }

    #[napi]
    pub fn keys(&self) -> Vec<Utf16String> {
        self.registry
            .iter()
            .map(|(id, _)| Utf16String::from(id.to_vec()))
            .collect()
    }

    #[napi]
    pub fn values<'env>(&self, env: &'env Env) -> Result<Vec<Object<'env>>> {
        self.registry
            .iter()
            .map(|(_, row)| row.get_value(env))
            .collect()
    }

    #[napi]
    pub fn begin_mutation(&mut self, id: Utf16String) -> Option<OfficePaneMutation> {
        self.registry
            .begin_mutation(id.to_vec())
            .map(|permit| OfficePaneMutation { permit })
    }

    #[napi(getter)]
    pub fn has_mutations(&self) -> bool {
        self.registry.has_mutations()
    }

    #[napi]
    pub fn mutating(&self, id: Utf16String) -> bool {
        self.registry.mutating(&id)
    }

    #[napi]
    pub fn owns_mutation(&self, mutation: &OfficePaneMutation) -> bool {
        self.registry.owns_mutation(&mutation.permit)
    }

    #[napi]
    pub fn publish_created(
        &mut self,
        env: &Env,
        mutation: &OfficePaneMutation,
        row: Object<'_>,
    ) -> Result<bool> {
        match self
            .registry
            .publish_created(&mutation.permit, row.create_ref()?)
        {
            Ok(replaced) => {
                if let Some(replaced) = replaced {
                    replaced.unref(env)?;
                }
                Ok(true)
            }
            Err(returned) => {
                returned.unref(env)?;
                Ok(false)
            }
        }
    }

    #[napi]
    pub fn publish_respawned(&mut self, mutation: &OfficePaneMutation) -> bool {
        self.registry.publish_respawned(&mutation.permit)
    }

    #[napi]
    pub fn release_mutation(&mut self, mutation: &OfficePaneMutation) {
        self.registry.release_mutation(&mutation.permit);
    }

    #[napi]
    pub fn observe(
        &self,
        id: Utf16String,
        name: Option<Utf16String>,
        pid: Option<f64>,
    ) -> Option<OfficeMuxRegistration> {
        self.registry
            .observe(
                &id,
                MuxPaneObservation {
                    name: name.as_deref().map(<[u16]>::to_vec),
                    pid,
                },
            )
            .map(|registration| OfficeMuxRegistration { registration })
    }

    #[napi]
    pub fn current(
        &self,
        witness: &OfficeMuxRegistration,
        name: Option<Utf16String>,
        pid: Option<f64>,
    ) -> bool {
        self.registry
            .current(&witness.registration, name.as_deref(), pid)
    }
}
