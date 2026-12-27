//! A bulk deletion uses only the requests already selected for this caller.
//! An intervening change skips that subject. An uncertain effect stops the
//! sweep and must propagate to the caller, never count as a confirmed removal.
use reverie_contracts::js_json::{self, Value};
use reverie_core::live_sessions::{
    LiveSessions, SessionAccess,
    deletion::{DeletionRequest, Disposition},
};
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

pub fn review(
    live: &LiveSessions,
    access: SessionAccess,
    endpoint: Endpoint,
    query: &str,
    body: Option<&str>,
) -> Option<Disposition> {
    let request = decode(endpoint, query, body)?;
    Some(live.review_deletion(access, request))
}

pub async fn remove_selected<E, F: Future<Output = Result<bool, E>>>(
    selected: u32,
    mut remove: impl FnMut(u32) -> F,
) -> Result<u32, E> {
    let mut confirmed = 0;
    for index in 0..selected {
        if remove(index).await? {
            confirmed += 1;
        }
    }
    Ok(confirmed)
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
        let result = remove_selected(4, |index| {
            calls.push(index);
            std::future::ready(Ok::<_, ()>(index != 2))
        })
        .await;
        assert_eq!(result, Ok(3));
        assert_eq!(calls, [0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn an_unconfirmed_effect_does_not_replay_or_admit_a_later_row() {
        let mut calls = Vec::new();
        let result = remove_selected(4, |index| {
            calls.push(index);
            std::future::ready((index != 1).then_some(true).ok_or("unconfirmed"))
        })
        .await;
        assert_eq!(result, Err("unconfirmed"));
        assert_eq!(calls, [0, 1]);
    }
}
