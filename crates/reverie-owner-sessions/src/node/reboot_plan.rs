//! Keep the exact saved session object attached to its native restore reservation.
use napi::{
    Env, Error, Result,
    bindgen_prelude::{Object, ObjectFinalize, ObjectRef, Utf16String},
};
use napi_derive::napi;
use reverie_core::reboot_plan::Plan;

#[napi(custom_finalize)]
#[derive(Default)]
pub struct OfficeRebootPlan(Plan<ObjectRef>);

#[napi(object, object_from_js = false)]
pub struct OfficeRebootRow<'env> {
    pub id: Utf16String,
    pub entry: Object<'env>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRebootView<'env> {
    pub revision: String,
    pub rows: Vec<OfficeRebootRow<'env>>,
}

impl ObjectFinalize for OfficeRebootPlan {
    fn finalize(mut self, env: Env) -> Result<()> {
        release(&env, self.0.reset())
    }
}

#[napi]
impl OfficeRebootPlan {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn set(&mut self, env: &Env, entries: Vec<Object<'_>>, now: f64) -> Result<()> {
        let ids = entries
            .iter()
            .map(|entry| {
                entry
                    .get::<Utf16String>("sessionId")?
                    .map(|id| id.to_vec())
                    .ok_or_else(|| Error::from_reason("Restore entry requires a session ID"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut refs = Vec::with_capacity(ids.len());
        for (id, entry) in ids.into_iter().zip(entries) {
            match entry.create_ref() {
                Ok(reference) => refs.push((id, reference)),
                Err(error) => {
                    release(env, refs.into_iter().map(|(_, value)| value))?;
                    return Err(error);
                }
            }
        }
        release(env, self.0.replace(refs, now))
    }

    #[napi]
    pub fn view<'env>(
        &mut self,
        env: &'env Env,
        include_held: bool,
        now: Option<f64>,
    ) -> Result<OfficeRebootView<'env>> {
        if let Some(now) = now {
            release(env, self.0.expire(now))?;
        }
        let rows = self
            .0
            .rows(include_held)
            .map(|(id, reference)| {
                Ok(OfficeRebootRow {
                    id: id.clone().into(),
                    entry: reference.get_value(env)?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(OfficeRebootView {
            revision: self.0.revision().to_string(),
            rows,
        })
    }

    #[napi]
    pub fn take<'env>(
        &mut self,
        env: &'env Env,
        revision: String,
        ids: Vec<Utf16String>,
        owner: Option<Utf16String>,
    ) -> Result<Vec<Object<'env>>> {
        self.current(&revision)?;
        self.0
            .take(keys(ids), owner.map(|value| value.to_vec()))
            .into_iter()
            .map(|reference| reference.get_value(env))
            .collect()
    }

    #[napi]
    pub fn dismiss(&mut self, env: &Env, revision: String, ids: Vec<Utf16String>) -> Result<u32> {
        self.current(&revision)?;
        let removed = self.0.dismiss(keys(ids));
        let count = removed.len() as u32;
        release(env, removed)?;
        Ok(count)
    }

    #[napi]
    pub fn release(
        &mut self,
        env: &Env,
        owner: Option<Utf16String>,
        keep: Vec<Utf16String>,
        now: f64,
    ) -> Result<()> {
        release(env, self.0.expire(now))?;
        let removed = self.0.release(
            owner.map(|value| value.to_vec()),
            keys(keep).into_iter().collect(),
            now,
        );
        release(env, removed)
    }

    #[napi]
    pub fn begin(&mut self, owner: Option<Utf16String>) -> bool {
        self.0.begin(owner.map(|value| value.to_vec()))
    }

    #[napi]
    pub fn end(&mut self, owner: Option<Utf16String>) {
        self.0.end(&owner.map(|value| value.to_vec()));
    }

    #[napi]
    pub fn reset(&mut self, env: &Env) -> Result<()> {
        release(env, self.0.reset())
    }
}

impl OfficeRebootPlan {
    fn current(&self, revision: &str) -> Result<()> {
        if revision.parse::<u64>().ok() == Some(self.0.revision()) {
            Ok(())
        } else {
            Err(Error::from_reason(
                "The reboot restore offer changed during selection",
            ))
        }
    }
}

fn keys(ids: Vec<Utf16String>) -> Vec<Vec<u16>> {
    ids.into_iter().map(|id| id.to_vec()).collect()
}

fn release(env: &Env, values: impl IntoIterator<Item = ObjectRef>) -> Result<()> {
    let mut result = Ok(());
    for value in values {
        result = result.and(value.unref(env));
    }
    result
}
