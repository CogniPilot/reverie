use super::{Fixture, PASSWORD, Reply, Running, SystemTime, UNIX_EPOCH, account, fs, json};
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha1::Sha1;
use std::{path::Path, time::Duration};

const START: &str = "/api/owner/2fa/start";
const CONFIRM: &str = "/api/owner/2fa/confirm";
const ROTATE: &str = "/api/owner/recovery-codes";
const DISABLE: &str = "/api/owner/2fa/disable";
const EXISTING: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

async fn stable_step() -> u64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let remainder = seconds % 30;
    if remainder >= 28 {
        tokio::time::sleep(Duration::from_secs(30 - remainder)).await;
        return seconds / 30 + 1;
    }
    seconds / 30
}

fn code(secret: &str, step: u64) -> String {
    let (mut value, mut count) = (0u16, 0u8);
    let mut bytes = Vec::new();
    for character in secret.bytes() {
        let digit = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
            .iter()
            .position(|&entry| entry == character)
            .unwrap();
        value = value << 5 | u16::try_from(digit).unwrap();
        count += 5;
        if count >= 8 {
            count -= 8;
            bytes.push((value >> count).to_le_bytes()[0]);
        }
    }
    let mut mac = Hmac::<Sha1>::new_from_slice(&bytes).unwrap();
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = usize::from(hash[19] & 0xf);
    let window = &hash[offset..offset + 4];
    let raw = u32::from_be_bytes(window.try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", raw % 1_000_000)
}

async fn edit(running: &Running, cookie: &str, path: &str, data: Option<Value>) -> Reply {
    let origin = format!("http://{}", running.authority);
    let mut headers = vec![("cookie", cookie), ("origin", origin.as_str())];
    let body = data.map(|value| value.to_string());
    if body.is_some() {
        headers.push(("content-type", "application/json"));
    }
    running
        .call("POST", path, body.as_deref().unwrap_or_default(), &headers)
        .await
}

async fn recover(running: &Running, recovery: &Value) -> Reply {
    let sign_in = running.login("owner", PASSWORD).await;
    assert_eq!(sign_in.json["data"]["next"], "second-factor");
    running
        .post(
            "/api/owner/login/second-factor",
            json!({
                "challenge": sign_in.json["data"]["challenge"], "recoveryCode": recovery,
            }),
        )
        .await
}

#[tokio::test]
async fn enrollment_and_recovery_rotation_survive_restart() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    let running = Running::start(&data.0).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let denied = running
        .call("POST", START, "", &[("cookie", &cookie)])
        .await;
    assert_eq!(denied.status, 403);
    let start = edit(&running, &cookie, START, None).await;
    assert_eq!(start.status, 200, "{}", start.json);
    let enrollment = &start.json["data"];
    let secret = enrollment["secret"].as_str().unwrap();
    assert_eq!(secret.len(), 32);
    assert!(enrollment["qr"].as_str().unwrap().contains("<svg"));
    assert!(
        enrollment["url"]
            .as_str()
            .unwrap()
            .contains(&format!("Reverie%3Aowner?secret={secret}&"))
    );
    let step = stable_step().await;
    let confirmed = edit(
        &running,
        &cookie,
        CONFIRM,
        Some(json!({ "code": code(secret, step - 1) })),
    )
    .await;
    let old = confirmed.json["data"]["recoveryCodes"].as_array().unwrap();
    assert_eq!(old.len(), 10);
    let current_code = json!({ "code": code(secret, step) });
    let rotated = edit(&running, &cookie, ROTATE, Some(current_code.clone())).await;
    let fresh = rotated.json["data"]["recoveryCodes"].as_array().unwrap();
    assert_eq!(fresh.len(), 10);
    assert!(fresh.iter().all(|entry| !old.contains(entry)));
    assert_eq!(
        edit(&running, &cookie, ROTATE, Some(current_code))
            .await
            .status,
        401
    );
    running.stop().await;

    let restarted = Running::start(&data.0).await;
    assert_eq!(recover(&restarted, &old[0]).await.status, 401);
    assert_eq!(recover(&restarted, &fresh[0]).await.status, 200);
    assert_eq!(recover(&restarted, &fresh[0]).await.status, 401);
    let log = fs::read_to_string(data.0.join("owner-auth-audit.jsonl")).unwrap();
    for event in [
        "totp_enabled",
        "recovery_regenerated",
        "recovery_regenerate_failed",
    ] {
        assert!(log.contains(event));
    }
    assert!(!log.contains(secret) && !log.contains(fresh[0].as_str().unwrap()));
    restarted.stop().await;
}

async fn assert_password_and_factor_required(running: &Running, cookie: &str, proof: &str) {
    let wrong = edit(
        running,
        cookie,
        DISABLE,
        Some(json!({ "password":"wrong", "code":proof })),
    )
    .await;
    assert_eq!(wrong.status, 401);
    let missing = edit(
        running,
        cookie,
        DISABLE,
        Some(json!({ "password":PASSWORD })),
    )
    .await;
    assert_eq!(missing.status, 401);
    let removed = edit(
        running,
        cookie,
        DISABLE,
        Some(json!({ "password":PASSWORD, "code":proof })),
    )
    .await;
    assert_eq!(removed.json["data"], json!({"twoFactor":false}));
}

fn assert_disabled(root: &Path) {
    let saved: Value =
        serde_json::from_slice(&fs::read(root.join("owner-auth.json")).unwrap()).unwrap();
    assert!(saved.get("totp").is_none());
    assert!(saved.get("totpPending").is_none());
    assert_eq!(saved["devices"], json!([]));
    assert_eq!(saved["recovery"], json!([]));
}

#[tokio::test]
async fn replacement_and_removal_prove_the_current_factor() {
    let data = Fixture::new();
    let mut primary = account("owner", 1);
    // A remembered browser signs in without consuming the current TOTP step.
    primary["totp"] = json!({"secret": EXISTING, "enabledAt":1, "lastStep":0});
    primary["devices"] = json!([{
        "id":"fixture", "label":"Fixture", "createdAt":1, "expiresAt":9000000000000_u64,
        "hash":"c1cda26362828b69266512052b97cb3729e3b052e4ade47c0a1e3383defe73c7",
    }]);
    data.write("owner-auth.json", primary);
    let running = Running::start(&data.0).await;
    let login = running
        .call(
            "POST",
            "/api/owner/login",
            &json!({"username":"owner","password":PASSWORD}).to_string(),
            &[
                ("cookie", "reverie_owner_device=fixture.proof"),
                ("content-type", "application/json"),
            ],
        )
        .await;
    let cookie = login.cookie();
    assert_eq!(edit(&running, &cookie, START, None).await.status, 400);
    let step = stable_step().await;
    let proof = json!({ "code":code(EXISTING, step) });
    let start = edit(&running, &cookie, START, Some(proof.clone())).await;
    assert_eq!(start.status, 200, "{}", start.json);
    assert_eq!(
        edit(&running, &cookie, START, Some(proof)).await.status,
        401
    );
    let secret = start.json["data"]["secret"].as_str().unwrap();
    assert_ne!(secret, EXISTING);
    let confirmed = edit(
        &running,
        &cookie,
        CONFIRM,
        Some(json!({ "code":code(secret, step - 1) })),
    )
    .await;
    assert_eq!(confirmed.status, 200, "{}", confirmed.json);
    let proof = code(secret, step);
    assert_password_and_factor_required(&running, &cookie, &proof).await;
    assert_disabled(&data.0);
    assert_eq!(
        running.login("owner", PASSWORD).await.json["data"]["next"],
        "done"
    );
    running.stop().await;
}
