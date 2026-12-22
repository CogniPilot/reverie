//! Plan sign-ins through the Office: who may start one, the console's replies, and one whole
//! sign-in against a stand-in provider client.
use super::{Fixture, INVITED, PASSWORD, Reply, Running, account};
use reverie_contracts::subscription_profiles_v1::{FILE_NAME, PATH};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::time::sleep;

const PROVIDER: &str = include_str!("../fixtures/plan-provider.cjs");
const CLAUDE_URL: &str = "https://claude.com/cai/oauth/authorize?code=true&state=fixture";
const CODE: &str = "abcDEF123#state-xyz";

fn refused(reply: &Reply, status: u16, code: &str, error: &str) {
    assert_eq!(reply.status, status, "{}", reply.json);
    assert_eq!(
        reply.json,
        json!({"success": false, "error": error, "errorCode": code})
    );
}

fn tool(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

/// A directory holding `claude` and `codex`, each the stand-in provider run by Node, and the
/// `PATH` that finds them before the real tools. None where Node or tmux is not installed.
fn providers(data: &Path) -> Option<OsString> {
    let node = tool("node")?;
    let runs = |tool: &str, arg: &str| {
        Command::new(tool)
            .arg(arg)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    if !runs("tmux", "-V") {
        return None;
    }
    let bin = data.join("provider-bin");
    fs::create_dir(&bin).unwrap();
    for name in ["claude", "codex"] {
        let program = bin.join(name);
        fs::write(&program, format!("#!{}\n{PROVIDER}", node.display())).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = std::env::var_os("PATH")?;
    std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).ok()
}

/// The headers one caller sends besides the console's origin.
type Headers<'a> = &'a [(&'static str, &'a str)];

fn with_origin<'a>(
    origin: &'a str,
    extra: &[(&'static str, &'a str)],
) -> Vec<(&'static str, &'a str)> {
    let mut headers = vec![("origin", origin)];
    headers.extend_from_slice(extra);
    headers
}

/// Read the sign-in until `ready` holds, for at most ten seconds.
async fn until(
    office: &Running,
    path: &str,
    cookie: &str,
    ready: impl Fn(&Value) -> bool,
) -> Value {
    for _ in 0..200 {
        let view = office.call("GET", path, "", &[("cookie", cookie)]).await;
        assert_eq!(view.status, 200, "{}", view.json);
        if ready(&view.json["data"]) {
            return view.json["data"].clone();
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("the sign-in at {path} never reached the awaited state");
}

#[tokio::test]
async fn only_the_owner_as_the_owner_reaches_a_plan_sign_in() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    data.write(FILE_NAME, json!([]));
    data.write(
        "state.json",
        json!({"sessions": {"s1": {"mode": "claude"}}}),
    );
    let office = Running::with_env(
        &data.0,
        false,
        &[("PATH", data.0.as_os_str()), ("HOME", data.0.as_os_str())],
    )
    .await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let origin = format!("http://{}", office.authority);
    let routes = [
        ("POST", "/api/plans/accounts/anthropic-default/login"),
        ("POST", "/api/plans/login-all"),
        ("GET", "/api/plans/logins/missing"),
        ("POST", "/api/plans/logins/missing/code"),
        ("DELETE", "/api/plans/logins/missing"),
    ];
    const OWNER_ONLY: &str = "Only the owner may do this";
    const SIGN_IN: &str = "Sign in as the owner";
    // An agent outside the laptop runtime names its saved session; a service shows a token. The
    // owner's own browser, speaking for a session, is refused in the route's words.
    let callers: [(Headers<'_>, u16, &str, &str); 6] = [
        (&[], 401, "UNAUTHORIZED", SIGN_IN),
        (
            &[("cookie", &guest)],
            403,
            "FORBIDDEN",
            "This login has limited channel access",
        ),
        (
            &[("x-reverie-parent-session", "s1")],
            403,
            "FORBIDDEN",
            OWNER_ONLY,
        ),
        (
            &[("x-reverie-parent-session", "nobody")],
            403,
            "FORBIDDEN",
            OWNER_ONLY,
        ),
        (
            &[("x-reverie-service-token", "not-a-token")],
            401,
            "UNAUTHORIZED",
            SIGN_IN,
        ),
        (
            &[("cookie", &owner), ("x-reverie-parent-session", "s1")],
            403,
            "FORBIDDEN",
            "Signing in an account is the owner's alone",
        ),
    ];
    for (method, path) in routes {
        for (extra, status, code, error) in callers {
            let headers = with_origin(&origin, extra);
            let reply = office.call(method, path, "", &headers).await;
            refused(&reply, status, code, error);
        }
        if method != "GET" {
            let elsewhere = office.call(method, path, "", &[("cookie", &owner)]).await;
            let error = "Owner requests must come from this console";
            refused(&elsewhere, 403, "FORBIDDEN", error);
        }
    }
    office.stop().await;
}

#[tokio::test]
async fn the_owner_gets_the_console_replies_for_unknown_accounts_sign_ins_and_codes() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(FILE_NAME, json!([]));
    let office = Running::with_env(
        &data.0,
        false,
        &[("PATH", data.0.as_os_str()), ("HOME", data.0.as_os_str())],
    )
    .await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", office.authority);
    let headers = [
        ("origin", origin.as_str()),
        ("cookie", owner.as_str()),
        ("content-type", "application/json"),
    ];
    let added = office
        .call(
            "POST",
            PATH,
            r#"{"label":"Test Claude","provider":"anthropic"}"#,
            &headers,
        )
        .await;
    assert_eq!(added.status, 200, "{}", added.json);
    let id = added.json["data"]["profile"]["id"].as_str().unwrap();
    let post = |path: String, body: &'static str| {
        let office = &office;
        async move { office.call("POST", &path, body, &headers).await }
    };
    for unknown in ["nope", "a%20b"] {
        let missing = post(format!("/api/plans/accounts/{unknown}/login"), "").await;
        refused(&missing, 404, "NOT_FOUND", "No such account");
    }
    // No provider client is installed here: the console's 503 with its code for that status.
    let unavailable = post(format!("/api/plans/accounts/{id}/login"), "").await;
    assert_eq!(unavailable.status, 503, "{}", unavailable.json);
    assert_eq!(unavailable.json["errorCode"], "INVALID_INPUT");
    assert!(
        unavailable.json["error"]
            .as_str()
            .unwrap()
            .starts_with("Claude sign-in could not start")
    );
    assert!(!data.0.join("accounts").exists());
    let batch = post("/api/plans/login-all".into(), "").await;
    assert_eq!(batch.status, 200, "{}", batch.json);
    assert_eq!(batch.json["data"]["logins"], json!([]));
    assert_eq!(batch.json["data"]["errors"][0]["accountId"], id);
    assert!(!data.0.join("accounts").exists());

    let login = "/api/plans/logins/missing";
    let read = office.call("GET", login, "", &headers[1..2]).await;
    refused(&read, 404, "NOT_FOUND", "No such sign-in");
    assert_eq!(read.headers["cache-control"], "no-store");
    let cancelled = office.call("DELETE", login, "", &headers).await;
    refused(&cancelled, 404, "NOT_FOUND", "No such sign-in");
    let code = format!("{login}/code");
    for (body, issue) in [
        ("{}", "Invalid input: expected string, received undefined"),
        (
            r#"{"code":""}"#,
            "Too small: expected string to have >=1 characters",
        ),
        (
            r#"{"code":"a","extra":true}"#,
            r#"Unrecognized key: "extra""#,
        ),
    ] {
        refused(&post(code.clone(), body).await, 400, "INVALID_INPUT", issue);
    }
    let gone = post(code, r#"{"code":"abc"}"#).await;
    refused(
        &gone,
        404,
        "NOT_FOUND",
        "That sign-in is no longer running; start it again",
    );
    assert!(!data.0.join("plan-sign-ins.json").exists());
    office.stop().await;
}

/// An Office with one signed-out account of each provider and the stand-in provider clients.
struct Providers {
    data: Fixture,
    office: Running,
    owner: String,
    origin: String,
    claude: PathBuf,
    codex: PathBuf,
}

impl Providers {
    /// None where Node or tmux is not installed. `prepare` sees the two login directories
    /// before the Office starts.
    async fn start(prepare: impl FnOnce(&Path, &Path)) -> Option<Self> {
        let data = Fixture::new();
        let path = providers(&data.0)?;
        data.write("owner-auth.json", account("owner", 1));
        let claude = data.0.join("claude-login");
        let codex = data.0.join("codex-login");
        data.write(
            FILE_NAME,
            json!([
                {"id":"claude","label":"Claude","provider":"anthropic","configDir":claude,"openCodeDataDir":claude},
                {"id":"codex","label":"Codex","provider":"openai","configDir":codex,"openCodeDataDir":codex}
            ]),
        );
        prepare(&claude, &codex);
        let env = [("PATH", path.as_os_str()), ("HOME", data.0.as_os_str())];
        let office = Running::with_env(&data.0, false, &env).await;
        let owner = office.login("owner", PASSWORD).await.cookie();
        let origin = format!("http://{}", office.authority);
        Some(Self {
            data,
            office,
            owner,
            origin,
            claude,
            codex,
        })
    }

    async fn call(&self, method: &str, path: &str, body: &str) -> Reply {
        let headers = [
            ("origin", self.origin.as_str()),
            ("cookie", self.owner.as_str()),
            ("content-type", "application/json"),
        ];
        self.office.call(method, path, body, &headers).await
    }

    fn record(&self) -> PathBuf {
        self.data.0.join("plan-sign-ins.json")
    }
}

/// Wait up to ten seconds for `ready`.
async fn eventually(ready: impl Fn() -> bool) {
    for _ in 0..200 {
        if ready() {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_finished_sign_in_is_recorded_for_the_console_plan_fallback() {
    let Some(fixture) = Providers::start(|_, _| ()).await else {
        return;
    };
    let office = &fixture.office;
    let started = fixture
        .call("POST", "/api/plans/accounts/claude/login", "")
        .await;
    assert_eq!(started.status, 200, "{}", started.json);
    assert_eq!(started.json["data"]["accountId"], "claude");
    let id = started.json["data"]["id"].as_str().unwrap();
    let login = format!("/api/plans/logins/{id}");
    let waiting = until(office, &login, &fixture.owner, |view| {
        view["state"] == "awaiting_user" && view["needsCode"] == true
    })
    .await;
    assert_eq!(waiting["url"], CLAUDE_URL);
    assert!(waiting["qrSvg"].as_str().unwrap().contains("<svg"));
    let code = format!("{login}/code");
    let malformed = fixture.call("POST", &code, r#"{"code":"x y"}"#).await;
    let wording = "That does not look like a sign-in code";
    refused(&malformed, 400, "INVALID_INPUT", wording);
    let body = json!({ "code": format!("  {CODE}  ") }).to_string();
    let taken = fixture.call("POST", &code, &body).await;
    assert_eq!(taken.status, 200, "{}", taken.json);
    assert_eq!(taken.json["data"]["state"], "verifying");
    assert_eq!(taken.json["data"]["needsCode"], false);
    let again = fixture.call("POST", &code, &body).await;
    assert_eq!(again.status, 409, "{}", again.json);
    assert_eq!(again.json["errorCode"], "CONFLICT");
    // Nothing is recorded before the provider confirms the account.
    assert!(!fixture.record().exists());
    let submitted = fixture.claude.join("submitted");
    eventually(|| fs::read_to_string(&submitted).is_ok_and(|sent| sent == CODE)).await;
    assert_eq!(fs::read_to_string(&submitted).unwrap(), CODE);
    fs::write(fixture.claude.join("complete"), "").unwrap();
    let done = until(office, &login, &fixture.owner, |view| {
        view["state"] == "signed_in"
    })
    .await;
    assert_eq!(done["message"], "Signed in as fixture@example.invalid");
    // The record the console's plan fallback reads: this account, and no other.
    eventually(|| fixture.record().exists()).await;
    let recorded: Value =
        serde_json::from_str(&fs::read_to_string(fixture.record()).unwrap()).unwrap();
    assert_eq!(recorded["version"], 1);
    let at = recorded["signedIn"]["claude"].as_u64().unwrap();
    assert!(at >= done["startedAt"].as_u64().unwrap());
    assert_eq!(recorded["signedIn"].as_object().unwrap().len(), 1);
    assert_eq!(
        reverie_store::plan_sign_ins::signed_in_at(&fixture.data.0, "claude").unwrap(),
        Some(at)
    );
    fixture.office.stop().await;
}

#[tokio::test]
async fn every_signed_out_account_starts_at_once_and_a_cancelled_sign_in_records_nothing() {
    // The Claude account is already signed in, so only the Codex one starts.
    let signed_in = |claude: &Path, _: &Path| {
        fs::create_dir(claude).unwrap();
        fs::write(claude.join(".credentials.json"), "{}").unwrap();
    };
    let Some(fixture) = Providers::start(signed_in).await else {
        return;
    };
    let batch = fixture.call("POST", "/api/plans/login-all", "").await;
    assert_eq!(batch.status, 200, "{}", batch.json);
    assert_eq!(batch.json["data"]["errors"], json!([]));
    let logins = batch.json["data"]["logins"].as_array().unwrap();
    assert_eq!(logins.len(), 1, "{}", batch.json);
    assert_eq!(logins[0]["accountId"], "codex");
    let id = logins[0]["id"].as_str().unwrap();
    // Asked again, the running sign-in is returned, not a second one.
    let repeat = fixture.call("POST", "/api/plans/login-all", "").await;
    assert_eq!(repeat.json["data"]["logins"][0]["id"], id);
    let device = format!("/api/plans/logins/{id}");
    let shown = until(&fixture.office, &device, &fixture.owner, |view| {
        view["state"] == "awaiting_user"
    })
    .await;
    assert_eq!(shown["code"], "XE1C-NRJKZ");
    assert_eq!(shown["needsCode"], false);
    assert!(fixture.codex.is_dir());
    let body = json!({ "code": CODE }).to_string();
    let no_code = fixture.call("POST", &format!("{device}/code"), &body).await;
    refused(&no_code, 400, "INVALID_INPUT", "This sign-in takes no code");
    let cancelled = fixture.call("DELETE", &device, "").await;
    assert_eq!(cancelled.status, 200, "{}", cancelled.json);
    assert_eq!(cancelled.json["data"]["state"], "cancelled");
    let after = fixture.call("GET", &device, "").await;
    assert_eq!(after.json["data"]["state"], "cancelled");
    assert!(!fixture.record().exists());
    fixture.office.stop().await;
}
