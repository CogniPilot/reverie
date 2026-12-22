//! Ordered attached-PTY writes and the outcome of each tracked write.
use super::Scope;
use reverie_contracts::terminal_lane_v1::{
    AttachmentBytes, AttachmentInputOutcome as Outcome, AttachmentInputTag, AttachmentReply,
    Refusal, Registration, RequestId,
};
use reverie_host::{
    terminal_pty::TerminalIo,
    tmux_input::{BufferName, revoke_staged_input},
};
use reverie_store::terminal_receipts::{
    Admission, InputFlight, InputOwner, Reservation, SettledEffect, Tag,
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io, sync::Arc, time::Duration};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    time::{Instant, timeout},
};

const SLOTS: usize = 64;
const BYTES: u32 = 1024 * 1024;
const CLAIM_WINDOW: Duration = Duration::from_secs(30);
const WRITE_DEADLINE: Duration = Duration::from_secs(1);

pub(super) struct Queue {
    staged: Option<Write>,
    budget: Arc<Semaphore>,
    send: mpsc::Sender<Write>,
    tickets: HashMap<RequestId, Ticket>,
    sequence: u64,
}

pub(super) struct Write {
    bytes: Vec<u8>,
    total: usize,
    permit: Permit,
    tracked: bool,
    tag: Option<Tag>,
    result: Option<oneshot::Sender<Outcome>>,
    _budget: OwnedSemaphorePermit,
}

#[derive(PartialEq)]
pub(super) struct Permit {
    pub(super) registration: Registration,
    pub(super) epoch: u64,
}

struct Ticket {
    result: oneshot::Receiver<Outcome>,
    expires: Instant,
}

struct Prepared {
    flight: InputFlight,
    reservation: Reservation,
}

#[derive(Clone)]
enum Intent {
    Tagged(Tag),
    Internal(String),
}

impl Queue {
    pub(super) fn new() -> (Self, mpsc::Receiver<Write>) {
        let (send, incoming) = mpsc::channel(SLOTS);
        (
            Self {
                staged: None,
                budget: Arc::new(Semaphore::new(BYTES as usize)),
                send,
                tickets: HashMap::new(),
                sequence: 0,
            },
            incoming,
        )
    }

    pub(super) fn part(
        &mut self,
        permit: Permit,
        offset: u32,
        total: u32,
        bytes: AttachmentBytes,
        tracked: bool,
        tag: Option<AttachmentInputTag>,
    ) -> Result<AttachmentReply, Refusal> {
        let mut write = if offset == 0 {
            self.staged = None;
            self.stage(total, permit, tracked, tag)?
        } else {
            self.staged
                .take()
                .filter(|write| tag.is_none() && write.permit == permit)
                .ok_or(Refusal::INVALID)?
        };
        let bytes = bytes.into_inner();
        if write.total != total as usize
            || write.tracked != tracked
            || write.bytes.len() != offset as usize
            || bytes.len() > write.total - write.bytes.len()
        {
            return Err(Refusal::INVALID);
        }
        write.bytes.extend(bytes);
        if write.total > write.bytes.len() {
            self.staged = Some(write);
            return Ok(AttachmentReply::Accepted);
        }
        self.enqueue(write)
    }

    fn stage(
        &self,
        total: u32,
        permit: Permit,
        tracked: bool,
        tag: Option<AttachmentInputTag>,
    ) -> Result<Write, Refusal> {
        if total == 0 || total > BYTES {
            return Err(Refusal::INVALID);
        }
        if tag.is_some() && !tracked {
            return Err(Refusal::INVALID);
        }
        let tag = tag.map(parse_tag).transpose()?;
        let budget = self
            .budget
            .clone()
            .try_acquire_many_owned(total)
            .map_err(|_| Refusal::BUSY)?;
        Ok(Write {
            bytes: Vec::with_capacity(total as usize),
            total: total as usize,
            permit,
            tracked,
            tag,
            result: None,
            _budget: budget,
        })
    }

    fn enqueue(&mut self, mut write: Write) -> Result<AttachmentReply, Refusal> {
        let ticket = if write.tracked {
            let now = Instant::now();
            self.tickets.retain(|_, ticket| ticket.expires > now);
            if self.tickets.len() == SLOTS {
                return Err(Refusal::BUSY);
            }
            let id = self
                .sequence
                .checked_add(1)
                .and_then(RequestId::try_new)
                .ok_or(Refusal::UNAVAILABLE)?;
            let (send, result) = oneshot::channel();
            write.result = Some(send);
            Some((
                id,
                Ticket {
                    result,
                    expires: now + CLAIM_WINDOW,
                },
            ))
        } else {
            None
        };
        self.send.try_send(write).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => Refusal::BUSY,
            mpsc::error::TrySendError::Closed(_) => Refusal::REPLACED,
        })?;
        if let Some((id, ticket)) = ticket {
            self.sequence = id.get();
            self.tickets.insert(id, ticket);
            Ok(AttachmentReply::InputQueued { ticket: id })
        } else {
            Ok(AttachmentReply::Accepted)
        }
    }

    pub(super) fn take(&mut self, id: RequestId) -> Option<oneshot::Receiver<Outcome>> {
        let ticket = self.tickets.remove(&id)?;
        (Instant::now() < ticket.expires).then_some(ticket.result)
    }
}

pub(super) async fn run(
    terminal: &TerminalIo,
    scope: &Scope,
    incoming: &mut mpsc::Receiver<Write>,
    owner: Option<&Arc<InputOwner>>,
) -> io::Result<()> {
    while let Some(mut write) = incoming.recv().await {
        let result = deliver(terminal, scope, &mut write, owner).await;
        if let Some(report) = write.result {
            let _ = report.send(result.as_ref().copied().unwrap_or(Outcome::Unconfirmed));
        }
        result?;
    }
    Ok(())
}

pub(super) fn parse_tag(tag: AttachmentInputTag) -> Result<Tag, Refusal> {
    Tag::try_from(reverie_contracts::terminal_api::receipt_query::ReceiptQuery::from(tag))
        .map_err(|_| Refusal::INVALID)
}

async fn deliver(
    terminal: &TerminalIo,
    scope: &Scope,
    write: &mut Write,
    owner: Option<&Arc<InputOwner>>,
) -> io::Result<Outcome> {
    let prepared = match owner {
        Some(owner) => match reserve(
            owner,
            &write.permit.registration,
            &scope.target.socket,
            match write.tag.take() {
                Some(tag) => Intent::Tagged(tag),
                None => Intent::Internal(format!("{:x}", Sha256::digest(&write.bytes))),
            },
        )
        .await
        {
            Ok(prepared) => Some(prepared),
            Err(outcome) => return Ok(outcome),
        },
        None if write.tag.is_some() => return Ok(Outcome::Refused),
        None => None,
    };
    let mut rest = write.bytes.as_slice();
    let written = timeout(
        WRITE_DEADLINE,
        send(terminal, scope, &write.permit, &mut rest),
    )
    .await
    .map_err(io::Error::other)??;
    let outcome = if written {
        Outcome::Written
    } else if rest.len() == write.total {
        Outcome::Refused
    } else {
        return Ok(Outcome::Unconfirmed);
    };
    if let Some((
        owner,
        Prepared {
            flight,
            reservation,
        },
    )) = owner.zip(prepared)
    {
        return Ok(settle(owner, flight, reservation, outcome).await);
    }
    Ok(outcome)
}

async fn reserve(
    owner: &Arc<InputOwner>,
    registration: &Registration,
    socket: &str,
    intent: Intent,
) -> Result<Prepared, Outcome> {
    let flight = owner
        .begin_input(registration.session_id.as_str())
        .ok_or(Outcome::Held)?;
    let (flight, possible) = read_admission(owner, flight, intent.clone()).await?;
    let (flight, possible) = if matches!(possible, Err(Outcome::Held)) {
        let (flight, retired) = retire_previous(owner, flight, socket)
            .await
            .map_err(|_| Outcome::Held)?;
        if !retired {
            return Err(Outcome::Held);
        }
        read_admission(owner, flight, intent).await?
    } else {
        (flight, possible)
    };
    Ok(Prepared {
        flight,
        reservation: possible?,
    })
}

async fn read_admission(
    owner: &Arc<InputOwner>,
    flight: InputFlight,
    intent: Intent,
) -> Result<(InputFlight, Result<Reservation, Outcome>), Outcome> {
    let owner = owner.clone();
    tokio::task::spawn_blocking(move || {
        let admission = match intent {
            Intent::Tagged(tag) => owner.reserve_attachment_input(&flight, tag),
            Intent::Internal(fingerprint) => {
                owner.reserve_internal_attachment_input(&flight, fingerprint)
            }
        };
        let outcome = match admission {
            Ok(Admission::Reserved(reservation)) => Ok(reservation),
            Ok(Admission::Capacity) => Err(Outcome::Refused),
            _ => Err(Outcome::Held),
        };
        (flight, outcome)
    })
    .await
    .map_err(|_| Outcome::Held)
}

async fn settle(
    owner: &Arc<InputOwner>,
    flight: InputFlight,
    reservation: Reservation,
    outcome: Outcome,
) -> Outcome {
    let effect = match outcome {
        Outcome::Written => SettledEffect::Confirmed,
        Outcome::Refused => SettledEffect::Refused,
        _ => return outcome,
    };
    let owner = owner.clone();
    if matches!(
        tokio::task::spawn_blocking(move || owner.settle_input(&flight, &reservation, effect))
            .await,
        Ok(Ok(()))
    ) {
        outcome
    } else if outcome == Outcome::Written {
        Outcome::Unconfirmed
    } else {
        Outcome::Held
    }
}

pub(super) async fn recover_previous(
    owner: &Arc<InputOwner>,
    registration: &Registration,
    socket: &str,
) {
    // Output must still attach when receipt storage is temporarily unavailable.
    // The first write checks the ledger again before it may dispatch.
    if let Some(flight) = owner.begin_input(registration.session_id.as_str()) {
        let _ = retire_previous(owner, flight, socket).await;
    }
}

pub(super) async fn retire_previous(
    owner: &Arc<InputOwner>,
    flight: InputFlight,
    socket: &str,
) -> Result<(InputFlight, bool), Refusal> {
    let (flight, retired, mux) = {
        let owner = owner.clone();
        tokio::task::spawn_blocking(move || {
            let retired = owner.recover_previous_attachment_input(&flight)?;
            let mux = if retired {
                None
            } else {
                owner.previous_mux_input(&flight)?
            };
            Ok::<_, reverie_store::StoreError>((flight, retired, mux))
        })
        .await
        .map_err(|_| Refusal::UNAVAILABLE)?
        .map_err(|_| Refusal::UNAVAILABLE)?
    };
    let Some(mux) = mux else {
        return Ok((flight, retired));
    };
    let buffer = mux
        .operation_id()
        .and_then(BufferName::for_receipt)
        .ok_or(Refusal::UNAVAILABLE)?;
    if !revoke_staged_input(socket, &buffer).await {
        return Err(Refusal::UNAVAILABLE);
    }
    let owner = owner.clone();
    tokio::task::spawn_blocking(move || {
        owner
            .retire_mux_input(&flight, &mux)
            .map_err(|_| Refusal::UNAVAILABLE)?;
        Ok((flight, true))
    })
    .await
    .map_err(|_| Refusal::UNAVAILABLE)?
}

async fn send(
    terminal: &TerminalIo,
    scope: &Scope,
    permit: &Permit,
    rest: &mut &[u8],
) -> io::Result<bool> {
    while !rest.is_empty() {
        let written = scope.with_current(false, |session| {
            let epoch = scope.input_epoch();
            (session.registration == permit.registration && *epoch == permit.epoch)
                .then(|| terminal.try_write(rest))
        });
        let Some(result) = written.flatten() else {
            return Ok(false);
        };
        match result {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => *rest = &rest[count..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                terminal.wait_writable().await?
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reverie_contracts::terminal_lane_v1::SessionId;
    use reverie_core::revision::Generation;

    fn registration(generation: u64) -> Registration {
        Registration {
            session_id: SessionId::parse("session").unwrap(),
            generation: Generation::try_new(generation).unwrap(),
        }
    }

    #[test]
    fn a_replaced_registration_cannot_finish_staged_bytes() {
        let (mut queue, mut incoming) = Queue::new();
        let part = || AttachmentBytes::new(b"a".to_vec()).unwrap();
        let permit = |generation| Permit {
            registration: registration(generation),
            epoch: 0,
        };
        assert_eq!(
            queue.part(permit(1), 0, 2, part(), true, None),
            Ok(AttachmentReply::Accepted)
        );
        assert_eq!(
            queue.part(permit(2), 1, 2, part(), true, None),
            Err(Refusal::INVALID)
        );
        assert_eq!(
            queue.part(permit(2), 0, 2, part(), true, None),
            Ok(AttachmentReply::Accepted)
        );
        let successor = Permit {
            registration: registration(2),
            epoch: 1,
        };
        assert_eq!(
            queue.part(successor, 1, 2, part(), true, None),
            Err(Refusal::INVALID)
        );
        assert!(incoming.try_recv().is_err());

        let Ok(AttachmentReply::InputQueued { ticket }) =
            queue.part(permit(2), 0, 1, part(), true, None)
        else {
            panic!("the new registration did not queue its own input");
        };
        let queued = incoming.try_recv().unwrap();
        assert_eq!(queued.bytes, b"a");
        assert_eq!(queued.permit.registration, registration(2));
        let mut result = queue.take(ticket).unwrap();
        assert!(queue.take(ticket).is_none());
        assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        queued.result.unwrap().send(Outcome::Written).unwrap();
        assert_eq!(result.try_recv(), Ok(Outcome::Written));
    }
}
