use super::{Fixture, INVITED, PASSWORD, Running, account};
use reverie_contracts::subscription_profiles_v1::FILE_NAME;
use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[tokio::test]
async fn standalone_owner_reads_provider_quota_and_the_same_terminal_report() {
    let data = Fixture::new();
    let (office, reset) = quota_office(&data).await;
    assert_read_permissions(&office).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let headers = [("cookie", owner.as_str())];
    let view = read_quota(&office, &headers).await;
    let quota = &view["data"]["accounts"][0];
    assert_eq!(
        quota["sessions"],
        json!([{"id":"s-a","name":"Ada","mode":"codex","status":"running"}])
    );
    assert_eq!(quota["usageSource"], "provider");
    assert_eq!(
        quota["pace"]["weekReset"].as_f64(),
        Some((reset * 1000) as f64)
    );
    assert_eq!(quota["bankedResets"]["availableCount"].as_f64(), Some(2.0));
    assert_eq!(view["data"]["gpu"]["utilization"].as_f64(), Some(27.0));
    assert!(quota.get("configDir").is_none());
    assert_terminal_report(&office, &headers).await;
    fs::remove_file(data.0.join("team-config/auth.json")).unwrap();
    let removed = office.call("GET", "/api/plans", "", &headers).await;
    assert_eq!(removed.json["data"]["accounts"][0]["status"], "signed-out");
    assert!(removed.json["data"]["accounts"][0]["pace"]["weekly"].is_null());
    office.stop().await;
}

async fn quota_office(data: &Fixture) -> (Running, u64) {
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let config = data.0.join("team-config");
    data.write(FILE_NAME, json!([
        {"id":"team","label":"Team Codex","provider":"openai","configDir":config,"openCodeDataDir":config}
    ]));
    data.write(
        "team-config/auth.json",
        json!({"fixture": "no real credential"}),
    );
    data.write("state.json", json!({"sessions":{
        "s-a":{"name":"Ada","mode":"codex","status":"running","subscriptionProfile":{"id":"team"}},
        "s-other":{"name":"Invited","mode":"codex","owner":INVITED,"subscriptionProfile":{"id":"team"}}
    }}));
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let now = u64::try_from(elapsed.as_millis()).unwrap();
    let reset = elapsed.as_secs() + 86_400;
    let gpu = data.0.join("gpu.json");
    data.write(
        "gpu.json",
        json!({"updatedAt":now,"gpus":[
            {"utilization":27,"memoryUsedMb":1024,"memoryTotalMb":4096}
        ]}),
    );
    write_codex_fixture(data, reset);
    let office = Running::with_env(
        &data.0,
        false,
        &[
            ("PATH", data.0.as_os_str()),
            ("HOME", data.0.as_os_str()),
            ("REVERIE_GPU_STATUS_FILE", gpu.as_os_str()),
        ],
    )
    .await;
    (office, reset)
}

async fn assert_read_permissions(office: &Running) {
    assert_eq!(office.call("GET", "/api/plans", "", &[]).await.status, 401);
    assert_eq!(
        office
            .call(
                "GET",
                "/api/v1/plans?view=terminal",
                "",
                &[("x-reverie-parent-session", "s-a")]
            )
            .await
            .status,
        403
    );
    let guest = office.login("invited", PASSWORD).await.cookie();
    assert_eq!(
        office
            .call("GET", "/api/plans", "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
}

async fn assert_terminal_report(office: &Running, headers: &[(&str, &str)]) {
    let terminal = office
        .call(
            "GET",
            "/api/v1/plans?view=terminal&name=Team%20Codex",
            "",
            headers,
        )
        .await;
    assert_eq!(terminal.status, 200);
    assert_eq!(terminal.json["data"]["result"]["id"], "team");
    assert!(
        terminal.json["data"]["text"]
            .as_str()
            .unwrap()
            .contains("week 37%")
    );
    assert_eq!(
        office
            .call("GET", "/api/plans?view=terminal&name=missing", "", headers)
            .await
            .status,
        404
    );
    assert_eq!(
        office
            .call("GET", "/api/plans?view=bad", "", headers)
            .await
            .status,
        400
    );
}

async fn read_quota(office: &Running, headers: &[(&str, &str)]) -> Value {
    for _ in 0..100 {
        let view = office.call("GET", "/api/plans", "", headers).await;
        assert_eq!(view.status, 200, "{}", view.json);
        assert_eq!(view.headers["cache-control"], "no-store");
        if view.json["data"]["accounts"][0]["pace"]["weekly"].as_f64() == Some(37.0) {
            return view.json;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("the native quota reader never published the fixture reading");
}

fn write_codex_fixture(data: &Fixture, reset: u64) {
    let source = data.0.join("codex-fixture.rs");
    let code = r##"
use std::io::{self, BufRead, Write};

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("login") => println!("Logged in using the fixture"),
        Some("app-server") => {
            let mut input = io::stdin().lock().lines();
            let mut output = io::stdout().lock();
            assert!(input.next().unwrap().unwrap().contains("initialize"));
            writeln!(output, "{}", r#"{"id":1,"result":{}}"#).unwrap();
            assert!(input.next().unwrap().unwrap().contains("account/rateLimits/read"));
            writeln!(output, "{}", r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":37,"windowDurationMins":10080,"resetsAt":RESET_AT}},"rateLimitResetCredits":{"availableCount":2}}}"#).unwrap();
        }
        _ => std::process::exit(1),
    }
}
"##;
    fs::write(&source, code.replace("RESET_AT", &reset.to_string())).unwrap();
    let output = Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(data.0.join("codex"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn standalone_move_impact_reads_the_committed_cost_ledger() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    data.write(FILE_NAME, json!([
        {"id":"source","label":"Claude 5x","provider":"anthropic","configDir":data.0.join("source"),"openCodeDataDir":data.0.join("source")},
        {"id":"target","label":"Claude 20x","provider":"anthropic","configDir":data.0.join("target"),"openCodeDataDir":data.0.join("target")},
    ]));
    data.write(
        "state.json",
        json!({"sessions":{
            "employee":{"name":"Employee","mode":"claude","subscriptionProfile":{"id":"source"}},
            "private":{"owner":INVITED,"mode":"claude","subscriptionProfile":{"id":"source"}}
        }}),
    );
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let costs = json!([
        {"at":now - 25 * 60_000,"cost":1.0},
        {"at":now - 60_000,"cost":2.0},
    ]);
    data.write(
        "plan-agent-cost-history.json",
        json!({"employee":costs,"private":costs}),
    );
    let office = Running::with_env(&data.0, false, &[("HOME", data.0.as_os_str())]).await;
    let token = office.login("owner", PASSWORD).await.cookie();
    let headers = [("cookie", token.as_str())];
    let path = "/api/v1/plans/move-impact?session=employee&to=target";
    let response = office.call("GET", path, "", &headers).await;
    assert_eq!(response.status, 200, "{}", response.json);
    assert_eq!(response.json["data"]["from"]["id"], "source");
    assert_eq!(response.json["data"]["to"]["id"], "target");
    assert!(
        (response.json["data"]["usdPerHour"].as_f64().unwrap() - 2.5).abs() < 0.001,
        "{}",
        response.json
    );
    assert_impact_refusals(&office, path, &headers).await;
    office.stop().await;
}

async fn assert_impact_refusals(office: &Running, path: &str, headers: &[(&str, &str)]) {
    let guest = office.login("invited", PASSWORD).await.cookie();
    let spoof = [("x-reverie-parent-session", "employee")];
    assert_eq!(
        office
            .call("GET", path, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    assert_eq!(office.call("GET", path, "", &spoof).await.status, 403);
    assert_eq!(office.call("GET", path, "", &[]).await.status, 401);
    for (query, status) in [
        ("session=private&to=target", 404),
        ("session=employee&to=source", 404),
        ("session=employee", 400),
        ("session=employee&session=private&to=target", 400),
    ] {
        let route = format!("/api/plans/move-impact?{query}");
        assert_eq!(
            office.call("GET", &route, "", headers).await.status,
            status,
            "{query}"
        );
    }
}
