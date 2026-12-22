use super::{
    Fixture, INVITED, PASSWORD, PrivateTmux, Running, account, cli_reply, owner_cli,
    register_terminal, terminal_office, wait_for_raw_text,
};
use crate::Reply;
use std::time::Duration;
use tokio::{
    io::AsyncWriteExt,
    net::TcpStream,
    time::{sleep, timeout},
};

const WAIT: &str = "/api/sessions/fixture-tab/wait-output";
const PANE: &str = "reverie-ac";

async fn office(data: &Fixture) -> Option<(PrivateTmux, Running, String)> {
    let tmux = PrivateTmux::start(&data.0)?;
    register_terminal(data, tmux.pid());
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let running = terminal_office(data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    Some((tmux, running, cookie))
}

fn count(tmux: &PrivateTmux) -> usize {
    tmux.execute(&["list-clients", "-F", "#{client_control_mode}"])
        .lines()
        .filter(|line| *line == "1")
        .count()
}

async fn clients(tmux: &PrivateTmux, expected: usize) {
    timeout(Duration::from_secs(5), async {
        while count(tmux) != expected {
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("private control clients should attach and release");
}

async fn call(running: &Running, cookie: &str, query: &str) -> Reply {
    running
        .call("GET", &format!("{WAIT}?{query}"), "", &[("cookie", cookie)])
        .await
}

#[tokio::test]
async fn local_output_wait_reads_scrollback_and_matches_literal_live_text() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = office(&data).await else {
        return;
    };
    tmux.type_line(PANE, "%output %0 Prior [History]");
    let _ = wait_for_raw_text(&tmux, "%output %0 Prior [History]").await;
    let history = call(
        &running,
        &cookie,
        "match=%25output+%250+prior+%5Bhistory%5D&nocase=1&from=buffer",
    )
    .await;
    assert_eq!(history.status, 200, "{}", history.json);
    let result = &history.json["data"]["wait"];
    assert_eq!(result["immediate"], true, "{result}");
    assert_eq!(result["matched"], true);
    assert!(
        result["snippet"]
            .as_str()
            .unwrap()
            .contains("%output %0 Prior [History]")
    );

    let fresh = call(&running, &cookie, "match=Prior+%5BHistory%5D&timeout=100").await;
    assert_eq!(fresh.status, 200, "{}", fresh.json);
    assert_eq!(fresh.json["data"]["wait"]["timedOut"], true);
    assert_eq!(fresh.json["data"]["wait"]["timeoutMs"], 1_000);
    clients(&tmux, 0).await;

    let (live, ()) = tokio::join!(
        call(&running, &cookie, "match=LIVE%2Emarker&timeout=4000"),
        async {
            clients(&tmux, 1).await;
            sleep(Duration::from_millis(80)).await;
            tmux.execute(&["send-keys", "-t", PANE, "-l", "LIVE."]);
            sleep(Duration::from_millis(80)).await;
            tmux.execute(&["send-keys", "-t", PANE, "-l", "marker"]);
        },
    );
    assert_eq!(live.status, 200, "{}", live.json);
    assert_eq!(live.json["data"]["wait"]["matched"], true);
    assert_eq!(live.json["data"]["wait"]["immediate"], false);
    clients(&tmux, 0).await;
    running.stop().await;
}

#[tokio::test]
async fn local_output_wait_refuses_invalid_requests_and_ends_on_revocation() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = office(&data).await else {
        return;
    };
    let guest = running.login("invited", PASSWORD).await.cookie();
    assert_eq!(call(&running, &guest, "match=secret").await.status, 403);
    assert_eq!(
        call(&running, &cookie, "match=secret&regex=1").await.status,
        400
    );
    assert_eq!(
        call(&running, &cookie, "match=secret&match=dup")
            .await
            .status,
        400
    );
    clients(&tmux, 0).await;
    let (wait, ()) = tokio::join!(
        call(&running, &cookie, "match=revoked-secret&timeout=5000"),
        async {
            clients(&tmux, 1).await;
            let origin = format!("http://{}", running.authority);
            let logout = running
                .call(
                    "POST",
                    "/api/owner/logout",
                    "",
                    &[("cookie", &cookie), ("origin", &origin)],
                )
                .await;
            assert_eq!(logout.status, 200);
            tmux.type_line(PANE, "revoked-secret");
        },
    );
    assert_eq!(wait.status, 401, "{}", wait.json);
    assert!(!wait.json.to_string().contains("revoked-secret"));
    clients(&tmux, 0).await;
    running.stop().await;
}

#[tokio::test]
async fn local_output_wait_releases_disconnected_clients_and_refuses_replacement_output() {
    let data = Fixture::new();
    let Some((tmux, running, cookie)) = office(&data).await else {
        return;
    };
    let mut client = TcpStream::connect(&running.authority).await.unwrap();
    client.write_all(format!("GET {WAIT}?match=never&timeout=60000 HTTP/1.1\r\nHost: {}\r\nCookie: {cookie}\r\n\r\n", running.authority).as_bytes()).await.unwrap();
    clients(&tmux, 1).await;
    drop(client);
    clients(&tmux, 0).await;

    let (wait, ()) = tokio::join!(
        call(&running, &cookie, "match=replacement-secret&timeout=5000"),
        async {
            clients(&tmux, 1).await;
            sleep(Duration::from_millis(150)).await;
            tmux.execute(&["respawn-pane", "-k", "-t", PANE, "cat"]);
            register_terminal(&data, tmux.pid());
            tmux.type_line(PANE, "replacement-secret");
        },
    );
    assert_eq!(wait.status, 200, "{}", wait.json);
    assert_eq!(wait.json["data"]["wait"]["ended"], true);
    assert_eq!(wait.json["data"]["wait"]["matched"], false);
    assert!(wait.json["data"]["wait"]["snippet"].is_null());
    clients(&tmux, 0).await;
    running.stop().await;
}

#[tokio::test]
#[ignore = "requires REVERIE_TEST_BACKEND and exercises a wait longer than the normal HTTP limit"]
async fn native_cli_wait_output_outlives_the_normal_http_limit() {
    let data = Fixture::new();
    let (tmux, running, cookie) = office(&data).await.unwrap();
    let child = owner_cli(
        &running,
        &cookie,
        &[
            "wait-output",
            "fixture-tab",
            "--match",
            "late-marker",
            "--timeout-ms",
            "35000",
        ],
    )
    .await;
    clients(&tmux, 1).await;
    sleep(Duration::from_secs(31)).await;
    tmux.type_line(PANE, "late-marker");
    let reply = cli_reply(child).await;
    assert_eq!(reply["data"]["wait"]["matched"], true);
    assert!(reply["data"]["wait"]["waitedMs"].as_u64().unwrap() >= 30_000);
    clients(&tmux, 0).await;
    running.stop().await;
}
