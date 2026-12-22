//! Sign in with the native CLI, use the saved session and sign out.
use super::{Fixture, INVITED, PASSWORD, Running, account};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Output, Stdio},
};
use tokio::{io::AsyncWriteExt, process::Command};

async fn native_cli(running: &Running, state: &Path, arguments: &[&str], input: &str) -> Output {
    let backend = env::var_os("REVERIE_TEST_BACKEND").expect("use the built native CLI");
    let mut child = Command::new(backend)
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("REVERIE_API_URL", format!("http://{}", running.authority))
        .env("XDG_STATE_HOME", state)
        .arg("--office")
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin);
    child.wait_with_output().await.unwrap()
}

#[tokio::test]
#[ignore = "requires REVERIE_TEST_BACKEND pointing to the built native CLI"]
async fn native_cli_signs_in_with_a_recovery_code_and_signs_out() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    let mut invited = account("invited", 1);
    invited["totp"] =
        json!({ "secret":"GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", "enabledAt":1, "lastStep":0 });
    let hash = format!("{:x}", Sha256::digest(b"k7qm2xfa9d3p"));
    invited["recovery"] = json!([{ "hash":hash }]);
    data.write(&format!("people/{INVITED}/owner-auth.json"), invited);
    data.roster(false);
    let running = Running::start(&data.0).await;
    let state = Fixture::new();

    let answers = format!("invited\n{PASSWORD}\nK7QM-2XFA-9D3P\n");
    let login = native_cli(&running, &state.0, &["login", "--json"], &answers).await;
    assert!(login.status.success(), "{login:?}");
    let sessions = state.0.join("reverie/office-sessions");
    let saved = fs::read_dir(&sessions)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    let [saved] = &saved[..] else {
        panic!("one saved session: {saved:?}");
    };
    assert_eq!(fs::metadata(saved).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&sessions).unwrap().mode() & 0o777, 0o700);
    let cookie = fs::read_to_string(saved).unwrap();
    let cookie = cookie.trim_end();
    assert_eq!(running.me(cookie).await.status, 200);

    let who = native_cli(&running, &state.0, &["whoami", "--json"], "").await;
    assert!(who.status.success(), "{who:?}");
    let who: Value = serde_json::from_slice(&who.stdout).unwrap();
    assert_eq!(who["data"]["username"], "invited");

    let owner = native_cli(
        &running,
        &state.0,
        &["login"],
        &format!("owner\n{PASSWORD}\n"),
    )
    .await;
    assert!(owner.status.success(), "{owner:?}");
    assert_eq!(running.me(cookie).await.status, 401);
    let who = native_cli(&running, &state.0, &["whoami", "--json"], "").await;
    let who: Value = serde_json::from_slice(&who.stdout).unwrap();
    assert_eq!(who["data"]["username"], "owner");
    let cookie = fs::read_to_string(saved).unwrap();

    let logout = native_cli(&running, &state.0, &["logout"], "").await;
    assert!(logout.status.success(), "{logout:?}");
    assert!(!saved.exists());
    assert_eq!(running.me(cookie.trim_end()).await.status, 401);
    let who = native_cli(&running, &state.0, &["whoami"], "").await;
    assert_eq!(who.status.code(), Some(3), "{who:?}");

    let refused = native_cli(&running, &state.0, &["login"], "owner\nincorrect\n").await;
    assert_eq!(refused.status.code(), Some(3), "{refused:?}");
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        "reverie: Wrong credentials\n"
    );
    assert_eq!(fs::read_dir(&sessions).unwrap().count(), 0);
    running.stop().await;
}
