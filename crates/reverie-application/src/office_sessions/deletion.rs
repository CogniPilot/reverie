//! A bulk deletion uses only the requests already selected for this caller.
//! An intervening change skips that subject. An uncertain effect stops the
//! sweep and must propagate to the caller, never count as a confirmed removal.
use reverie_contracts::{
    js_json::{self, Object, Value},
    session_reply,
};
use reverie_core::live_sessions::{
    LiveSessions, SessionAccess,
    deletion::{DeletionRequest, DetachedDeletion, Disposition, ReviewedDeletion},
};
use reverie_store::main_state::{DetachedRetirement, SavedDeletion};
use std::future::Future;

pub enum Endpoint {
    Single(Vec<u16>),
    Bulk,
}

/// The HTTP adapter supplies decoded query values. Repeated keys are arrays.
/// Only omission on the documented endpoint can imply a destructive default.
fn decode(endpoint: Endpoint, query: &str, body: Option<&str>) -> Option<DeletionRequest> {
    if let Some(body) = body
        && !matches!(js_json::parse_unique(body, 1), Ok(Value::Object(object)) if object.is_empty())
    {
        return None;
    }
    let Value::Object(query) = js_json::parse_unique(query, 2).ok()? else {
        return None;
    };
    match endpoint {
        Endpoint::Bulk => query.is_empty().then_some(DeletionRequest::Bulk),
        Endpoint::Single(id) if id.is_empty() => None,
        Endpoint::Single(id) if query.is_empty() => Some(DeletionRequest::Delete(id)),
        Endpoint::Single(id) if query.len() == 1 => {
            let Value::String(value) = query.get("killMux")? else {
                return None;
            };
            match String::from_utf16(value).ok()?.as_str() {
                "true" => Some(DeletionRequest::Delete(id)),
                "false" => Some(DeletionRequest::Detach(id)),
                _ => None,
            }
        }
        Endpoint::Single(_) => None,
    }
}

pub struct Review(Selection);

enum Selection {
    Reply(String),
    Detached(SavedDeletion),
    Live(ReviewedDeletion),
    Bulk(Vec<ReviewedDeletion>),
}

pub struct Dispatch<T>(Pending<T>);

enum Pending<T> {
    Reply(String),
    Live(T),
    Bulk(Vec<T>),
}

fn conflict(message: &str) -> String {
    session_reply::error("CONFLICT", message.encode_utf16().collect())
}

fn changed() -> String {
    conflict("The original session changed or is already closing")
}

fn invalid() -> Review {
    Review(Selection::Reply(session_reply::error(
        "INVALID_INPUT",
        "Invalid session deletion request".encode_utf16().collect(),
    )))
}

pub fn review(
    live: &LiveSessions,
    access: SessionAccess,
    endpoint: Endpoint,
    query: &str,
    body: Option<&str>,
    saved: impl FnOnce(DetachedDeletion) -> Option<SavedDeletion>,
) -> Review {
    let Some(request) = decode(endpoint, query, body) else {
        return invalid();
    };
    Review(match live.review_deletion(access, request) {
        Disposition::Absent(id) => Selection::Reply(session_reply::missing(id)),
        Disposition::Busy => Selection::Reply(changed()),
        Disposition::Detached(request) => {
            let Some(selected) = saved(request) else {
                return invalid();
            };
            Selection::Detached(selected)
        }
        Disposition::Live(row) => Selection::Live(row),
        Disposition::Bulk(rows) => Selection::Bulk(rows),
    })
}

impl Review {
    /// Capture every original transport before the first asynchronous stop.
    /// Detached retirement runs synchronously inside the saved writer's guard.
    pub fn dispatch<T, E>(
        self,
        mut capture: impl FnMut(ReviewedDeletion) -> Result<T, E>,
        retire: impl FnOnce(SavedDeletion) -> Result<DetachedRetirement, E>,
        announce: impl FnOnce(Vec<u16>) -> Result<(), E>,
    ) -> Result<Dispatch<T>, E> {
        Ok(Dispatch(match self.0 {
            Selection::Reply(reply) => Pending::Reply(reply),
            Selection::Detached(ticket) => {
                let id = ticket.id().to_vec();
                Pending::Reply(match retire(ticket)? {
                    DetachedRetirement::Absent => session_reply::missing(id),
                    DetachedRetirement::Changed | DetachedRetirement::Held => {
                        conflict("The saved session is being restored or has changed")
                    }
                    DetachedRetirement::Removed | DetachedRetirement::Preserved => {
                        announce(id)?;
                        session_reply::success(Object::default())
                    }
                })
            }
            Selection::Live(row) => Pending::Live(capture(row)?),
            Selection::Bulk(rows) => {
                Pending::Bulk(rows.into_iter().map(capture).collect::<Result<_, E>>()?)
            }
        }))
    }
}

impl<T> Dispatch<T> {
    pub async fn finish<E, F: Future<Output = Result<bool, E>>>(
        self,
        mut remove: impl FnMut(T) -> F,
    ) -> Result<String, E> {
        match self.0 {
            Pending::Reply(reply) => Ok(reply),
            Pending::Live(row) => Ok(if remove(row).await? {
                session_reply::success(Object::default())
            } else {
                changed()
            }),
            Pending::Bulk(rows) => {
                let mut confirmed = 0_u32;
                for row in rows {
                    if remove(row).await? {
                        confirmed += 1;
                    }
                }
                let mut data = Object::default();
                data.set("killed", Value::Number(f64::from(confirmed)));
                Ok(session_reply::success(data))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_detach_cannot_become_a_stop() {
        let single = || Endpoint::Single(vec![1]);
        assert!(matches!(
            decode(single(), r#"{"killMux":"false"}"#, None),
            Some(DeletionRequest::Detach(_))
        ));
        for query in ["{}", r#"{"killMux":"true"}"#] {
            assert!(matches!(
                decode(single(), query, Some("{}")),
                Some(DeletionRequest::Delete(_))
            ));
        }
        for query in [
            r#"{"killMux":["false","false"]}"#,
            r#"{"killMux":"false","killMux":"true"}"#,
            r#"{"killMux":false}"#,
            r#"{"killMux":null}"#,
            r#"{"killMux":"False"}"#,
            r#"{"killMux":"false","id":"other"}"#,
            r#"{"killmux":"false"}"#,
            "null",
            "[]",
            "",
        ] {
            assert!(decode(single(), query, None).is_none());
        }
    }

    #[test]
    fn no_single_session_request_can_turn_into_a_sweep() {
        assert!(decode(Endpoint::Single(Vec::new()), "{}", None).is_none());
        assert!(matches!(
            decode(Endpoint::Bulk, "{}", None),
            Some(DeletionRequest::Bulk)
        ));
        for narrow in [r#"{"killMux":"false"}"#, r#"{"id":"only-this-one"}"#] {
            assert!(decode(Endpoint::Bulk, narrow, None).is_none());
            assert!(decode(Endpoint::Bulk, "{}", Some(narrow)).is_none());
            assert!(decode(Endpoint::Single(vec![1]), "{}", Some(narrow)).is_none());
        }
    }

    #[tokio::test]
    async fn skips_changed_rows_and_counts_only_publications() {
        let mut calls = Vec::new();
        let result = Dispatch(Pending::Bulk(vec![0, 1, 2, 3]))
            .finish(|index| {
                calls.push(index);
                std::future::ready(Ok::<_, ()>(index != 2))
            })
            .await;
        assert_eq!(result.unwrap(), r#"{"success":true,"data":{"killed":3}}"#);
        assert_eq!(calls, [0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn an_unconfirmed_effect_does_not_replay_or_admit_a_later_row() {
        let mut calls = Vec::new();
        let result = Dispatch(Pending::Bulk(vec![0, 1, 2, 3]))
            .finish(|index| {
                calls.push(index);
                std::future::ready((index != 1).then_some(true).ok_or("unconfirmed"))
            })
            .await;
        assert_eq!(result, Err("unconfirmed"));
        assert_eq!(calls, [0, 1]);
    }
}
