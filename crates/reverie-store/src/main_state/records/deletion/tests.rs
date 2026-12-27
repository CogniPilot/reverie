use super::{DetachedRetirement, SavedDeletion, SessionFragments};
use reverie_core::live_sessions::{
    LiveSessions, SessionAccess,
    deletion::{DeletionRequest, Disposition},
};

const ROW: &str = r#"{"id":"tab","owner":"one"}"#;

fn id() -> Vec<u16> {
    "tab".encode_utf16().collect()
}

fn select(rows: &SessionFragments, live: &LiveSessions, admin: bool) -> SavedDeletion {
    let actor = SessionAccess::for_user(true, admin, "one".encode_utf16().collect());
    let request = DeletionRequest::Delete(id());
    let Disposition::Detached(request) = live.review_deletion(actor, request) else {
        panic!("expected a saved lookup");
    };
    rows.select_detached(request)
}

#[test]
fn missing_and_inaccessible_rows_cannot_be_targeted_by_a_later_insert() {
    let live = LiveSessions::default();
    let mut rows = SessionFragments::default();
    let missing = select(&rows, &live, false);
    rows.set(id(), ROW.into()).unwrap();
    assert_eq!(
        rows.retire_detached(&live, missing),
        Ok(DetachedRetirement::Absent)
    );
    assert_eq!(rows.get(&id()), Some(ROW));
    for row in [r#"{"owner":"two"}"#, r#"{"owner":""}"#, "{}"] {
        rows.set(id(), row.into()).unwrap();
        let hidden = select(&rows, &live, false);
        assert_eq!(
            rows.retire_detached(&live, hidden),
            Ok(DetachedRetirement::Absent)
        );
        assert_eq!(rows.get(&id()), Some(row));
        let admin = select(&rows, &live, true);
        assert_eq!(
            rows.retire_detached(&live, admin),
            Ok(DetachedRetirement::Removed)
        );
        assert_eq!(rows.get(&id()), None);
    }
}

#[test]
fn identical_replacement_and_a_different_saved_registry_are_stale() {
    let live = LiveSessions::default();
    let mut rows = SessionFragments::default();
    rows.set(id(), ROW.into()).unwrap();
    let original = select(&rows, &live, false);
    rows.set(id(), r#"{"id":"tab","owner":"two"}"#.into())
        .unwrap();
    rows.set(id(), ROW.into()).unwrap();
    assert_eq!(
        rows.retire_detached(&live, original),
        Ok(DetachedRetirement::Changed)
    );
    let current = select(&rows, &live, false);
    let mut other = SessionFragments::default();
    other.set(id(), ROW.into()).unwrap();
    assert_eq!(
        other.retire_detached(&live, current),
        Ok(DetachedRetirement::Changed)
    );
    assert_eq!(rows.get(&id()), Some(ROW));
    assert_eq!(other.get(&id()), Some(ROW));
}

#[test]
fn only_the_original_unheld_live_registry_may_complete_a_deletion() {
    let mut live = LiveSessions::default();
    let mut rows = SessionFragments::default();
    rows.set(id(), ROW.into()).unwrap();
    let first = select(&rows, &live, false);
    let second = select(&rows, &live, false);
    assert_eq!(
        rows.retire_detached(&LiveSessions::default(), first),
        Ok(DetachedRetirement::Held)
    );
    let _claim = live.claim_vacancy(id()).unwrap();
    assert_eq!(
        rows.retire_detached(&live, second),
        Ok(DetachedRetirement::Held)
    );
    assert_eq!(rows.get(&id()), Some(ROW));
}

#[test]
fn explicit_ids_must_match_and_legacy_pinned_rows_keep_their_data() {
    let live = LiveSessions::default();
    let mut rows = SessionFragments::default();
    for row in [r#"{"id":"other"}"#, r#"{"id":null}"#, r#"{"id":1}"#] {
        rows.set(id(), row.into()).unwrap();
        let ticket = select(&rows, &live, true);
        assert_eq!(
            rows.retire_detached(&live, ticket),
            Ok(DetachedRetirement::Changed)
        );
        assert_eq!(rows.get(&id()), Some(row));
    }
    rows.set(id(), r#"{"owner":"one","pinned":true,"pid":23}"#.into())
        .unwrap();
    let ticket = select(&rows, &live, false);
    assert_eq!(
        rows.retire_detached(&live, ticket),
        Ok(DetachedRetirement::Preserved)
    );
    assert_eq!(
        rows.get(&id()),
        Some(r#"{"owner":"one","pinned":true,"pid":null,"status":"stopped"}"#)
    );
}
