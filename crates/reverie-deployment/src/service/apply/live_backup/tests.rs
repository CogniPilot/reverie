use super::*;

#[test]
fn the_office_is_stopped_only_while_little_is_left_to_read() {
    let pending = |entries, bytes| Pending { entries, bytes };
    assert!(admitted(pending(0, 0)).is_ok());
    assert!(admitted(pending(STOPPED_ENTRIES, STOPPED_BYTES)).is_ok());
    for unsettled in [
        pending(STOPPED_ENTRIES + 1, 0),
        pending(1, STOPPED_BYTES + 1),
    ] {
        let error = admitted(unsettled).unwrap_err();
        assert_eq!(error.code(), "DEPLOYMENT_LIVE_BACKUP_UNSETTLED");
        assert_eq!(error.detail().unwrap()["pendingBytes"], unsettled.bytes);
    }
}
