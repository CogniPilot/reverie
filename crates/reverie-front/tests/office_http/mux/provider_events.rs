use super::{
    Fixture, INVITED, PASSWORD, PrivateTmux, Running, account, cli_reply, owner_cli,
    terminal_office, wait_for_raw_text,
};
use crate::Reply;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, time::Duration};
use tokio::time::{sleep, timeout};

const SESSION: &str = "fixture-tab";
const PANE: &str = "reverie-ac";
const HOOK: &str = "/api/hook-event";
const SECRET: &str = "synthetic-private-provider-key";
const GENERATION: &str = "fixture-generation-2";
const OLD_GENERATION: &str = "fixture-generation-1";
const SECRET_HEADER: &str = "x-reverie-hook-secret";
const GENERATION_HEADER: &str = "x-reverie-hook-generation";
const JSON: (&str, &str) = ("content-type", "application/json");

fn save_session(data: &Fixture, held: bool) {
    data.write(
        "state.json",
        json!({"sessions": {SESSION: {"id": SESSION, "mode": "claude", "providerDispatchHeld": held}}}),
    );
}

fn process_start(pid: &str) -> String {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .unwrap()
        .rsplit_once(')')
        .unwrap()
        .1
        .split_ascii_whitespace()
        .nth(19)
        .unwrap()
        .to_owned()
}

fn publish(data: &Fixture, tmux: &PrivateTmux) {
    tmux.execute(&[
        "set-environment",
        "-t",
        PANE,
        "REVERIE_HOOK_GENERATION",
        GENERATION,
    ]);
    let identity = tmux.execute(&[
        "display-message",
        "-p",
        "-t",
        "=reverie-ac:",
        "#{pid} #{session_id} #{window_id} #{pane_id} #{pane_pid} #{pane_dead} #{session_name}",
    ]);
    let identity = identity.strip_suffix('\n').unwrap();
    let mut fields = identity.split_ascii_whitespace();
    let server = process_start(fields.next().unwrap());
    let process = process_start(fields.nth(3).unwrap());
    let boot = fs::read("/proc/sys/kernel/random/boot_id").unwrap();
    let mut pane = Sha256::new();
    for part in [
        identity.as_bytes(),
        server.as_bytes(),
        process.as_bytes(),
        &boot,
    ] {
        pane.update((part.len() as u64).to_be_bytes());
        pane.update(part);
    }
    data.write(
        "mux-sessions.json",
        json!([{
            "sessionId": SESSION, "muxName": PANE, "pid": tmux.pid(), "mode": "claude",
            "localProviderHooks": {
                "pane": format!("{:x}", pane.finalize()),
                "generation": format!("{:x}", Sha256::digest(GENERATION)),
            }
        }]),
    );
}

async fn office(data: &Fixture) -> Option<(PrivateTmux, Running, String)> {
    let tmux = PrivateTmux::start(&data.0)?;
    let (running, cookie) = start_office(data, &tmux).await;
    Some((tmux, running, cookie))
}

async fn composer(data: &Fixture) -> Option<(PrivateTmux, Running, String)> {
    let tmux = PrivateTmux::start_with(&data.0, &["sh", "-c", super::composer_submit::COMPOSER])?;
    let _ = wait_for_raw_text(&tmux, "❯").await;
    let (running, cookie) = start_office(data, &tmux).await;
    Some((tmux, running, cookie))
}

async fn start_office(data: &Fixture, tmux: &PrivateTmux) -> (Running, String) {
    publish(data, tmux);
    save_session(data, false);
    let mut credential = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(data.0.join("hook-secret"))
        .unwrap();
    credential.write_all(SECRET.as_bytes()).unwrap();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let running = terminal_office(data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    (running, cookie)
}

async fn report(
    running: &Running,
    event: &str,
    generation: &str,
    secret: &str,
    extra: &[(&str, &str)],
) -> Reply {
    let mut headers = vec![
        JSON,
        (SECRET_HEADER, secret),
        (GENERATION_HEADER, generation),
    ];
    headers.extend_from_slice(extra);
    let body = json!({"event": event, "sessionId": SESSION});
    running
        .call("POST", HOOK, &body.to_string(), &headers)
        .await
}

async fn wait(running: &Running, cookie: &str, query: &str) -> Reply {
    running
        .call(
            "GET",
            &format!("/api/sessions/{SESSION}/wait?{query}"),
            "",
            &[("cookie", cookie)],
        )
        .await
}

#[tokio::test]
async fn provider_wait_accepts_only_new_matching_reports_from_the_confirmed_launch() {
    let data = Fixture::new();
    let Some((_tmux, running, cookie)) = office(&data).await else {
        return;
    };
    let guest = running.login("invited", PASSWORD).await.cookie();
    assert_eq!(wait(&running, &guest, "until=stop").await.status, 403);
    assert_eq!(wait(&running, &cookie, "until=idle").await.status, 400);
    assert_eq!(
        report(&running, "stop", GENERATION, "wrong-secret", &[])
            .await
            .status,
        401
    );
    assert_eq!(
        report(&running, "stop", GENERATION, SECRET, &[("cookie", &cookie)])
            .await
            .status,
        403
    );
    assert_eq!(
        report(&running, "stop", GENERATION, SECRET, &[])
            .await
            .status,
        200
    );

    let fresh = wait(&running, &cookie, "until=stop&timeout=1000");
    let (fresh, stale) = tokio::join!(fresh, async {
        sleep(Duration::from_millis(120)).await;
        report(&running, "stop", OLD_GENERATION, SECRET, &[]).await
    });
    assert_eq!(stale.status, 200);
    assert_eq!(fresh.status, 200, "{}", fresh.json);
    assert_eq!(fresh.json["data"]["wait"]["timedOut"], true);
    assert_eq!(
        fresh.json["data"]["wait"]["signal"],
        serde_json::Value::Null
    );

    let blocked = wait(&running, &cookie, "until=blocked&timeout=5000");
    let delivered = drive_reports(&running, blocked, "permission_prompt").await;
    assert_eq!(delivered.status, 200, "{}", delivered.json);
    assert_eq!(delivered.json["data"]["wait"]["signal"], "blocked");
    assert_eq!(delivered.json["data"]["wait"]["immediate"], false);
    running.stop().await;
}

async fn drive_reports<T>(running: &Running, result: impl Future<Output = T>, event: &str) -> T {
    let reports = async {
        loop {
            sleep(Duration::from_millis(100)).await;
            let posted = report(running, event, GENERATION, SECRET, &[]).await;
            assert_eq!(posted.status, 200, "{}", posted.json);
        }
    };
    tokio::select! {
        result = result => result,
        () = reports => unreachable!(),
    }
}

#[tokio::test]
async fn provider_wait_ends_when_the_exact_pane_is_replaced() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = office(&data).await else {
        return;
    };
    let mut pending = Box::pin(wait(&running, &cookie, "until=stop&timeout=6000"));
    assert!(
        timeout(Duration::from_millis(230), &mut pending)
            .await
            .is_err()
    );
    tmux.execute(&["respawn-pane", "-k", "-t", PANE, "cat"]);
    assert_eq!(
        report(&running, "stop", GENERATION, SECRET, &[])
            .await
            .status,
        200
    );
    let ended = pending.await;
    assert_eq!(ended.status, 200, "{}", ended.json);
    assert_eq!(ended.json["data"]["wait"]["ended"], true);
    assert_eq!(
        ended.json["data"]["wait"]["signal"],
        serde_json::Value::Null
    );
    assert_eq!(wait(&running, &cookie, "until=stop").await.status, 409);
    running.stop().await;
}

#[tokio::test]
async fn provider_wait_ends_on_a_durable_stop_with_the_same_live_pane() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = office(&data).await else {
        return;
    };
    let pid = tmux.pid();
    let mut pending = Box::pin(wait(&running, &cookie, "until=stop&timeout=6000"));
    assert!(
        timeout(Duration::from_millis(230), &mut pending)
            .await
            .is_err()
    );
    data.write(
        "owner-stops/fixture-tab.json",
        json!({"fence":"a".repeat(32),"notAfter":1}),
    );
    assert_eq!(
        report(&running, "stop", GENERATION, SECRET, &[])
            .await
            .status,
        200
    );
    let ended = pending.await;
    assert_eq!(ended.json["data"]["wait"]["ended"], true, "{}", ended.json);
    running.stop().await;

    let restarted = terminal_office(&data).await;
    let owner = restarted.login("owner", PASSWORD).await.cookie();
    assert_eq!(wait(&restarted, &owner, "until=stop").await.status, 409);
    assert_eq!(tmux.pid(), pid);
    restarted.stop().await;
}

#[tokio::test]
async fn provider_wait_rechecks_the_original_reconciliation_after_withdrawal() {
    let data = Fixture::new();
    let Some((_tmux, running, cookie)) = office(&data).await else {
        return;
    };
    save_session(&data, true);
    assert_eq!(wait(&running, &cookie, "until=stop").await.status, 409);
    reconcile(&running, &cookie, "running").await;
    let mut pending = Box::pin(wait(&running, &cookie, "until=stop&timeout=6000"));
    assert!(
        timeout(Duration::from_millis(230), &mut pending)
            .await
            .is_err()
    );
    reconcile(&running, &cookie, "not-running").await;
    reconcile(&running, &cookie, "running").await;
    assert_eq!(
        report(&running, "stop", GENERATION, SECRET, &[])
            .await
            .status,
        200
    );
    let original = pending.await;
    assert_eq!(
        original.json["data"]["wait"]["ended"], true,
        "{}",
        original.json
    );
    let fresh = drive_reports(
        &running,
        wait(&running, &cookie, "until=stop&timeout=5000"),
        "stop",
    )
    .await;
    assert_eq!(
        fresh.json["data"]["wait"]["signal"], "stop",
        "{}",
        fresh.json
    );
    running.stop().await;
}

async fn reconcile(running: &Running, cookie: &str, observation: &str) {
    let origin = format!("http://{}", running.authority);
    let body = json!({"observation": observation});
    let reply = running
        .call(
            "POST",
            "/api/sessions/fixture-tab/provider-hold",
            &body.to_string(),
            &[JSON, ("cookie", cookie), ("origin", &origin)],
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    let expected = if observation == "running" {
        "confirmed"
    } else {
        "not-running"
    };
    assert_eq!(reply.json["data"]["outcome"], expected, "{}", reply.json);
}

#[tokio::test]
async fn submit_and_wait_matches_a_fast_report_after_enter_and_preserves_the_receipt() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = composer(&data).await else {
        return;
    };
    let body = json!({
        "input":"check the receipt\r", "clientId":"combined", "seq":1, "useMux":true,
        "wait":["blocked", "stop"], "waitTimeout":1000,
    });
    let (reply, ()) = tokio::join!(submit(&running, &cookie, &body), async {
        let draft = wait_for_raw_text(&tmux, "check the receipt").await;
        assert!(!draft.contains("submitted 1"), "{draft}");
        assert_eq!(
            report(&running, "permission_prompt", GENERATION, SECRET, &[])
                .await
                .status,
            200
        );
        let _ = wait_for_raw_text(&tmux, "submitted 1: check the receipt").await;
        assert_eq!(
            report(&running, "stop", GENERATION, SECRET, &[])
                .await
                .status,
            200
        );
    });
    assert_eq!(reply.status, 200, "{}", reply.json);
    let sent = &reply.json["data"];
    assert_eq!(sent["wait"]["signal"], "stop", "{sent}");
    assert_eq!(sent["receipt"]["state"], "confirmed", "{sent}");
    assert_eq!(sent["duplicate"], false);

    let again = submit(&running, &cookie, &body).await;
    let repeated = &again.json["data"];
    assert_eq!(repeated["duplicate"], true, "{repeated}");
    assert_eq!(repeated["receipt"], sent["receipt"]);
    assert_eq!(repeated["wait"]["ended"], true);
    let screen = tmux.execute(&["capture-pane", "-p", "-t", PANE]);
    assert!(
        screen.contains("submitted 1: check the receipt"),
        "{screen}"
    );
    assert!(!screen.contains("submitted 2"), "{screen}");
    running.stop().await;
}

#[tokio::test]
async fn submit_and_wait_withholds_enter_when_the_draft_loses_its_provider_authority() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = composer(&data).await else {
        return;
    };
    let body = json!({"input":"keep this draft\r", "clientId":"combined", "seq":1, "useMux":true, "wait":true});
    let (reply, ()) = tokio::join!(submit(&running, &cookie, &body), async {
        let draft = wait_for_raw_text(&tmux, "keep this draft").await;
        assert!(!draft.contains("submitted 1"), "{draft}");
        tmux.execute(&[
            "set-environment",
            "-t",
            PANE,
            "REVERIE_HOOK_GENERATION",
            OLD_GENERATION,
        ]);
    });
    assert_eq!(reply.status, 409, "{}", reply.json);
    let screen = tmux.execute(&["capture-pane", "-p", "-t", PANE]);
    assert!(screen.contains("keep this draft"), "{screen}");
    assert!(!screen.contains("submitted 1"), "{screen}");
    running.stop().await;
}

#[tokio::test]
async fn submit_and_wait_reports_a_timeout_with_the_confirmed_delivery() {
    let data = Fixture::new();
    let Some((_tmux, running, cookie)) = composer(&data).await else {
        return;
    };
    let body = json!({
        "input":"no provider report\r", "clientId":"combined", "seq":1, "useMux":true,
        "wait":"stop", "waitTimeout":1000,
    });
    let reply = submit(&running, &cookie, &body).await;
    assert_eq!(reply.status, 200, "{}", reply.json);
    let sent = &reply.json["data"];
    assert_eq!(sent["delivered"], true, "{sent}");
    assert_eq!(sent["receipt"]["state"], "confirmed", "{sent}");
    assert_eq!(sent["wait"]["timedOut"], true, "{sent}");
    running.stop().await;
}

#[tokio::test]
async fn cli_submits_and_waits_through_one_owner_request() {
    if std::env::var_os("REVERIE_TEST_BACKEND").is_none() {
        return;
    }
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = composer(&data).await else {
        return;
    };
    let cli = owner_cli(
        &running,
        &cookie,
        &[
            "send",
            SESSION,
            "--submit",
            "--text",
            "wait from the CLI",
            "--wait",
            "stop",
            "--timeout-ms",
            "5000",
        ],
    )
    .await;
    let (reply, ()) = tokio::join!(cli_reply(cli), async {
        let _ = wait_for_raw_text(&tmux, "wait from the CLI").await;
        let _ = wait_for_raw_text(&tmux, "submitted 1: wait from the CLI").await;
        assert_eq!(
            report(&running, "stop", GENERATION, SECRET, &[])
                .await
                .status,
            200
        );
    });
    assert_eq!(reply["data"]["receipt"]["state"], "confirmed", "{reply}");
    assert_eq!(reply["data"]["wait"]["signal"], "stop", "{reply}");
    running.stop().await;
}

async fn submit(running: &Running, cookie: &str, body: &serde_json::Value) -> Reply {
    let origin = format!("http://{}", running.authority);
    running
        .call(
            "POST",
            "/api/sessions/fixture-tab/input",
            &body.to_string(),
            &[JSON, ("cookie", cookie), ("origin", &origin)],
        )
        .await
}

#[tokio::test]
async fn provider_wait_cli_uses_the_same_owner_endpoint() {
    if std::env::var_os("REVERIE_TEST_BACKEND").is_none() {
        return;
    }
    let data = Fixture::new();
    let Some((_tmux, running, cookie)) = office(&data).await else {
        return;
    };
    let cli = owner_cli(
        &running,
        &cookie,
        &[
            "wait",
            SESSION,
            "--until",
            "stop,blocked",
            "--timeout-ms",
            "5000",
        ],
    )
    .await;
    let output = drive_reports(&running, cli_reply(cli), "stop").await;
    assert_eq!(output["data"]["wait"]["signal"], "stop");
    assert_eq!(output["data"]["wait"]["until"], json!(["stop", "blocked"]));
    running.stop().await;
}
