//! Preserve exact session-object custody across an asynchronous audit write.
use super::chat_window::new_chat_id;
use napi::bindgen_prelude::{
    Env, Function, Object, ObjectFinalize, ObjectRef, Unknown, Utf16String,
};
use napi::{Error, Result, ValueType};
use napi_derive::napi;
use reverie_core::chat_read::{Binding, Pid, ReadUse, Receipt, Receipts, Scope};
use sha2::{Digest, Sha256};

#[napi(object)]
pub struct OfficeExactReadKey {
    pub session_id: Utf16String,
    pub room_id: Utf16String,
    pub message_id: Utf16String,
}

impl From<OfficeExactReadKey> for Scope {
    fn from(key: OfficeExactReadKey) -> Self {
        Self {
            session: key.session_id.to_vec(),
            room: key.room_id.to_vec(),
            message: key.message_id.to_vec(),
        }
    }
}

#[napi(object)]
pub struct OfficeExactReadBinding<'env> {
    pub session: Option<Object<'env>>,
    pub employee_id: Option<Utf16String>,
}

#[napi(object)]
pub struct OfficeExactReadCheck {
    pub key: OfficeExactReadKey,
    pub token: String,
    pub purpose: String,
    pub now: f64,
}

#[napi(custom_finalize)]
#[derive(Default)]
pub struct OfficeChatReads {
    receipts: Receipts<ObjectRef>,
}

impl ObjectFinalize for OfficeChatReads {
    fn finalize(self, env: Env) -> Result<()> {
        release(&env, self.receipts.into_receipts())
    }
}

#[napi]
impl OfficeChatReads {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn issue(
        &mut self,
        env: &Env,
        key: OfficeExactReadKey,
        observed: OfficeExactReadBinding<'_>,
        content: String,
        now: f64,
    ) -> Result<Option<String>> {
        release(env, self.receipts.expire(now))?;
        let Some(session) = observed.session else {
            return Ok(None);
        };
        let pid = read_pid(&session)?;
        if pid == Pid::Stopped || !self.receipts.has_capacity() {
            return Ok(None);
        }
        let token = new_chat_id().map_err(Error::from_reason)?;
        let inserted = self.receipts.insert(token.clone(), || -> Result<_> {
            let binding = Binding {
                instance: session.create_ref()?,
                pid,
                employee: observed.employee_id.map(|id| id.to_vec()),
            };
            Ok(Receipt::new(key.into(), binding, digest(&content), now))
        })?;
        if !inserted {
            return Err(Error::from_reason(
                "Could not reserve a unique exact-read receipt",
            ));
        }
        Ok(Some(token))
    }

    #[napi]
    pub fn check<'env>(
        &mut self,
        env: &'env Env,
        check: OfficeExactReadCheck,
        observed: OfficeExactReadBinding<'env>,
        snapshot: Function<'env, (), String>,
        clock: Function<'env, (), f64>,
    ) -> Result<String> {
        let use_as = purpose(&check.purpose)?;
        let token = &check.token;
        let Some(receipt) = self
            .receipts
            .get(token, &check.key.into(), check.now, use_as)
        else {
            return Ok("missing".to_owned());
        };
        let Some(session) = observed.session else {
            return Ok("binding".to_owned());
        };
        if !matches_binding(
            env,
            &receipt.binding,
            session,
            observed.employee_id.as_deref(),
        )? {
            return Ok("binding".to_owned());
        }
        if !receipt.same_version(digest(&snapshot.call(())?), clock.call(())?) {
            return Ok("changed".to_owned());
        }
        if use_as == ReadUse::BeginAck && !self.receipts.begin_ack(token) {
            return Err(Error::from_reason(
                "Exact-read receipt changed during validation",
            ));
        }
        Ok("verified".to_owned())
    }

    #[napi]
    pub fn release_ack(&mut self, env: &Env, token: String) -> Result<()> {
        release(env, self.receipts.finish_ack(&token))
    }

    #[napi]
    pub fn clear(&mut self, env: &Env) -> Result<()> {
        release(env, std::mem::take(&mut self.receipts).into_receipts())
    }
}

fn release(env: &Env, receipts: impl IntoIterator<Item = Receipt<ObjectRef>>) -> Result<()> {
    let mut result = Ok(());
    for read in receipts {
        result = result.and(read.binding.instance.unref(env));
    }
    result
}

fn purpose(value: &str) -> Result<ReadUse> {
    match value {
        "notice" => Ok(ReadUse::Notice),
        "begin" => Ok(ReadUse::BeginAck),
        "finish" => Ok(ReadUse::FinishAck),
        _ => Err(Error::from_reason("Unknown exact-read receipt use")),
    }
}

fn matches_binding<'env>(
    env: &'env Env,
    binding: &Binding<ObjectRef>,
    current: Object<'env>,
    employee: Option<&[u16]>,
) -> Result<bool> {
    if binding.employee.as_deref() != employee || binding.pid != read_pid(&current)? {
        return Ok(false);
    }
    env.strict_equals(binding.instance.get_value(env)?, current)
}

pub(super) fn read_pid(session: &Object<'_>) -> Result<Pid> {
    let Some(raw) = session.get::<Unknown<'_>>("pid")? else {
        return Ok(Pid::Absent);
    };
    match raw.get_type()? {
        ValueType::Null => Ok(Pid::Stopped),
        ValueType::Number => {
            Ok(Pid::Running(session.get::<f64>("pid")?.ok_or_else(
                || Error::from_reason("Live process changed during observation"),
            )?))
        }
        _ => Err(Error::from_reason("Invalid live process ID")),
    }
}

fn digest(content: &str) -> [u8; 32] {
    Sha256::digest(content.as_bytes()).into()
}
