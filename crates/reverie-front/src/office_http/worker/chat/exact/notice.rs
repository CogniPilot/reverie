//! Notice disposition requires independent exact-read evidence for each source.
use super::{Failure, Observed, ReadUse, Reply, Scope, Target, now_ms, problem, response};
use reverie_contracts::chat_notice::{Disposition, ReadPointer, ResolveRequest};
use reverie_core::ids::NativeOperationId;
use reverie_store::chat_database::office_rooms::{NoticeAction, NoticeOutcome};

pub(super) fn decode(bytes: &[u8]) -> Option<ResolveRequest> {
    let input: ResolveRequest = serde_json::from_slice(bytes).ok()?;
    let valid = valid_pointer(&input.room_id, &input.message_id, &input.read_token)
        && (input.disposition == Disposition::Superseded) == input.replacement.is_some()
        && input.replacement.as_ref().is_none_or(|replacement| {
            valid_pointer(
                &replacement.room_id,
                &replacement.message_id,
                &replacement.read_token,
            ) && (replacement.room_id != input.room_id
                || replacement.message_id != input.message_id)
        });
    valid.then_some(input)
}

fn valid_pointer(room: &str, message: &str, token: &str) -> bool {
    let id = |value: &str| (1..=200).contains(&value.encode_utf16().count());
    id(room) && id(message) && NativeOperationId::parse(token).is_ok()
}

struct Proven {
    observed: Observed,
    token: String,
}

impl Proven {
    fn current(&self, scope: &Scope<'_>) -> bool {
        scope.runtime.exact_reads.borrow().verify(
            &self.token,
            &self.observed.key,
            &self.observed.binding,
            self.observed.message.revision(),
            ReadUse::Notice,
        )
    }
}

impl Scope<'_> {
    pub(super) fn resolve_notice(&self, request: ResolveRequest) -> Result<Reply, Failure> {
        let source = self.notice_read(ReadPointer {
            room_id: request.room_id,
            message_id: request.message_id,
            read_token: request.read_token,
        })?;
        let replacement = request
            .replacement
            .map(|pointer| self.notice_read(pointer))
            .transpose()?;
        let action = match (request.disposition, &replacement) {
            (Disposition::Handled, None) => NoticeAction::Handled,
            (Disposition::Stale, None) => NoticeAction::Stale,
            (Disposition::Superseded, Some(other)) => {
                NoticeAction::Superseded(&other.observed.message)
            }
            _ => return Err(Failure::Invalid),
        };
        let provider = &source.observed.binding.instance.provider;
        if replacement
            .as_ref()
            .is_some_and(|other| &other.observed.binding.instance.provider != provider)
        {
            return Err(Failure::Changed);
        }
        let outcome = source
            .observed
            .message
            .resolve_notice(&self.runtime.root, action, &source.token, now_ms, || {
                self.same_live_provider(provider)
                    && source.current(self)
                    && replacement.as_ref().is_none_or(|other| other.current(self))
            })
            .map_err(|_| Failure::Busy)?;
        match outcome {
            NoticeOutcome::Saved(payload) => Ok(response(
                200,
                format!(r#"{{"success":true,"data":{payload}}}"#),
            )),
            NoticeOutcome::Ineligible => Ok(problem(
                404,
                "NOT_FOUND",
                "No eligible notice for this recipient",
            )),
            NoticeOutcome::TooRecent => Ok(problem(
                400,
                "INVALID_INPUT",
                "Only a notice older than 72 hours can be set aside as stale",
            )),
            NoticeOutcome::Changed => Err(Failure::Changed),
        }
    }

    fn notice_read(&self, pointer: ReadPointer) -> Result<Proven, Failure> {
        let target = Target {
            room: pointer.room_id,
            message: pointer.message_id,
        };
        let observed = self.exact_observation(&target)?;
        let proven = Proven {
            observed,
            token: pointer.read_token,
        };
        proven
            .current(self)
            .then_some(proven)
            .ok_or(Failure::Changed)
    }
}
