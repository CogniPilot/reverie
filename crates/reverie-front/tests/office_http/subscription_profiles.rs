use super::{Fixture, INVITED, PASSWORD, Running, account};
use reverie_contracts::subscription_profiles_v1::{FILE_NAME, PATH};
use serde_json::json;

#[tokio::test]
async fn plan_allocations_join_the_native_catalogue_with_owner_sessions_and_employees() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let claude = data.0.join("default-claude");
    let codex = data.0.join("default-codex");
    let team = data.0.join("team-codex");
    data.write(
        FILE_NAME,
        json!([
            {"id":"claude","label":"Claude","provider":"anthropic","configDir":claude,"openCodeDataDir":claude},
            {"id":"codex","label":"Codex","provider":"openai","configDir":codex,"openCodeDataDir":codex},
            {"id":"team","label":"Team","provider":"openai","configDir":team,"openCodeDataDir":team}
        ]),
    );
    data.write(
        "clis.json",
        json!({"clis":{"opencode":{"capabilities":{"mcpConfig":{
            "path":".config/opencode/config.json","format":"opencode-json",
            "relocation":{"envVar":"CODEX_HOME","path":"config.json"}
        }}}}}),
    );
    data.write(
        "state.json",
        json!({"sessions":{
            "a-claude": {"mode":"claude"},
            "b-codex": {"mode":"codex"},
            "c-explicit": {"mode":"opencode","subscriptionProfile":{"id":"team"},"__envOverrides":{"CODEX_HOME":codex}},
            "d-relocated": {"mode":"shell","__envOverrides":{"CODEX_HOME":team}},
            "e-missing": {"mode":"codex","subscriptionProfile":{"id":"unknown"},"__envOverrides":{"CODEX_HOME":team}},
            "f-invited": {"mode":"codex","owner":INVITED,"subscriptionProfile":{"id":"team"}},
            "g-configured-mode": {"mode":"opencode"},
            "h-other": {"mode":"shell"}
        }}),
    );
    data.write(
        "company.json",
        json!({"employees":[
            {"id":"a","name":"Maya","sessionId":"a-claude","icon":"star","avatar":"/avatar","position":"Internal"},
            {"id":"b","name":"Lee","sessionId":"c-explicit"},
            {"id":"c","name":"Invited employee","owner":INVITED,"sessionId":"f-invited"}
        ]}),
    );
    let office = Running::with_env(
        &data.0,
        false,
        &[
            ("HOME", data.0.as_os_str()),
            ("CLAUDE_CONFIG_DIR", claude.as_os_str()),
            ("CODEX_HOME", codex.as_os_str()),
        ],
    )
    .await;
    let path = "/api/plans/allocations";
    assert_eq!(office.call("GET", path, "", &[]).await.status, 401);
    let guest = office.login("invited", PASSWORD).await.cookie();
    assert_eq!(
        office
            .call("GET", path, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    let owner = office.login("owner", PASSWORD).await.cookie();
    let hybrid = [
        ("cookie", owner.as_str()),
        ("x-reverie-parent-session", "b-codex"),
    ];
    assert_eq!(office.call("GET", path, "", &hybrid).await.status, 403);
    let listing = office.call("GET", path, "", &[("cookie", &owner)]).await;
    assert_eq!(listing.status, 200, "{}", listing.json);
    assert_eq!(listing.headers["cache-control"], "no-store");
    let view = &listing.json["data"];
    assert!(view["generatedAt"].as_u64().unwrap() > 0);
    assert_eq!(
        view["accounts"],
        json!([
            {"id":"claude","sessionIds":["a-claude"]},
            {"id":"codex","sessionIds":["b-codex","g-configured-mode"]},
            {"id":"team","sessionIds":["c-explicit","d-relocated"]}
        ])
    );
    assert_eq!(
        view["employees"],
        json!([
            {"id":"a","name":"Maya","sessionId":"a-claude","icon":"star","avatar":"/avatar"},
            {"id":"b","name":"Lee","sessionId":"c-explicit"}
        ])
    );
    office.stop().await;
}

#[tokio::test]
async fn owner_registers_an_account_and_lists_it_after_a_restart() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(FILE_NAME, json!([]));
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", office.authority);
    let headers = [
        ("origin", origin.as_str()),
        ("cookie", owner.as_str()),
        ("content-type", "application/json"),
    ];
    let created = office
        .call(
            "POST",
            PATH,
            r#"{"label":" Team Codex ","provider":"openai"}"#,
            &headers,
        )
        .await;
    assert_eq!(created.status, 200, "{}", created.json);
    let profile = &created.json["data"]["profile"];
    let id = profile["id"].as_str().unwrap();
    assert_eq!(profile["label"], "Team Codex");
    assert!(id.starts_with("openai-"));
    assert_eq!(
        profile["configDir"],
        data.0.join("accounts").join(id).to_str().unwrap()
    );
    assert!(!data.0.join("accounts").exists());
    let duplicate = office
        .call(
            "POST",
            PATH,
            r#"{"label":"TEAM CODEX","provider":"anthropic"}"#,
            &headers,
        )
        .await;
    assert_eq!(duplicate.status, 409);
    let missing = office
        .call(
            "PATCH",
            &format!("{PATH}/missing"),
            r#"{"label":"Release Codex"}"#,
            &headers,
        )
        .await;
    assert_eq!(missing.status, 404);
    assert!(!data.0.join("admin-audit.jsonl").exists());
    let renamed = office
        .call(
            "PATCH",
            &format!("{PATH}/{id}"),
            r#"{"label":"Release Codex"}"#,
            &headers,
        )
        .await;
    assert_eq!(renamed.status, 200, "{}", renamed.json);
    assert_eq!(renamed.json["data"]["profile"]["id"], id);
    assert_eq!(renamed.json["data"]["profile"]["label"], "Release Codex");
    assert!(renamed.json["data"].get("from").is_none());
    let audit = std::fs::read_to_string(data.0.join("admin-audit.jsonl")).unwrap();
    let event: serde_json::Value = serde_json::from_str(audit.trim()).unwrap();
    assert_eq!(event["action"], "profile_rename");
    assert_eq!(event["admin"], "owner");
    assert_eq!(event["target"], id);
    assert_eq!(
        event["detail"],
        json!({"from":"Team Codex", "to":"Release Codex"})
    );
    office.stop().await;

    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let listing = office.call("GET", PATH, "", &[("cookie", &owner)]).await;
    assert_eq!(listing.status, 200, "{}", listing.json);
    assert_eq!(listing.headers["cache-control"], "no-store");
    let profiles = listing.json["data"]["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0]["id"], id);
    assert_eq!(profiles[0]["label"], "Release Codex");
    assert_eq!(profiles[0]["modes"], json!(["codex", "opencode"]));
    office.stop().await;
}

#[tokio::test]
async fn guests_cross_origin_writes_and_invalid_paths_do_not_change_the_catalogue() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    data.write(FILE_NAME, json!([]));
    let office = Running::start(&data.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let origin = format!("http://{}", office.authority);
    let valid = r#"{"label":"Project","provider":"openai"}"#;
    let headers = |cookie| {
        [
            ("origin", origin.as_str()),
            ("cookie", cookie),
            ("content-type", "application/json"),
        ]
    };
    assert_eq!(
        office
            .call("GET", PATH, "", &[("cookie", &guest)])
            .await
            .status,
        403
    );
    assert_eq!(
        office
            .call("POST", PATH, valid, &headers(&guest))
            .await
            .status,
        403
    );
    assert_eq!(
        office
            .call("POST", PATH, valid, &[("cookie", &owner)])
            .await
            .status,
        403
    );
    let invalid = r#"{"label":"Project","provider":"openai","configDir":"relative/path"}"#;
    assert_eq!(
        office
            .call("POST", PATH, invalid, &headers(&owner))
            .await
            .status,
        400
    );
    assert_eq!(
        std::fs::read_to_string(data.0.join(FILE_NAME)).unwrap(),
        "[]"
    );
    office.stop().await;
}
