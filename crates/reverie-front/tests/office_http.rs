//! Exercise the standalone binary with the installed account format and no child runtime.
#![cfg(target_os = "linux")]

#[path = "office_http/board.rs"]
mod board;
#[path = "office_http/docker_resources.rs"]
mod docker_resources;
#[path = "office_http/experts.rs"]
mod experts;
#[path = "office_http/factors.rs"]
mod factors;
#[path = "office_http/journal.rs"]
mod journal;
#[path = "office_http/mux.rs"]
mod mux;
#[path = "office_http/people.rs"]
mod people;
#[path = "office_http/plan_logins.rs"]
mod plan_logins;
#[path = "office_http/plan_moves.rs"]
mod plan_moves;
#[path = "office_http/plan_quotas.rs"]
mod plan_quotas;
#[path = "office_http/sign_in.rs"]
mod sign_in;
#[path = "office_http/subscription_profiles.rs"]
mod subscription_profiles;

use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request, body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use reverie_store::owner_account::password::{Cost, derive_installed};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    time::timeout,
};

const INVITED: &str = "00000000-0000-4000-8000-000000000001";
const PASSWORD: &str = "fixture password";
const LIMIT: Duration = Duration::from_secs(10);
static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let index = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rvo-{}-{suffix}-{index}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, value: Value) {
        let path = self.0.join(name);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().unwrap())
            .unwrap();
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        write!(file, "{value}").unwrap();
    }

    fn roster(&self, disabled: bool) {
        self.write("office-people.json", json!({
            "version":1, "people":[{"id":INVITED,"role":"limited","name":"Invited Human","rooms":[],"disabled":disabled}]
        }));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Running {
    child: Child,
    authority: String,
}

struct Reply {
    status: u16,
    headers: HeaderMap,
    json: Value,
}

struct Raw {
    status: u16,
    headers: HeaderMap,
    body: Bytes,
}

impl Reply {
    fn cookie(&self) -> String {
        let value = self.headers["set-cookie"].to_str().unwrap();
        assert!(value.contains("HttpOnly") && value.contains("SameSite=Strict"));
        value.split(';').next().unwrap().to_owned()
    }
}

impl Running {
    async fn start(root: &Path) -> Self {
        Self::with_setup(root, false).await
    }

    async fn with_setup(root: &Path, setup: bool) -> Self {
        Self::with_env(root, setup, &[]).await
    }

    async fn with_env(root: &Path, setup: bool, env: &[(&str, &std::ffi::OsStr)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reverie-front"));
        command
            .args(["--office-listen", "127.0.0.1:0", "--data-dir"])
            .arg(root)
            .env_clear()
            .envs(env.iter().copied());
        if setup {
            command.env("REVERIE_OWNER_SETUP", "1");
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        timeout(LIMIT, output.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let authority = line.trim().strip_prefix("http://").unwrap().to_owned();
        Self { child, authority }
    }

    async fn call(&self, method: &str, path: &str, body: &str, headers: &[(&str, &str)]) -> Reply {
        timeout(LIMIT, self.send(method, path, body, headers))
            .await
            .unwrap()
    }

    async fn send(&self, method: &str, path: &str, body: &str, headers: &[(&str, &str)]) -> Reply {
        let raw = self.raw(method, path, body.as_bytes(), headers).await;
        Reply {
            status: raw.status,
            headers: raw.headers,
            json: serde_json::from_slice(&raw.body).unwrap(),
        }
    }

    /// One exchange with its body as sent, for routes that take or return bytes.
    async fn raw(&self, method: &str, path: &str, body: &[u8], headers: &[(&str, &str)]) -> Raw {
        let exchange = async {
            let (response, conn) = self.request(method, path, body, headers).await;
            let (parts, body) = response.into_parts();
            let body = body.collect().await.unwrap().to_bytes();
            conn.await.unwrap().unwrap();
            Raw {
                status: parts.status.as_u16(),
                headers: parts.headers,
                body,
            }
        };
        timeout(LIMIT, exchange).await.unwrap()
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> (
        hyper::Response<hyper::body::Incoming>,
        tokio::task::JoinHandle<Result<(), hyper::Error>>,
    ) {
        let tcp = TcpStream::connect(&self.authority).await.unwrap();
        let (mut http, conn) = http1::handshake(TokioIo::new(tcp)).await.unwrap();
        let conn = tokio::spawn(conn);
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("connection", "close");
        if !headers.iter().any(|(name, _)| *name == "host") {
            request = request.header("host", &self.authority);
        }
        for (key, value) in headers {
            request = request.header(*key, *value);
        }
        let body = Full::new(Bytes::copy_from_slice(body));
        let response = http
            .send_request(request.body(body).unwrap())
            .await
            .unwrap();
        (response, conn)
    }

    async fn post(&self, path: &str, body: Value) -> Reply {
        self.call(
            "POST",
            path,
            &body.to_string(),
            &[("content-type", "application/json")],
        )
        .await
    }

    async fn login(&self, username: &str, password: &str) -> Reply {
        self.post(
            "/api/owner/login",
            json!({ "username": username, "password": password }),
        )
        .await
    }

    async fn setup(&self, username: &str, password: &str, confirmation: &str) -> Reply {
        let origin = format!("http://{}", self.authority);
        let body = json!({ "username":username, "password":password, "confirmation":confirmation });
        self.call(
            "POST",
            "/api/owner/setup",
            &body.to_string(),
            &[("content-type", "application/json"), ("origin", &origin)],
        )
        .await
    }

    async fn me(&self, cookie: &str) -> Reply {
        self.call("GET", "/api/office/me", "", &[("cookie", cookie)])
            .await
    }

    async fn stop(mut self) {
        use nix::{
            sys::signal::{Signal, kill},
            unistd::Pid,
        };
        kill(
            Pid::from_raw(i32::try_from(self.child.id().unwrap()).unwrap()),
            Signal::SIGTERM,
        )
        .unwrap();
        assert!(
            timeout(LIMIT, self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

#[tokio::test]
async fn first_setup_requires_opt_in_and_persists_a_single_owner_claim() {
    const NAME: &str = "fixture-owner";
    const PASSWORD: &str = "Synthetic green river 48";
    let data = Fixture::new();
    let prior = Running::start(&data.0).await;
    assert_eq!(prior.setup(NAME, PASSWORD, PASSWORD).await.status, 409);
    prior.stop().await;

    let running = Running::with_setup(&data.0, true).await;
    let status = running.call("GET", "/api/owner/status", "", &[]).await;
    assert_eq!(status.json["data"]["setupAvailable"], true);
    let without_origin = running
        .post(
            "/api/owner/setup",
            json!({
                "username":NAME, "password":PASSWORD, "confirmation":PASSWORD,
            }),
        )
        .await;
    assert_eq!(without_origin.status, 403);
    let weak = running
        .setup(NAME, "password12345678", "password12345678")
        .await;
    assert_eq!(
        weak.json["error"],
        "That password contains a very common pattern"
    );
    assert_eq!(running.setup(NAME, PASSWORD, "different").await.status, 400);
    let origin = format!("http://{}", running.authority);
    let raw = r#"{"username":" Fixture-Owner ","password":"Synthetic green river 48\udfff","confirmation":"Synthetic green river 48\udfff"}"#;
    let setup = running
        .call(
            "POST",
            "/api/owner/setup",
            raw,
            &[("content-type", "application/json"), ("origin", &origin)],
        )
        .await;
    assert_eq!(setup.json["data"], json!({"created":true}));
    let cookie = setup.cookie();
    assert_eq!(
        running.me(&cookie).await.json["data"]["person"]["username"],
        NAME
    );
    let stored = fs::read_to_string(data.0.join("owner-auth.json")).unwrap();
    assert!(!stored.contains(PASSWORD));
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored["policy"], "enforce");
    assert_eq!(stored["mustChange"], false);
    assert_eq!(running.setup(NAME, PASSWORD, PASSWORD).await.status, 409);
    running.stop().await;

    let restarted = Running::with_setup(&data.0, true).await;
    let status = restarted.call("GET", "/api/owner/status", "", &[]).await;
    assert_eq!(status.json["data"]["setupAvailable"], false);
    assert_eq!(restarted.me(&cookie).await.status, 401);
    let raw = r#"{"username":"fixture-owner","password":"Synthetic green river 48\udfff"}"#;
    let login = restarted
        .call(
            "POST",
            "/api/owner/login",
            raw,
            &[("content-type", "application/json")],
        )
        .await;
    assert_eq!(login.json["data"]["next"], "done");
    let marker = data.0.join("owner-auth.policy");
    assert_eq!(fs::read_to_string(&marker).unwrap(), "enforce\n");
    fs::remove_file(data.0.join("owner-auth.json")).unwrap();
    assert_eq!(restarted.setup(NAME, PASSWORD, PASSWORD).await.status, 409);
    fs::remove_file(marker).unwrap();
    assert_eq!(restarted.setup(NAME, PASSWORD, PASSWORD).await.status, 409);
    restarted.stop().await;
}

#[tokio::test]
async fn setup_retries_are_bounded_before_any_account_write() {
    let data = Fixture::new();
    let running = Running::with_setup(&data.0, true).await;
    for _ in 0..5 {
        assert_eq!(running.setup("invalid name", "", "").await.status, 400);
    }
    let deferred = running
        .setup(
            "owner",
            "Synthetic green river 48",
            "Synthetic green river 48",
        )
        .await;
    assert_eq!(deferred.status, 429);
    assert_eq!(deferred.headers["retry-after"], "60");
    assert!(!data.0.join("owner-auth.json").exists());
    assert!(!data.0.join("owner-auth.policy").exists());
    running.stop().await;
}

fn account(username: &str, epoch: u64) -> Value {
    let cost: Cost = serde_json::from_value(json!({ "N":16, "r":1, "p":1 })).unwrap();
    let password = derive_installed(PASSWORD.as_bytes(), cost).unwrap();
    json!({
        "version":1, "username":username, "epoch":epoch, "passwordChangedAt":1, "mustChange":false,
        "password":password, "policy":"enforce", "devices":[], "recovery":[]
    })
}

#[tokio::test]
async fn password_change_and_global_signout_only_revoke_the_selected_account() {
    const NEXT: &str = "Synthetic branch and grove 49";
    let data = Fixture::new();
    let mut primary = account("owner", 1);
    primary["mustChange"] = json!(true);
    primary["future"] = json!({"metadata":"kept"});
    let hash = format!("{:x}", Sha256::digest(b"proof"));
    primary["devices"] = json!([
        {"id":"kept","label":"Keep","hash":hash,"createdAt":1,"lastSeenAt":1,"expiresAt":9000000000000_u64},
        {"id":"forgotten","label":"Forget","hash":hash,"createdAt":1,"lastSeenAt":1,"expiresAt":9000000000000_u64},
    ]);
    data.write("owner-auth.json", primary);
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let running = Running::start(&data.0).await;
    let peer = running.login("invited", PASSWORD).await.cookie();
    let original = running.login("owner", PASSWORD).await.cookie();
    let sibling = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let cookies = format!("{original}; reverie_owner_device=kept.proof");
    let body = json!({ "current":PASSWORD, "next":NEXT, "username":"new-owner" }).to_string();
    let denied = running
        .call(
            "POST",
            "/api/owner/password",
            &body,
            &[("cookie", &cookies), ("content-type", "application/json")],
        )
        .await;
    assert_eq!(denied.status, 403);
    let updated = running
        .call(
            "POST",
            "/api/owner/password",
            &body,
            &[
                ("cookie", &cookies),
                ("content-type", "application/json"),
                ("origin", &origin),
            ],
        )
        .await;
    assert_eq!(
        updated.json,
        json!({"success":true,"data":{"changed":true}})
    );
    let current = updated.cookie();
    assert_eq!(running.me(&original).await.status, 401);
    assert_eq!(running.me(&sibling).await.status, 401);
    assert_eq!(running.me(&peer).await.status, 200);
    assert_eq!(
        running.me(&current).await.json["data"]["person"]["username"],
        "new-owner"
    );
    let published: Value =
        serde_json::from_slice(&fs::read(data.0.join("owner-auth.json")).unwrap()).unwrap();
    assert_eq!(published["future"], json!({"metadata":"kept"}));
    assert_eq!(published["epoch"], 2);
    assert_eq!(published["devices"].as_array().unwrap().len(), 1);
    assert_eq!(published["devices"][0]["id"], "kept");
    let sibling = running.login("new-owner", NEXT).await.cookie();
    assert_everywhere(&running, &origin, &current, &sibling, &peer).await;
    running.stop().await;
    assert_audit(&data.0, &current, NEXT);
    let again = Running::start(&data.0).await;
    assert_eq!(again.login("new-owner", PASSWORD).await.status, 401);
    assert_eq!(again.login("new-owner", NEXT).await.status, 200);
    let file: Value =
        serde_json::from_slice(&fs::read(data.0.join("owner-auth.json")).unwrap()).unwrap();
    assert_eq!(file["epoch"], 3);
    assert_eq!(file["devices"], json!([]));
    again.stop().await;
}

fn assert_audit(root: &Path, cookie: &str, password: &str) {
    let log = fs::read_to_string(root.join("owner-auth-audit.jsonl")).unwrap();
    assert!(!log.contains(password));
    assert!(!log.contains(cookie.split_once('=').unwrap().1));
    let entries: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        entries
            .iter()
            .any(|entry| entry["event"] == "password_changed" && entry["kept_device"] == true)
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["event"] == "logout_everywhere")
    );
    assert!(entries.iter().all(|entry| {
        entry["at"]
            .as_str()
            .is_some_and(|value| value.ends_with('Z'))
    }));
}

async fn assert_everywhere(
    running: &Running,
    origin: &str,
    current: &str,
    sibling: &str,
    peer: &str,
) {
    let response = running
        .call(
            "POST",
            "/api/owner/logout-everywhere",
            "",
            &[("origin", origin), ("cookie", current)],
        )
        .await;
    assert_eq!(response.json["data"]["signedOut"], true);
    assert_eq!(response.headers.get_all("set-cookie").iter().count(), 2);
    for cookie in [current, sibling] {
        assert_eq!(running.me(cookie).await.status, 401);
    }
    assert_eq!(running.me(peer).await.status, 200);
}

#[tokio::test]
async fn native_owner_cookie_requires_origin_and_expires_across_epoch_and_restart() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    let avatar = "/api/owner-avatar/0123456789abcdef0123456789abcdef?v=9";
    data.write(
        "company.json",
        json!({"settings":[
            {"owner":INVITED,"ownerName":"Another owner"},
            {"ownerName":"Office Owner","ownerAvatar":avatar},
        ]}),
    );
    let running = Running::start(&data.0).await;
    let logged_out = running.call("GET", "/api/owner/status", "", &[]).await;
    assert_eq!(
        logged_out.json["data"],
        json!({
            "configured":true,"setupAvailable":false,"signedIn":false,"policy":"enforce",
        })
    );
    assert_eq!(running.me("").await.status, 401);
    let login = running.login(" Owner ", PASSWORD).await;
    assert_eq!(
        login.json,
        json!({ "success":true, "data":{"next":"done"} })
    );
    let cookie = login.cookie();
    let me = running.me(&cookie).await;
    assert_eq!(
        me.json["data"]["person"],
        json!({
            "id":"owner","username":"owner","name":"Office Owner","avatar":avatar,"role":"owner","primary":true,
        })
    );
    let signed_in = running
        .call("GET", "/api/owner/status", "", &[("cookie", &cookie)])
        .await;
    assert_eq!(
        signed_in.json["data"]["identity"],
        me.json["data"]["person"]
    );
    assert_eq!(signed_in.json["data"]["signedIn"], true);
    for proof in [
        "x-reverie-worker-identity",
        "x-reverie-parent-session",
        "x-reverie-service-token",
    ] {
        let mixed = running
            .call(
                "GET",
                "/api/office/me",
                "",
                &[("cookie", &cookie), (proof, "foreign")],
            )
            .await;
        assert_eq!(mixed.status, 403, "{proof}");
        assert_eq!(mixed.json["error"], "Use your human login");
    }
    let no_origin = running
        .call("POST", "/api/owner/logout", "", &[("cookie", &cookie)])
        .await;
    assert_eq!(no_origin.status, 403);
    let cross_origin = running
        .call(
            "POST",
            "/api/owner/logout",
            "",
            &[("cookie", &cookie), ("origin", "http://external.invalid")],
        )
        .await;
    assert_eq!(cross_origin.status, 403);
    assert_eq!(running.me(&cookie).await.status, 200);
    let origin = format!("http://{}", running.authority);
    let logout = running
        .call(
            "POST",
            "/api/owner/logout",
            "",
            &[("cookie", &cookie), ("origin", &origin)],
        )
        .await;
    assert_eq!(logout.json["data"]["signedOut"], true);
    assert!(
        logout.headers["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(running.me(&cookie).await.status, 401);

    let stale = running.login("owner", PASSWORD).await.cookie();
    data.write("owner-auth.json", account("owner", 2));
    assert_eq!(running.me(&stale).await.status, 401);
    let restarted = running.login("owner", PASSWORD).await.cookie();
    running.stop().await;
    let new = Running::start(&data.0).await;
    assert_eq!(new.me(&restarted).await.status, 401);
    new.stop().await;
}

#[tokio::test]
async fn native_invited_signin_requires_factor_and_rechecks_roster() {
    let data = Fixture::new();
    let foreign_device = "foreign-device";
    let mut primary = account("owner", 1);
    primary["devices"] = json!([{"id":foreign_device,"hash":"fixture-secret-hash","label":"Owner only",
        "createdAt":1,"lastSeenAt":1,"expiresAt":9_000_000_000_000_u64}]);
    data.write("owner-auth.json", primary);
    let name = format!("people/{INVITED}/owner-auth.json");
    let mut invited = account("invited", 1);
    invited["totp"] =
        json!({ "secret":"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", "enabledAt":1, "lastStep":0 });
    let hash = format!("{:x}", Sha256::digest(b"k7qm2xfa9d3p"));
    invited["recovery"] = json!([{ "hash":hash }]);
    data.write(&name, invited);
    data.roster(false);
    let running = Running::start(&data.0).await;
    let password = running.login("invited", PASSWORD).await;
    assert_eq!(password.json["data"]["next"], "second-factor");
    assert!(!password.headers.contains_key("set-cookie"));
    let challenge = password.json["data"]["challenge"].as_str().unwrap();
    let proof = running
        .post(
            "/api/owner/login/second-factor",
            json!({
                "challenge":challenge,"recoveryCode":"K7QM-2XFA-9D3P","remember":true,"label":"Test laptop"
            }),
        )
        .await;
    let cookie = proof.cookie();
    let device = proof
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap())
        .find(|value| value.starts_with("reverie_owner_device="))
        .unwrap();
    assert!(device.contains("Path=/api/owner") && device.contains("Max-Age=2592000"));
    let device = device.split(';').next().unwrap();
    assert_eq!(
        running.me(&cookie).await.json["data"]["person"],
        json!({
            "id":INVITED, "username":"invited", "name":"Invited Human", "primary":false, "role":"limited"
        })
    );
    let replay = running
        .post(
            "/api/owner/login/second-factor",
            json!({
                "challenge":challenge,"recoveryCode":"K7QM-2XFA-9D3P"
            }),
        )
        .await;
    assert_eq!(replay.status, 401);
    let remember = [("cookie", device), ("content-type", "application/json")];
    let endpoint = "/api/owner/login";
    let correct = json!({"username":"invited", "password":PASSWORD}).to_string();
    let incorrect = json!({"username":"invited", "password":"incorrect"}).to_string();
    assert_eq!(
        running
            .call("POST", endpoint, &incorrect, &remember)
            .await
            .status,
        401
    );
    assert_eq!(
        running
            .call("POST", endpoint, &correct, &remember)
            .await
            .json["data"]["next"],
        "done"
    );
    assert_eq!(
        running.login("invited", PASSWORD).await.json["data"]["next"],
        "second-factor"
    );
    let saved: Value = serde_json::from_slice(&fs::read(data.0.join(&name)).unwrap()).unwrap();
    let meta = &saved["devices"][0];
    assert_eq!(meta["label"], "Test laptop");
    assert_eq!(
        meta["expiresAt"].as_u64().unwrap() - meta["createdAt"].as_u64().unwrap(),
        2_592_000_000
    );
    verify_device_management(&running, &cookie, device, &correct, meta, foreign_device).await;
    data.roster(true);
    assert_eq!(running.me(&cookie).await.status, 401);
    assert_eq!(running.login("invited", PASSWORD).await.status, 401);
    running.stop().await;
}

async fn verify_device_management(
    running: &Running,
    cookie: &str,
    device: &str,
    login: &str,
    meta: &Value,
    foreign_device: &str,
) {
    let status = running
        .call("GET", "/api/owner/status", "", &[("cookie", cookie)])
        .await;
    let account = &status.json["data"];
    assert_eq!(account["username"], "invited");
    assert_eq!(account["twoFactor"], true);
    assert_eq!(account["recoveryCodesLeft"], 0);
    let listed = running
        .call("GET", "/api/owner/devices", "", &[("cookie", cookie)])
        .await;
    assert_eq!(listed.json["data"]["devices"], account["devices"]);
    assert_eq!(account["devices"][0]["label"], meta["label"]);
    assert!(account["devices"][0].get("hash").is_none());
    let id = account["devices"][0]["id"].as_str().unwrap();
    let path = format!("/api/owner/devices/{id}");
    let origin = format!("http://{}", running.authority);
    let proof = [("cookie", cookie), ("origin", &origin)];
    let cross_account = format!("/api/owner/devices/{foreign_device}");
    assert_eq!(
        running
            .call("DELETE", &cross_account, "", &proof)
            .await
            .status,
        404
    );
    assert_eq!(
        running
            .call("DELETE", &path, "", &[("cookie", cookie)])
            .await
            .status,
        403
    );
    assert_eq!(
        running.call("DELETE", &path, "", &proof).await.json["data"]["revoked"],
        true
    );
    let headers = [("cookie", device), ("content-type", "application/json")];
    let again = running
        .call("POST", "/api/owner/login", login, &headers)
        .await;
    assert_eq!(again.json["data"]["next"], "second-factor");
}

#[tokio::test]
async fn native_http_bounds_reject_foreign_authority_and_persist_retry() {
    let data = Fixture::new();
    let mut restricted = account("owner", 1);
    restricted["mustChange"] = json!(true);
    data.write("owner-auth.json", restricted);
    let running = Running::start(&data.0).await;
    let login = running.login("owner", PASSWORD).await;
    assert_eq!(login.json["data"]["next"], "change-password");
    let cookie = login.cookie();
    assert_eq!(running.me(&cookie).await.status, 403);
    let status = running
        .call("GET", "/api/owner/status", "", &[("cookie", &cookie)])
        .await;
    assert_eq!(status.json["data"]["mustChange"], true);
    let devices = running
        .call("GET", "/api/owner/devices", "", &[("cookie", &cookie)])
        .await;
    assert_eq!(devices.status, 403);
    let wrong_host = running
        .call("GET", "/api/office/me", "", &[("host", "external.invalid")])
        .await;
    assert_eq!(wrong_host.status, 421);
    let large = running
        .call(
            "POST",
            "/api/owner/login",
            &"x".repeat(17_000),
            &[("content-type", "application/json")],
        )
        .await;
    assert_eq!(large.status, 413);
    for _ in 0..3 {
        assert_eq!(running.login("wrong", PASSWORD).await.status, 401);
    }
    let throttled = running.login("owner", PASSWORD).await;
    assert_eq!(throttled.status, 429);
    assert!(throttled.headers.contains_key("retry-after"));
    let raw: Value =
        serde_json::from_slice(&fs::read(data.0.join("owner-auth.json")).unwrap()).unwrap();
    assert!(raw["throttles"]["src:loopback"].is_object());
    running.stop().await;
}
