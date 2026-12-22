use super::*;
use serde_json::json;

fn initial() -> Receipt {
    Receipt {
        version: 1,
        purpose: Mode::Initial.purpose().into(),
        operation_id: "12345678-1234-4123-8123-123456789abc".into(),
        session_id: "12345678-1234-4123-8123-123456789abd".into(),
        container_id: "a".repeat(64),
        projection_digest: "b".repeat(64),
        account_id: "example account".into(),
        provider: Provider::Openai,
        context_input_digest: "c".repeat(64),
        read_mode: Mode::Initial,
        installed_auth_digest: "d".repeat(64),
        observed_auth_digest: "d".repeat(64),
        token_digest: "e".repeat(64),
        context_digest: "f".repeat(64),
        observed_context_digest: "f".repeat(64),
        home_dev: "1".into(),
        home_ino: "2".into(),
        config_dev: "1".into(),
        config_ino: "3".into(),
    }
}

fn live(initial: &Receipt) -> Receipt {
    Receipt {
        purpose: Mode::Live.purpose().into(),
        read_mode: Mode::Live,
        ..initial.clone()
    }
}

#[test]
fn only_the_requested_receipt_mode_and_exact_fields_are_accepted() {
    let installed = initial();
    let wire = serde_json::to_string(&installed).unwrap();
    assert_eq!(Receipt::read(&wire, Mode::Initial), Some(installed.clone()));
    assert!(Receipt::read(&wire, Mode::Live).is_none());
    assert!(Receipt::read(&format!("{wire:8200}"), Mode::Initial).is_none());
    let double = wire.replacen("\"version\":1", "\"version\":1,\"version\":1", 1);
    assert!(Receipt::read(&double, Mode::Initial).is_none());
    let mut extra = serde_json::to_value(&installed).unwrap();
    extra["secret"] = json!("unexpected field");
    assert!(Receipt::read(&extra.to_string(), Mode::Initial).is_none());
    let mut observed = live(&installed);
    observed.observed_auth_digest = "0".repeat(64);
    observed.observed_context_digest = "1".repeat(64);
    assert!(Receipt::read(&serde_json::to_string(&observed).unwrap(), Mode::Live).is_some());
    assert!(!observed.matches_auth(&installed.installed_auth_digest));
    assert!(observed.matches_installation(&installed));
    observed.purpose = Mode::Initial.purpose().into();
    observed.read_mode = Mode::Initial;
    assert!(Receipt::read(&serde_json::to_string(&observed).unwrap(), Mode::Initial).is_none());
}

#[test]
fn restored_receipt_keeps_the_sealed_digest_after_device_renumbering() {
    let installed = initial();
    let mut observed = live(&installed);
    observed.home_dev = "1024".into();
    observed.config_dev = "1024".into();
    observed.observed_auth_digest = "0".repeat(64);
    let reconstructed = observed.original_receipt(&installed.home_dev).unwrap();
    let digest = "a4b513eb3d211d6abbc4474a6a931d2c491af7199007eae162f66e719f19bd97";
    assert_eq!(installed.digest().as_deref(), Some(digest));
    assert_eq!(reconstructed.digest().as_deref(), Some(digest));
    assert!(!observed.matches_auth(&installed.installed_auth_digest));
    observed.config_ino = "4".into();
    assert_ne!(
        installed.digest(),
        observed.original_receipt("1").unwrap().digest()
    );
    observed.config_dev = "1".into();
    assert!(observed.original_receipt("1").is_none());
}

#[test]
fn reattach_reports_auth_drift_only_after_the_original_installation_matches() {
    let installed = initial();
    let mut observed = live(&installed);
    observed.home_dev = "1024".into();
    observed.config_dev = "1024".into();
    let scope = Scope {
        operation_id: installed.operation_id.clone(),
        session_id: installed.session_id.clone(),
        container_id: installed.container_id.clone(),
        projection_digest: installed.projection_digest.clone(),
        account_id: installed.account_id.clone(),
        provider: installed.provider,
        context_input_digest: installed.context_input_digest.clone(),
    };
    let expected = RetainedInstallation {
        scope: &scope,
        home_dev: "1024",
        home_ino: &installed.home_ino,
        original_device: &installed.home_dev,
        result_digest: &installed.digest().unwrap(),
        auth_digest: Some(&installed.installed_auth_digest),
    };
    let verify = |receipt: &Receipt| expected.verify(&serde_json::to_string(receipt).unwrap());
    assert_eq!(verify(&observed), Ok(installed.token_digest.clone()));
    observed.observed_auth_digest = "0".repeat(64);
    assert_eq!(verify(&observed), Err(ReattachError::AuthChanged));
    observed.config_ino = "4".into();
    assert_eq!(verify(&observed), Err(ReattachError::Unconfirmed));
}

#[test]
fn protocol_accepts_field_reordering_but_refuses_duplicates_and_format_drift() {
    let mut reversed = RECEIPT_FIELDS.to_vec();
    reversed.reverse();
    let mut wire = json!({
        "version": 1, "purpose": "reverie-plan-protocol-v1", "protocol": 2, "receiptFields": reversed,
    });
    assert!(verify_protocol(&wire.to_string()));
    wire["receiptFields"][0] = wire["receiptFields"][1].clone();
    assert!(!verify_protocol(&wire.to_string()));
    wire["receiptFields"] = json!(RECEIPT_FIELDS);
    wire["extra"] = json!(true);
    assert!(!verify_protocol(&wire.to_string()));
}
