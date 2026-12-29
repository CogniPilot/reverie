use super::*;

const ID: &str = "__proto__";
const SESSION: &str = r#"{"id":"__proto__","mode":"claude","owner":"\ud800","workingDir":"/workspace","opaque":"\ud801"}"#;
const OLDER: &str = "22222222-2222-2222-2222-222222222222";
const ATTEMPT: &str = "12121212-1212-1212-1212-121212121212";

fn row(attempt: &str) -> String {
    format!(
        r#"{{"version":1,"phase":"dispatch-intent","attemptId":"{attempt}","sessionId":"__proto__","owner":"\ud800","mode":"claude","transport":"local-mux","configurationDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#
    )
}

fn id() -> Vec<u16> {
    ID.encode_utf16().collect()
}

#[test]
fn updates_one_session_and_retains_unrelated_values_byte_for_byte() {
    let nested = format!("{}0{}", "[".repeat(300), "]".repeat(300));
    let base = format!(
        r#"{{"sessions":{{"12":{{"spelling":"\ud802"}}, "6": null}},"settings":{nested},"other":1.650e+03}}"#
    );
    let expected = row(ATTEMPT).replace("local-mux", "native-ordinary");
    let updated = project(
        &base,
        &id(),
        None,
        Change::Launch {
            intent: &expected,
            snapshot: SESSION,
        },
    )
    .unwrap();
    let snapshot = Members::read(&updated).unwrap();
    assert_eq!(snapshot.named("settings").unwrap().unwrap(), nested);
    assert_eq!(snapshot.named("other").unwrap(), Some("1.650e+03"));
    assert_eq!(
        snapshot.named("sessions").unwrap().unwrap(),
        format!(r#"{{"6":null,"12":{{"spelling":"\ud802"}},"__proto__":{SESSION}}}"#)
    );
    assert!(
        LaunchHistory::from_json(snapshot.named(STATE_KEY).unwrap())
            .unwrap()
            .holds(&id())
    );
    let retired = project(
        &updated,
        &id(),
        Some(&expected),
        Change::RetireStopped { snapshot: SESSION },
    )
    .unwrap();
    let retired = Members::read(&retired).unwrap();
    assert!(
        !LaunchHistory::from_json(retired.named(STATE_KEY).unwrap())
            .unwrap()
            .holds(&id())
    );
}

#[test]
fn refuses_removal_of_a_replacement_and_rejects_an_unrelated_snapshot() {
    let base = r#"{"sessions":{}}"#;
    let current = row(ATTEMPT);
    let older = row(OLDER);
    let foreign = SESSION.replace("\\ud800", "another-owner");
    assert!(
        project(
            base,
            &id(),
            None,
            Change::Launch {
                intent: &current,
                snapshot: &foreign
            }
        )
        .is_err()
    );
    let started = project(
        base,
        &id(),
        None,
        Change::Launch {
            intent: &current,
            snapshot: SESSION,
        },
    )
    .unwrap();
    assert!(
        project(
            &started,
            &id(),
            Some(&current),
            Change::RetireStopped { snapshot: SESSION }
        )
        .is_err()
    );
    assert!(
        project(
            &started,
            &id(),
            Some(&older),
            Change::RetireStopped { snapshot: SESSION }
        )
        .is_err()
    );
    assert!(
        project(
            &started,
            &id(),
            Some(&current),
            Change::RetireUnused {
                restore: Some(&current)
            }
        )
        .is_err()
    );
    let restored = project(
        &started,
        &id(),
        Some(&current),
        Change::RetireUnused {
            restore: Some(&older),
        },
    )
    .unwrap();
    let restored = Members::read(&restored).unwrap();
    assert_eq!(
        LaunchHistory::from_json(restored.named(STATE_KEY).unwrap())
            .unwrap()
            .rows
            .get_units(&id()),
        Some(&intent(&id(), &older).unwrap())
    );
}

#[test]
fn refuses_unconfirmed_history_or_ambiguous_target_keys() {
    let current = row(ATTEMPT);
    for base in [
        r#"{"sessions":{},"__providerLaunchIntentsV1":{"version":1,"kind":"unconfirmed","rows":{}}}"#,
        r#"{"sessions":{"__proto__":null,"__proto__":null}}"#,
        r#"{"sessions":{},"sessions":{}}"#,
        r#"{"sessions":{},"extension":[1,]}"#,
    ] {
        assert!(
            project(
                base,
                &id(),
                None,
                Change::Launch {
                    intent: &current,
                    snapshot: SESSION
                }
            )
            .is_err()
        );
    }
}

#[test]
fn reads_selected_hold_with_an_unrelated_legacy_session_name() {
    let base = r#"{"sessions":{"\ud800":{"id":"\ud800"},"known":{"id":"known","mode":"shell"}},"__providerLaunchIntentsV1":{"kind":"unconfirmed","version":1,"rows":{}}}"#;
    let known: Vec<_> = "known".encode_utf16().collect();
    let found = read_session(base, &known).unwrap().unwrap();
    assert!(found.launch_held);
    assert_eq!(
        found.session.get("mode"),
        Some(&Value::String("shell".encode_utf16().collect()))
    );
    assert!(read_session(base, &[0xd800]).unwrap().is_some());
    assert!(read_session(base, &id()).unwrap().is_none());
}
