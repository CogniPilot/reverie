use super::{
    Fixture, PASSWORD, PrivateTmux, Running, account, cli_reply, owner_cli, register_terminal,
    send_input, terminal_office, wait_for_raw_text,
};
use reverie_contracts::terminal_api::input_fingerprint;
use reverie_store::terminal_receipts::{
    Admission, InputOwner, Reservation, SettledEffect, Tag, reserve, settle_effect,
};
use reverie_store::{StoreError, StoreFault};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::time::Duration;
use tokio::time::{sleep, timeout};

pub(super) const COMPOSER: &str = "printf '❯ '; i=0; while IFS= read -r line; do i=$((i+1)); printf '\\033[2J\\033[Hsubmitted %s: %s\\n❯ ' \"$i\" \"$line\"; done";
const GUARDED_COMPOSER: &str = "printf '%s\\n❯ \\0337\\n⏵⏵ shift+tab to cycle\\0338' \"$1\"; i=0; while IFS= read -r line; do i=$((i+1)); printf '\\033[2J\\033[Hsubmitted %s: %s\\n❯ \\0337\\n⏵⏵ shift+tab to cycle\\0338' \"$i\" \"$line\"; done";
const PROMPT: &str = "the original fixture";
const HOLD: &str = "/api/sessions/fixture-tab/input-hold";

async fn office(data: &Fixture) -> Option<(PrivateTmux, Running, String)> {
    office_with(data, &["sh", "-c", COMPOSER]).await
}

async fn office_with(data: &Fixture, command: &[&str]) -> Option<(PrivateTmux, Running, String)> {
    let tmux = PrivateTmux::start_with(&data.0, command)?;
    register_terminal(data, tmux.pid());
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        "state.json",
        json!({"sessions":{"fixture-tab":{"id":"fixture-tab","mode":"claude"}}}),
    );
    let _ = wait_for_raw_text(&tmux, "❯").await;
    let running = terminal_office(data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    Some((tmux, running, cookie))
}

fn command() -> String {
    json!({"input":format!("{PROMPT}\r"),"clientId":"example","seq":7}).to_string()
}

fn receipt_path(mode: Option<bool>, client_id: &str, seq: u64) -> String {
    guarded_receipt_path(mode, client_id, seq, false)
}

fn guarded_receipt_path(mode: Option<bool>, client_id: &str, seq: u64, idle_only: bool) -> String {
    let units: Vec<_> = format!("{PROMPT}\r").encode_utf16().collect();
    let fingerprint = input_fingerprint(&units, None, mode, idle_only, false);
    format!(
        "/api/sessions/fixture-tab/input-receipt?clientId={client_id}&seq={seq}&fingerprint={fingerprint}"
    )
}

#[tokio::test]
async fn native_idle_submit_checks_the_working_screen_and_preserves_drafts() {
    let data = Fixture::new();
    let Some((tmux, running, _)) = office_with(
        &data,
        &[
            "sh",
            "-c",
            GUARDED_COMPOSER,
            "fixture",
            "✻ Working… (1s · esc to interrupt)",
        ],
    )
    .await
    else {
        return;
    };
    let command = idle_command();
    let refused = send_input(&running, &command).await;
    assert_eq!(refused.status, 409);
    assert!(refused.json.to_string().contains("must be idle"));
    assert!(
        !wait_for_raw_text(&tmux, "esc to interrupt")
            .await
            .contains(PROMPT)
    );
    running.stop().await;

    let data = Fixture::new();
    let (tmux, running, cookie) =
        office_with(&data, &["sh", "-c", GUARDED_COMPOSER, "fixture", "Ready"])
            .await
            .unwrap();
    tmux.execute(&["send-keys", "-t", "reverie-ac", "-l", "foreign draft"]);
    assert_eq!(send_input(&running, &command).await.status, 409);
    assert!(
        !wait_for_raw_text(&tmux, "foreign draft")
            .await
            .contains(PROMPT)
    );
    tmux.execute(&["send-keys", "-t", "reverie-ac", "C-u"]);
    let accepted = send_input(&running, &command).await;
    assert_eq!(accepted.status, 200, "{}", accepted.json);
    let correct = guarded_receipt_path(None, "idle-fixture", 7, true);
    let conflict = receipt_path(None, "idle-fixture", 7);
    wait_for_state(&running, &cookie, &correct, "confirmed").await;
    wait_for_state(&running, &cookie, &conflict, "held").await;
    let screen = wait_for_raw_text(&tmux, &format!("submitted 1: {PROMPT}")).await;
    assert_eq!(send_input(&running, &command).await.status, 200);
    assert_eq!(
        tmux.execute(&["capture-pane", "-p", "-t", "reverie-ac"]),
        screen
    );
    running.stop().await;
}

fn idle_command() -> String {
    json!({"input":format!("{PROMPT}\r"),"clientId":"idle-fixture","seq":7,"ifIdle":true})
        .to_string()
}

async fn wait_for_state(running: &Running, cookie: &str, path: &str, state: &str) -> Value {
    timeout(Duration::from_secs(12), async {
        loop {
            let reply = running.call("GET", path, "", &[("cookie", cookie)]).await;
            assert_eq!(reply.status, 200, "{}", reply.json);
            if reply.json["data"]["state"] == state {
                return reply.json["data"].clone();
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("did not observe {state} for {path}"))
}

async fn seed_typed_unsent(data: &Fixture, original: &Reservation) {
    // A parallel fixture's fork can briefly retain the reservation writer
    // lock until exec. Retry only a refusal before the receipt was edited.
    timeout(Duration::from_secs(3), async {
        loop {
            let result =
                settle_effect(&data.0, "fixture-tab", original, SettledEffect::TypedUnsent);
            if !matches!(&result, Err(StoreError::Io { fault: StoreFault::LockBusy, source })
                if source.kind() == ErrorKind::WouldBlock)
            {
                return result;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the fixture receipt writer lock remained busy")
    .unwrap();
}

#[tokio::test]
async fn native_submit_confirms_a_single_enter_and_recovers_the_receipt_after_restart() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = office(&data).await else {
        return;
    };
    let command = command();
    tmux.execute(&["send-keys", "-t", "reverie-ac", "-l", "foreign draft"]);
    assert_eq!(send_input(&running, &command).await.status, 409);
    assert!(
        !wait_for_raw_text(&tmux, "foreign draft")
            .await
            .contains(PROMPT)
    );
    tmux.execute(&["send-keys", "-t", "reverie-ac", "C-u"]);
    let accepted = send_input(&running, &command).await;
    assert_eq!(accepted.status, 200, "{}", accepted.json);
    assert_eq!(accepted.json["data"], json!({"pending":true}));
    let path = receipt_path(None, "example", 7);
    wait_for_state(&running, &cookie, &path, "pending").await;
    let conflict = receipt_path(Some(false), "example", 7);
    wait_for_state(&running, &cookie, &conflict, "held").await;
    let confirmed = wait_for_state(&running, &cookie, &path, "confirmed").await;
    let screen = wait_for_raw_text(&tmux, &format!("submitted 1: {PROMPT}")).await;
    running.stop().await;

    let restarted = terminal_office(&data).await;
    let cookie = restarted.login("owner", PASSWORD).await.cookie();
    assert_eq!(
        wait_for_state(&restarted, &cookie, &path, "confirmed").await,
        confirmed
    );
    assert_eq!(
        send_input(&restarted, &command).await.json["data"]["pending"],
        true
    );
    assert_eq!(
        tmux.execute(&["capture-pane", "-p", "-t", "reverie-ac"]),
        screen
    );
    restarted.stop().await;
}

#[tokio::test]
async fn native_submit_never_enters_a_changed_draft_or_replacement_pane() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = office(&data).await else {
        return;
    };
    assert_eq!(
        send_input(&running, &command()).await.json["data"]["pending"],
        true
    );
    let _ = wait_for_raw_text(&tmux, PROMPT).await;
    tmux.execute(&["send-keys", "-t", "reverie-ac", "C-u"]);
    tmux.execute(&["send-keys", "-t", "reverie-ac", "-l", "replacement draft"]);
    wait_for_state(&running, &cookie, HOLD, "held").await;
    let screen = wait_for_raw_text(&tmux, "replacement draft").await;
    assert!(!screen.contains("submitted"));
    assert_eq!(send_input(&running, &command()).await.status, 409);
    running.stop().await;

    let data = Fixture::new();
    let (tmux, running, cookie) = office(&data).await.unwrap();
    assert_eq!(
        send_input(&running, &command()).await.json["data"]["pending"],
        true
    );
    let _ = wait_for_raw_text(&tmux, PROMPT).await;
    tmux.execute(&[
        "respawn-pane",
        "-k",
        "-t",
        "reverie-ac",
        "sh",
        "-c",
        COMPOSER,
    ]);
    register_terminal(&data, tmux.pid());
    let _ = wait_for_raw_text(&tmux, "❯").await;
    tmux.execute(&["send-keys", "-t", "reverie-ac", "-l", "replacement pane"]);
    wait_for_state(&running, &cookie, HOLD, "held").await;
    let screen = wait_for_raw_text(&tmux, "replacement pane").await;
    assert!(!screen.contains("submitted"));
    running.stop().await;
}

#[tokio::test]
async fn native_typed_unsent_receipt_preserves_the_original_draft_after_restart() {
    let data = Fixture::new();
    let Some((tmux, running, _)) = office(&data).await else {
        return;
    };
    let write = json!({"input":PROMPT,"clientId":"draft-fixture","seq":1,"useMux":false});
    let reply = send_input(&running, &write.to_string()).await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    let screen = wait_for_raw_text(&tmux, PROMPT).await;
    running.stop().await;

    // Use the subject the native writer observed for this pane. Seed the
    // state left after typing and before an Office restart.
    let path = data.0.join("terminal-input-receipts/fixture-tab.json");
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let subject = saved["recent"][0]["subject"].as_str().unwrap().to_owned();
    let expected = format!("{PROMPT}\r").encode_utf16().collect::<Vec<_>>();
    let tag = Tag {
        client_id: "example".into(),
        seq: 7,
        fingerprint: input_fingerprint(&expected, None, None, false, false),
    };
    {
        let _lease = InputOwner::acquire(&data.0).unwrap();
        let Admission::Reserved(original) = reserve(&data.0, "fixture-tab", tag, subject).unwrap()
        else {
            panic!("the original composer request did not reserve");
        };
        seed_typed_unsent(&data, &original).await;
    }

    let restarted = terminal_office(&data).await;
    let cookie = restarted.login("owner", PASSWORD).await.cookie();
    let path = receipt_path(None, "example", 7);
    wait_for_state(&restarted, &cookie, &path, "typed-unsent").await;
    let reply = send_input(&restarted, &command()).await;
    assert_eq!(reply.status, 409);
    assert!(
        reply
            .json
            .to_string()
            .contains("original text remains unsent")
    );
    assert_eq!(
        tmux.execute(&["capture-pane", "-p", "-t", "reverie-ac"]),
        screen
    );
    restarted.stop().await;
}

#[tokio::test]
#[ignore = "requires REVERIE_TEST_BACKEND pointing to the built native CLI"]
async fn native_cli_submits_and_reads_the_original_composer_receipt() {
    let data = Fixture::new();
    let (_tmux, running, cookie) =
        office_with(&data, &["sh", "-c", GUARDED_COMPOSER, "fixture", "Ready"])
            .await
            .expect("tmux in the native environment");
    let args = [
        "fixture-tab",
        "--text",
        PROMPT,
        "--submit",
        "--if-idle",
        "--request-id",
        "cli-submit",
    ];
    let send_args: Vec<_> = ["send"].into_iter().chain(args).collect();
    let sent = cli_reply(owner_cli(&running, &cookie, &send_args).await).await;
    assert_eq!(sent["data"]["pending"], true);
    let path = guarded_receipt_path(Some(true), "cli-submit", 1, true);
    let confirmed = wait_for_state(&running, &cookie, &path, "confirmed").await;
    let receipt_args: Vec<_> = ["receipt"].into_iter().chain(args).collect();
    let receipt = cli_reply(owner_cli(&running, &cookie, &receipt_args).await).await;
    assert_eq!(receipt["data"], confirmed);
    running.stop().await;
}
