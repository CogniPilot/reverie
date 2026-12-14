use super::{Tree, inject, injected};
use crate::{
    StoreError,
    faults::{self, Point},
    owner_account::{
        Operation, Policy,
        audit::{self, CredentialEvent},
        factor::{self, Attempt, Factor, Outcome},
        office_identity, retry, setup, status, transact, verify_service,
    },
    private_fs::{CloseRole, Directory},
};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

const FIRST: &[u8] = b"{\n  \"policy\": \"enforce\",\n  \"name\": \"synthetic\"\n}\n";
const SECOND: &[u8] = b"{\"policy\":\"log\",\"futureField\":\"\\ud800\"}\n";

#[test]
fn public_status_distinguishes_pristine_storage_from_retained_policy_and_roster() {
    let tree = Tree::new();
    let read = || status::primary(&tree.root, Policy::Off).unwrap();
    let initial = read();
    assert!(initial.unclaimed && !initial.configured);
    assert!(initial.policy == Policy::Off);

    let account = tree.root.join("owner-auth.json");
    transact(&account, Operation::Claim, Duration::from_secs(1), |_| {
        Ok(Some(FIRST.to_vec()))
    })
    .unwrap();
    let configured = read();
    assert!(configured.configured && !configured.unclaimed);
    fs::remove_file(&account).unwrap();
    let missing = read();
    assert!(!missing.unclaimed && !missing.configured);
    assert!(missing.policy == Policy::Enforce);

    let roster = tree.root.join("office-people.json");
    fs::write(&roster, r#"{"version":1,"people":[{"id":"00000000-0000-4000-8000-000000000001","name":"Invited","role":"limited","rooms":[]}]}"#).unwrap();
    fs::write(tree.root.join("owner-auth.policy"), b"off\n").unwrap();
    assert!(read().policy == Policy::Enforce);
    fs::remove_file(&roster).unwrap();
    assert!(read().policy == Policy::Off);
}

#[test]
fn owner_audit_appends_installed_records_and_refuses_untrusted_destinations() {
    use serde_json::{Value, json};
    let tree = Tree::new();
    let path = tree.root.join("owner-auth-audit.jsonl");
    audit::append_credential(
        &tree.root,
        "owner",
        1,
        CredentialEvent::OwnerSetup { ip: None },
    )
    .unwrap();
    let entry = r#"{"event":"password_changed","nowMs":2,"detail":{"kept_device":true}}"#;
    audit::append_request(&path, entry).unwrap();
    let content = fs::read_to_string(&path).unwrap();
    let events: Vec<Value> = content
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events,
        [
            json!({"at":"1970-01-01T00:00:00.001Z", "event":"owner_setup"}),
            json!({"at":"1970-01-01T00:00:00.002Z", "event":"password_changed","kept_device":true}),
        ]
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let forged = r#"{"event":"logout_everywhere","nowMs":3,"detail":{"at":"overridden"}}"#;
    assert!(audit::append_request(&path, forged).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
    assert!(audit::append_request(&path, entry).is_err());
    let alias = tree.root.join("alias.jsonl");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    assert!(audit::append_request(&alias, entry).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), content);
}

#[test]
fn owner_audit_keeps_a_torn_predecessor_and_one_readable_new_record() {
    let tree = Tree::new();
    let path = tree.root.join("owner-auth-audit.jsonl");
    audit::append_credential(
        &tree.root,
        "owner",
        1,
        CredentialEvent::OwnerSetup { ip: None },
    )
    .unwrap();
    let mut previous = fs::read(&path).unwrap();
    previous.extend_from_slice(br#"{"event":"incomplete"#);
    fs::write(&path, &previous).unwrap();
    audit::append_credential(
        &tree.root,
        "owner",
        2,
        CredentialEvent::LogoutEverywhere { ip: None },
    )
    .unwrap();
    let next = fs::read(&path).unwrap();
    assert!(next.starts_with(&previous));
    let record: serde_json::Value = serde_json::from_slice(&next[previous.len()..]).unwrap();
    assert_eq!(record["event"], "logout_everywhere");
}

#[test]
fn office_identity_reads_current_roster_and_preserves_javascript_text() {
    let tree = Tree::new();
    let id = "00000000-0000-4000-8000-000000000001";
    let person = tree.root.join("people").join(id);
    fs::create_dir_all(&person).unwrap();
    fs::write(
        person.join("owner-auth.json"),
        br#"{"version":1,"username":"guest","epoch":3,"mustChange":false}"#,
    )
    .unwrap();
    let roster = tree.root.join("office-people.json");
    let text = format!(
        r#"{{"version":1,"people":[{{"id":"{id}","name":"\ufeff\ud800 Guest ","role":"limited","rooms":["\udfff"],"readAt":{{"\ud800":0}},"avatar":"/assets/avatars/pack-151.png"}}]}}"#
    );
    fs::write(&roster, &text).unwrap();
    let guest = office_identity::read(&tree.root, id).unwrap().unwrap();
    assert_eq!(guest.username, "guest");
    assert_eq!(guest.role.name(), "limited");
    assert_eq!(
        guest.name,
        [vec![0xd800], " Guest".encode_utf16().collect()].concat()
    );
    assert_eq!(
        guest.avatar.as_deref(),
        Some("/assets/avatars/pack-151.png")
    );
    assert!(office_identity::read(&tree.root, "../owner").is_err());
    fs::write(
        &roster,
        text.replace(r#""role":"limited""#, r#""role":"limited","disabled":true"#),
    )
    .unwrap();
    assert!(office_identity::read(&tree.root, id).unwrap().is_none());
    fs::write(&roster, text.replace("pack-151.png", "pack-152.png")).unwrap();
    assert!(office_identity::read(&tree.root, id).is_err());
}

#[test]
fn concurrent_totp_checks_persist_one_step_and_preserve_the_rest_of_the_document() {
    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    let raw = format!(
        r#"{{"policy":"enforce","epoch":3,"future":"\ud800","totp":{{"secret":"{secret}","enabledAt":0,"lastStep":0}}}}"#
    );
    assert!(
        transact(&account, Operation::Claim, Duration::ZERO, |_| Ok(Some(
            raw.as_bytes().to_vec()
        )))
        .unwrap()
    );
    let attempt = Attempt {
        account_id: None,
        epoch: 3,
        enabled_at: 0.0,
        secret: secret.to_owned(),
        code: "287082".to_owned(),
        now_ms: 30_000,
    };
    let submit =
        || factor::consume(&account, Duration::from_secs(2), Factor::Totp, &attempt).unwrap();
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(submit);
        let two = submit();
        (one.join().unwrap(), two)
    });
    assert!(matches!(
        (a, b),
        (Outcome::Accepted, Outcome::ReusedCode) | (Outcome::ReusedCode, Outcome::Accepted)
    ));
    let acknowledged = raw.replace(r#""lastStep":0"#, r#""lastStep":1"#);
    assert_eq!(fs::read(&account).unwrap(), acknowledged.as_bytes());
    let replacement = acknowledged.replace(r#""enabledAt":0"#, r#""enabledAt":1"#);
    assert!(
        transact(&account, Operation::Edit, Duration::ZERO, |_| Ok(Some(
            replacement.as_bytes().to_vec()
        )))
        .unwrap()
    );
    assert_eq!(submit(), Outcome::Changed);
    assert_eq!(fs::read(&account).unwrap(), replacement.as_bytes());
}

#[test]
fn service_tokens_are_verified_against_the_current_generation() {
    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let token = "synthetic-service-token";
    let grant = format!(
        r#"{{"policy":"enforce","services":[{{"name":"watcher","hash":"{:x}"}}]}}"#,
        Sha256::digest(token.as_bytes())
    );
    assert!(verify_service(&account, token).unwrap().is_none());
    assert!(
        transact(&account, Operation::Claim, Duration::ZERO, |_| Ok(Some(
            grant.clone().into_bytes()
        )))
        .unwrap()
    );
    let first = verify_service(&account, token).unwrap().unwrap();
    assert_eq!(first.name, "watcher");
    assert!(
        verify_service(&account, "another-synthetic-token")
            .unwrap()
            .is_none()
    );
    assert!(
        transact(&account, Operation::Edit, Duration::ZERO, |_| Ok(Some(
            grant.into_bytes()
        )))
        .unwrap()
    );
    assert_ne!(
        verify_service(&account, token).unwrap().unwrap().generation,
        first.generation
    );
    assert!(
        transact(&account, Operation::Edit, Duration::ZERO, |_| Ok(Some(
            FIRST.to_vec()
        )))
        .unwrap()
    );
    assert!(verify_service(&account, token).unwrap().is_none());
}

#[test]
fn setup_closed_before_publication_leaves_pristine_storage() {
    let tree = Tree::new();
    let request = serde_json::from_str(
        r#"{"nowMs":1,"input":{"username":"fixture","password":"SafePass!27_forTest","confirmation":"SafePass!27_forTest"}}"#,
    )
    .unwrap();
    let receipt =
        setup::claim_primary(&tree.root, Duration::from_secs(1), &request, || false).unwrap();
    assert!(matches!(receipt, setup::Receipt::AlreadyClaimed));
    assert!(setup::primary_is_unclaimed(&tree.root).unwrap());
}

#[test]
fn claim_edit_and_repair_keep_exact_account_bytes_and_sync_the_policy() {
    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let marker = tree.root.join("owner-auth.policy");
    fs::set_permissions(&tree.root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        transact(&account, Operation::Claim, Duration::ZERO, |before| {
            assert!(before.is_none());
            Ok(Some(FIRST.to_vec()))
        })
        .unwrap()
    );
    assert_eq!(fs::read(&account).unwrap(), FIRST);
    assert_eq!(fs::read(&marker).unwrap(), b"enforce\n");
    assert!(
        !transact(&account, Operation::Claim, Duration::ZERO, |_| panic!(
            "duplicate setup"
        ))
        .unwrap()
    );
    assert!(
        transact(&account, Operation::Edit, Duration::ZERO, |before| {
            assert_eq!(before, Some(FIRST));
            Ok(Some(SECOND.to_vec()))
        })
        .unwrap()
    );
    assert_eq!(fs::read(&account).unwrap(), SECOND);
    for path in [&account, &marker] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    fs::remove_file(&marker).unwrap();
    assert!(
        !transact(
            &account,
            Operation::RepairMarker(Policy::Enforce),
            Duration::ZERO,
            |_| panic!("stale policy")
        )
        .unwrap()
    );
    assert!(!marker.exists());
    assert!(
        transact(
            &account,
            Operation::RepairMarker(Policy::Log),
            Duration::ZERO,
            |_| panic!("read current policy")
        )
        .unwrap()
    );
    assert_eq!(fs::read(&marker).unwrap(), b"log\n");
}

#[test]
fn existing_marker_closes_setup_and_external_flock_excludes_the_writer() {
    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let marker = tree.root.join("owner-auth.policy");
    fs::write(&marker, b"enforce\n").unwrap();
    let dir = Directory::open(&tree.root).unwrap();
    let lock = dir.lock_named("owner-auth.json.lock").unwrap();
    let error = transact(&account, Operation::Edit, Duration::ZERO, |_| {
        panic!("locked")
    })
    .unwrap_err();
    assert_eq!(error.code(), "STORE_LOCK_BUSY");
    drop(lock);
    assert!(
        !transact(&account, Operation::Claim, Duration::ZERO, |_| panic!(
            "setup is closed"
        ))
        .unwrap()
    );
    assert!(!account.exists());
    assert!(!transact(&account, Operation::Edit, Duration::ZERO, |_| Ok(None)).unwrap());
    assert_eq!(fs::read(&marker).unwrap(), b"enforce\n");
    assert!(!account.exists());
}

#[test]
fn interrupted_first_claim_leaves_the_enforced_setup_barrier() {
    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let marker = tree.root.join("owner-auth.policy");
    inject(|point, path| {
        if point == Point::BeforeRename && path.join("owner-auth.policy").exists() {
            Err(injected())
        } else {
            Ok(())
        }
    });
    let error = transact(&account, Operation::Claim, Duration::ZERO, |_| {
        Ok(Some(FIRST.to_vec()))
    })
    .unwrap_err();
    assert!(error.is_uncertain());
    assert_eq!(fs::read(marker).unwrap(), b"enforce\n");
    assert!(!account.exists());
    faults::reset();
    assert!(
        !transact(&account, Operation::Claim, Duration::ZERO, |_| panic!(
            "interrupted setup reopened"
        ))
        .unwrap()
    );
}

#[test]
fn account_preparation_faults_preserve_the_previous_account_and_marker() {
    for (write, sync, close) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, false, true),
    ] {
        let tree = Tree::new();
        let account = tree.root.join("owner-auth.json");
        let marker = tree.root.join("owner-auth.policy");
        assert!(
            transact(&account, Operation::Claim, Duration::ZERO, |_| {
                Ok(Some(FIRST.to_vec()))
            })
            .unwrap()
        );
        faults::STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.fail_write = write;
            state.close = close.then_some(CloseRole::Temporary);
        });
        inject(move |point, _| {
            if sync && point == Point::FileSync {
                Err(injected())
            } else {
                Ok(())
            }
        });
        let error = transact(&account, Operation::Edit, Duration::ZERO, |_| {
            Ok(Some(SECOND.to_vec()))
        })
        .unwrap_err();
        assert!(!error.is_uncertain());
        if write && close {
            assert!(matches!(error, StoreError::Finalization { .. }));
        }
        assert_eq!(fs::read(&account).unwrap(), FIRST);
        assert_eq!(fs::read(&marker).unwrap(), b"enforce\n");
        assert_eq!(fs::read_dir(&tree.root).unwrap().count(), 3);
        assert_eq!(tree.fd_count(), 0);
    }
}

#[test]
fn lost_acknowledgment_after_account_publication_remains_uncertain() {
    for failure in [Point::DirectorySync, Point::FileSync] {
        let tree = Tree::new();
        let account = tree.root.join("owner-auth.json");
        let marker = tree.root.join("owner-auth.policy");
        assert!(
            transact(&account, Operation::Claim, Duration::ZERO, |_| {
                Ok(Some(FIRST.to_vec()))
            })
            .unwrap()
        );
        let published = account.clone();
        inject(move |point, _| {
            if point == failure && fs::read(&published).unwrap() == SECOND {
                Err(injected())
            } else {
                Ok(())
            }
        });
        let error = transact(&account, Operation::Edit, Duration::ZERO, |_| {
            Ok(Some(SECOND.to_vec()))
        })
        .unwrap_err();
        assert!(error.is_uncertain());
        assert_eq!(fs::read(&account).unwrap(), SECOND);
        assert_eq!(fs::read(&marker).unwrap(), b"enforce\n");
        assert_eq!(fs::read_dir(&tree.root).unwrap().count(), 3);
        assert_eq!(tree.fd_count(), 0);
    }
}

#[test]
fn concurrent_recovery_checks_consume_once_without_rewriting_other_state() {
    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    let hash = format!("{:x}", Sha256::digest(b"k7qm2xfa9d3p"));
    let raw = format!(
        r#"{{"policy":"enforce","epoch":3,"future":"\ud800","totp":{{"secret":"{secret}","enabledAt":0,"lastStep":0}},"recovery":[{{"hash":"{hash}"}}]}}"#
    );
    assert!(
        transact(&account, Operation::Claim, Duration::ZERO, |_| Ok(Some(
            raw.as_bytes().to_vec()
        )))
        .unwrap()
    );
    let attempt = Attempt {
        account_id: None,
        epoch: 3,
        enabled_at: 0.0,
        secret: secret.to_owned(),
        code: "K7QM-2XFA-9D3P".to_owned(),
        now_ms: 30_000,
    };
    let submit =
        || factor::consume(&account, Duration::from_secs(2), Factor::Recovery, &attempt).unwrap();
    let (a, b) = std::thread::scope(|scope| {
        let one = scope.spawn(submit);
        let two = submit();
        (one.join().unwrap(), two)
    });
    assert!(matches!(
        (a, b),
        (Outcome::Accepted, Outcome::BadCode) | (Outcome::BadCode, Outcome::Accepted)
    ));
    let acknowledged = raw.replace(
        &format!(r#""{hash}"}}"#),
        &format!(r#""{hash}","usedAt":30000}}"#),
    );
    assert_eq!(fs::read(&account).unwrap(), acknowledged.as_bytes());
}

#[test]
fn retry_receipts_use_the_current_generation_without_rewriting_unrelated_fields() {
    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let initial = r#"{"policy":"enforce","epoch":3,"fallback":"\ud800","throttles":{"src:loopback":{"failures":2,"lastFailureAt":500,"lockedUntil":0}}}"#;
    let _ = transact(&account, Operation::Claim, Duration::ZERO, |_| {
        Ok(Some(initial.as_bytes().to_vec()))
    })
    .unwrap();
    let call = |epoch, action, now| {
        let request = serde_json::from_value(serde_json::json!({
            "epoch": epoch, "action": action, "bucket": "src:loopback", "nowMs": now
        }))
        .unwrap();
        retry::dispatch(&account, Duration::ZERO, &request).unwrap()
    };
    assert!(matches!(call(3, "admit", 1_000), retry::Receipt::Admitted));
    assert!(matches!(
        call(3, "failure", 1_000),
        retry::Receipt::Failed { lockout: None }
    ));
    let saved = fs::read(&account).unwrap();
    assert!(matches!(
        call(3, "admit", 1_001),
        retry::Receipt::Deferred {
            retry_after_seconds: 1,
            locked: false
        }
    ));
    assert!(matches!(call(4, "success", 2_000), retry::Receipt::Changed));
    assert_eq!(fs::read(&account).unwrap(), saved);
    assert!(matches!(call(3, "success", 2_000), retry::Receipt::Cleared));
    let cleared = fs::read_to_string(&account).unwrap();
    assert!(cleared.contains(r#""fallback":"\ud800""#));
    assert!(cleared.contains(r#""throttles":{}"#));
}

#[test]
fn native_login_checks_current_device_after_password_work() {
    use crate::owner_account::login::{self, Receipt};

    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let digest = Sha256::digest(b"synthetic-cookie");
    let raw = format!(
        r#"{{"policy":"enforce","epoch":3,"username":"owner","passwordChangedAt":5,"mustChange":false,
        "password":{{"record":"synthetic"}}, "totp":{{"enabledAt":10,"lastStep":0,"secret":"test"}},
        "devices":[{{"id":"device","hash":"{digest:x}","expiresAt":9000000,"lastSeenAt":0}}]}}"#
    );
    assert!(
        transact(&account, Operation::Claim, Duration::ZERO, |_| Ok(Some(
            raw.into_bytes()
        )))
        .unwrap()
    );
    let lookup = serde_json::from_value(serde_json::json!({
        "expected":{"epoch":3},"cookie":"device.synthetic-cookie","nowMs":1000
    }))
    .unwrap();
    assert_eq!(
        login::lookup_device(&account, &lookup).unwrap().as_deref(),
        Some("device")
    );
    let request = serde_json::from_value(serde_json::json!({
        "expected":{"epoch":3},"username":"owner","cookie":"device.synthetic-cookie","bucket":"dev:device","nowMs":1000
    })).unwrap();
    assert!(matches!(
        login::authenticate(&account, Duration::ZERO, &request, |_| true).unwrap(),
        Receipt::Verified {
            remembered: true,
            restricted: false
        }
    ));
    let stored: serde_json::Value = serde_json::from_slice(&fs::read(&account).unwrap()).unwrap();
    assert!(stored["devices"][0]["lastSeenAt"].as_u64().unwrap() >= 1000);
    let outcome = login::authenticate(&account, Duration::ZERO, &request, |_| {
        transact(&account, Operation::Edit, Duration::ZERO, |current| {
            let mut data: serde_json::Value = serde_json::from_slice(current.unwrap()).unwrap();
            data["devices"] = serde_json::json!([]);
            Ok(Some(serde_json::to_vec(&data).unwrap()))
        })
        .unwrap()
    })
    .unwrap();
    assert!(matches!(outcome, Receipt::Changed));
}

#[test]
fn native_login_uses_the_same_record_for_every_username_and_checks_retry_first() {
    use crate::owner_account::login::{self, Receipt};

    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let data = br#"{"policy":"enforce","epoch":3,"username":"owner","passwordChangedAt":5,"mustChange":true,
        "password":{"record":"synthetic"}, "totp":{"enabledAt":10,"lastStep":0,"secret":"test"},
        "throttles":{"src:locked":{"failures":0,"lockedUntil":2000,"lastFailureAt":1000,"lockouts":1}}}"#;
    assert!(
        transact(&account, Operation::Claim, Duration::ZERO, |_| Ok(Some(
            data.to_vec()
        )))
        .unwrap()
    );
    let request = |user, bucket| {
        serde_json::from_value(serde_json::json!({
            "expected":{"epoch":3},"username":user,"bucket":bucket,"nowMs":1000
        }))
        .unwrap()
    };
    let verify = |record: &serde_json::value::RawValue| {
        assert_eq!(record.get(), r#"{"record":"synthetic"}"#);
        true
    };
    assert!(matches!(
        login::authenticate(
            &account,
            Duration::ZERO,
            &request("wrong", "src:free"),
            verify
        )
        .unwrap(),
        Receipt::Invalid
    ));
    assert!(matches!(
        login::authenticate(
            &account,
            Duration::ZERO,
            &request("owner", "src:free"),
            verify
        )
        .unwrap(),
        Receipt::SecondFactor
    ));
    let deferred = login::authenticate(
        &account,
        Duration::ZERO,
        &request("owner", "src:locked"),
        |_| panic!("retry checked first"),
    )
    .unwrap();
    assert!(matches!(
        deferred,
        Receipt::Deferred {
            retry_after_seconds: 1,
            locked: true
        }
    ));
    assert_eq!(fs::read(&account).unwrap(), data);
}

#[test]
fn owner_challenges_route_to_one_account_and_can_be_completed_only_once() {
    use crate::owner_account::challenge::{Challenges, Receipt};

    let tree = Tree::new();
    let account = tree.root.join("owner-auth.json");
    let raw = br#"{"policy":"enforce","epoch":3,"totp":{"enabledAt":0,"lastStep":0,"secret":"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"}}"#;
    assert!(
        transact(&account, Operation::Claim, Duration::ZERO, |_| Ok(Some(
            raw.to_vec()
        )))
        .unwrap()
    );
    let make = |subject, action, now| {
        serde_json::from_value(serde_json::json!({
            "subject": subject, "account": account, "expected": { "epoch": 3 },
            "nowMs": now, "lockWaitMs": 2000, "action": action,
        }))
        .unwrap()
    };
    let mut book = Challenges::default();
    let issue = |book: &mut Challenges| {
        let Receipt::Issued { challenge } = book
            .dispatch(make(
                "guest",
                serde_json::json!({"kind":"issue", "bucket":"src:loopback"}),
                30_000,
            ))
            .unwrap()
        else {
            panic!("challenge issuance required")
        };
        challenge
    };
    let challenge = issue(&mut book);
    let inspect = serde_json::json!({ "kind":"inspect", "challenge": challenge });
    assert!(
        matches!(book.resolve(&challenge, 30_000), Receipt::Route { subject } if subject == "guest")
    );
    assert!(matches!(
        book.dispatch(make("owner", inspect.clone(), 30_000))
            .unwrap(),
        Receipt::Expired
    ));
    assert!(matches!(
        Challenges::default().resolve(&challenge, 30_000),
        Receipt::Expired
    ));
    assert!(matches!(
        book.resolve(&challenge, 330_001),
        Receipt::Expired
    ));
    assert!(
        matches!(book.dispatch(make("guest", inspect, 30_000)).unwrap(), Receipt::Active { bucket } if bucket == "src:loopback")
    );

    let verify = |challenge: &str, code, now| {
        make(
            "guest",
            serde_json::json!({
                "kind":"verify", "challenge": challenge, "factor":"totp", "code":code
            }),
            now,
        )
    };
    assert!(matches!(
        book.dispatch(verify(&challenge, "bad", 30_000)).unwrap(),
        Receipt::Verified {
            result: Outcome::BadCode
        }
    ));
    let blocked = issue(&mut book);
    assert!(matches!(
        book.dispatch_if(verify(&blocked, "287082", 30_000), || false)
            .unwrap(),
        Receipt::Verified {
            result: Outcome::Changed
        }
    ));
    assert_eq!(fs::read(&account).unwrap(), raw);
    assert!(matches!(book.resolve(&blocked, 30_000), Receipt::Expired));
    assert!(matches!(
        book.dispatch(verify(&challenge, "287082", 30_000)).unwrap(),
        Receipt::Verified {
            result: Outcome::Accepted
        }
    ));
    assert!(matches!(
        book.dispatch(verify(&challenge, "359152", 60_000)).unwrap(),
        Receipt::Expired
    ));
    assert!(matches!(book.resolve(&challenge, 60_000), Receipt::Expired));
}
