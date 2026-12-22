use super::{Fixture, INVITED, PASSWORD, PrivateTmux, Running, account, cli_reply, owner_cli};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::{OpenOptionsExt, symlink},
    time::Duration,
};
use tokio::time::{sleep, timeout};

const ID: &str = "ab123456-shell";
const COLLISION: &str = "ab123456-other";
const NAME: &str = "reverie-ab123456";
const SHELL: &str = "/api/sessions/ab123456-shell/shell";
const RECOVER: &str = "/api/sessions/ab123456-shell/shell/recover";
const COLLIDING_SHELL: &str = "/api/sessions/ab123456-other/shell";
const VIEW: &str = "/api/sessions/ab123456-shell/terminal";
const METADATA: &str = "/api/mux/metadata/status";

#[tokio::test]
async fn starts_and_respawns_one_saved_shell_and_publishes_its_recoverable_binding() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    seed(&data, tmux.pid());
    let running = shell_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let owner = headers(&cookie, &origin);
    assert_eq!(
        running
            .call("POST", SHELL, "{}", &headers(&guest, &origin))
            .await
            .status,
        403
    );
    assert_eq!(
        running.call("POST", SHELL, "{}", &owner[..1]).await.status,
        403
    );
    assert!(
        !tmux
            .execute(&["list-sessions", "-F", "#{session_name}"])
            .contains(NAME)
    );
    if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        let cli = owner_cli(&running, &cookie, &["shell", ID]).await;
        assert_eq!(cli_reply(cli).await, json!({}));
    } else {
        open(&running, &owner).await;
    }
    let first = binding(&data, &tmux);
    let command = tmux.execute(&["display-message", "-t", NAME, "-p", "#{pane_start_command}"]);
    assert!(command.contains("fixture-shell"), "{command}");
    assert_eq!(running.call("GET", VIEW, "", &owner).await.status, 200);
    assert_eq!(
        running
            .call("POST", COLLIDING_SHELL, "{}", &owner)
            .await
            .status,
        409
    );
    open(&running, &owner).await;
    assert_eq!(binding(&data, &tmux), first);

    tmux.execute(&["send-keys", "-t", NAME, "exit", "Enter"]);
    timeout(Duration::from_secs(4), async {
        while tmux
            .execute(&["display-message", "-t", NAME, "-p", "#{pane_dead}"])
            .trim()
            != "1"
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("The shell exited into a retained dead pane");
    open(&running, &owner).await;
    let second = binding(&data, &tmux);
    assert_ne!(first, second);
    running.stop().await;

    let restarted = shell_office(&data).await;
    let cookie = restarted.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", restarted.authority);
    let owner = headers(&cookie, &origin);
    assert_eq!(restarted.call("GET", VIEW, "", &owner).await.status, 200);
    open(&restarted, &owner).await;
    assert_eq!(binding(&data, &tmux), second);
    restarted.stop().await;
}

#[tokio::test]
async fn a_busy_metadata_file_retries_the_observation_without_restarting_the_shell() {
    let data = Fixture::new();
    let tmux = PrivateTmux(data.0.clone());
    seed(&data, i32::try_from(std::process::id()).unwrap());
    let running = shell_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let owner = headers(&cookie, &origin);
    let file = lock_metadata(&data);
    let settled = async {
        wait_for_metadata_retry(&running, &owner).await;
        let pid = shell_pid(&tmux);
        let saved: Value =
            serde_json::from_slice(&fs::read(data.0.join("mux-sessions.json")).unwrap()).unwrap();
        assert_eq!(saved.as_array().unwrap().len(), 1);
        drop(file);
        pid
    };
    let (reply, pid) = {
        let call = running.call("POST", SHELL, "{}", &owner);
        tokio::pin!(call);
        let pid = tokio::select! {
            reply = &mut call => panic!("Unexpected shell response {}", reply.json),
            pid = settled => pid,
        };
        (call.await, pid)
    };
    assert_eq!(reply.status, 200, "{}", reply.json);
    assert_eq!(binding(&data, &tmux), pid);
    let state = running.call("GET", METADATA, "", &owner).await;
    assert_eq!(
        state.json["data"]["muxMetadataPublication"]["kind"],
        "no-hold-observed"
    );
    running.stop().await;
}

#[tokio::test]
async fn an_interrupted_launch_recovers_only_its_original_scope_and_pane() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    seed(&data, tmux.pid());
    let running = shell_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let owner = headers(&cookie, &origin);
    let file = lock_metadata(&data);
    tokio::select! {
        () = wait_for_metadata_retry(&running, &owner) => {},
        unexpected = running.call("POST", SHELL, "{}", &owner) => panic!("Unexpected shell response {}", unexpected.json),
    }
    let pid = shell_pid(&tmux);
    running.stop().await;
    drop(file);
    let restarted = shell_office(&data).await;
    let cookie = restarted.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", restarted.authority);
    let owner = headers(&cookie, &origin);
    assert_eq!(
        restarted.call("POST", SHELL, "{}", &owner).await.status,
        409
    );
    let hold = restarted
        .call(
            "GET",
            "/api/sessions/ab123456-shell/provider-hold",
            "",
            &owner,
        )
        .await;
    assert_eq!(hold.json["data"]["launchHeld"], true);
    assert_eq!(hold.json["data"]["shellRecovery"]["path"], RECOVER);
    let invited = restarted.login("invited", PASSWORD).await.cookie();
    assert_eq!(
        restarted
            .call("POST", RECOVER, "{}", &headers(&invited, &origin))
            .await
            .status,
        403
    );
    assert_eq!(
        restarted
            .call("POST", RECOVER, "{}", &owner[..1])
            .await
            .status,
        403
    );

    let original = fs::read(data.0.join("state.json")).unwrap();
    let mut moved: Value = serde_json::from_slice(&original).unwrap();
    let other_workspace = data.0.join("other-case");
    fs::create_dir(&other_workspace).unwrap();
    moved["sessions"][ID]["workingDir"] = json!(other_workspace);
    data.write("state.json", moved);
    assert_eq!(
        restarted.call("POST", RECOVER, "{}", &owner).await.status,
        409
    );
    assert_eq!(shell_pid(&tmux), pid);
    fs::write(data.0.join("state.json"), original).unwrap();

    let expected = json!({"success":true,"data":{"sessionId":ID,"state":"recovered"}});
    if std::env::var_os("REVERIE_TEST_BACKEND").is_some() {
        let cli = owner_cli(&restarted, &cookie, &["shell", ID, "--recover"]).await;
        assert_eq!(cli_reply(cli).await, expected);
    } else {
        let reply = restarted.call("POST", RECOVER, "{}", &owner).await;
        assert_eq!(reply.status, 200, "{}", reply.json);
        assert_eq!(reply.json, expected);
    }
    assert_eq!(binding(&data, &tmux), pid);
    let replay = restarted.call("POST", RECOVER, "{}", &owner).await;
    assert_eq!(replay.json["data"]["state"], "already-registered");
    assert_eq!(binding(&data, &tmux), pid);
    restarted.stop().await;
}

#[tokio::test]
async fn recovery_refreshes_metadata_after_an_unrelated_row_changes_without_restarting() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    seed(&data, tmux.pid());
    let running = shell_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let owner = headers(&cookie, &origin);
    let lock = lock_metadata(&data);
    let (refusal, pid) = {
        let post = running.call("POST", SHELL, "{}", &owner);
        tokio::pin!(post);
        tokio::select! {
            () = wait_for_metadata_retry(&running, &owner) => {},
            unexpected = &mut post => panic!("Unexpected shell response {}", unexpected.json),
        }
        let pid = shell_pid(&tmux);
        let mut metadata = read_document(&data, "mux-sessions.json");
        metadata[0]["otherEdit"] = json!("preserve it");
        data.write("mux-sessions.json", metadata);
        drop(lock);
        (post.await, pid)
    };
    assert_eq!(refusal.status, 503, "{}", refusal.json);
    assert_eq!(
        running.call("POST", RECOVER, "{}", &owner).await.status,
        200
    );
    assert_eq!(binding(&data, &tmux), pid);
    assert_eq!(
        read_document(&data, "mux-sessions.json")[0]["otherEdit"],
        "preserve it"
    );
    let status = running.call("GET", METADATA, "", &owner).await;
    assert_eq!(
        status.json["data"]["muxMetadataPublication"]["kind"],
        "reconciled"
    );
    running.stop().await;
}

#[tokio::test]
async fn recovery_finishes_a_launch_whose_pane_binding_was_already_published() {
    let data = Fixture::new();
    let Some(tmux) = PrivateTmux::start(&data.0) else {
        return;
    };
    seed(&data, tmux.pid());
    let running = shell_office(&data).await;
    let cookie = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    let owner = headers(&cookie, &origin);
    let metadata_lock = lock_metadata(&data);
    let state_lock = {
        let launch = running.call("POST", SHELL, "{}", &owner);
        tokio::pin!(launch);
        tokio::select! {
            () = wait_for_metadata_retry(&running, &owner) => {},
            unexpected = &mut launch => panic!("Unexpected shell response {}", unexpected.json),
        }
        let state_lock = fs::OpenOptions::new()
            .write(true)
            .open(data.0.join("state.json.lock"))
            .unwrap();
        state_lock.try_lock().unwrap();
        drop(metadata_lock);
        let result = launch.await;
        assert_eq!(result.status, 503, "{}", result.json);
        state_lock
    };
    let pid = shell_pid(&tmux);
    assert_eq!(read_document(&data, "mux-sessions.json")[1]["pid"], pid);
    assert!(
        read_document(&data, "state.json")["__providerLaunchIntentsV1"]["rows"][ID].is_object()
    );
    drop(state_lock);
    let result = running.call("POST", RECOVER, "{}", &owner).await;
    assert_eq!(result.status, 200, "{}", result.json);
    assert_eq!(binding(&data, &tmux), pid);
    running.stop().await;
}

fn read_document(data: &Fixture, name: &str) -> Value {
    serde_json::from_slice(&fs::read(data.0.join(name)).unwrap()).unwrap()
}

async fn shell_office(data: &Fixture) -> Running {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let shell = data.0.join("fixture-shell");
    if !shell.exists() {
        let real = std::env::split_paths(&path)
            .map(|directory| directory.join("sh"))
            .find(|candidate| candidate.is_file())
            .expect("A shell on the test PATH");
        symlink(real, &shell).unwrap();
    }
    Running::with_env(
        &data.0,
        false,
        &[
            ("PATH", &path),
            ("HOME", data.0.as_os_str()),
            ("SHELL", shell.as_os_str()),
            ("TMUX_TMPDIR", data.0.as_os_str()),
            ("REVERIE_TMUX_SOCKET", OsStr::new("mux-stats")),
        ],
    )
    .await
}

fn lock_metadata(data: &Fixture) -> fs::File {
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(data.0.join(".mux-sessions.json.lock"))
        .unwrap();
    file.try_lock().unwrap();
    file
}

fn shell_pid(tmux: &PrivateTmux) -> i32 {
    tmux.execute(&["display-message", "-t", NAME, "-p", "#{pane_pid}"])
        .trim()
        .parse()
        .unwrap()
}

async fn wait_for_metadata_retry(running: &Running, owner: &[(&str, &str)]) {
    timeout(Duration::from_secs(6), async {
        loop {
            let state = running.call("GET", METADATA, "", owner).await;
            if state.json["data"]["muxMetadataPublication"]["kind"] == "retrying" {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("The Office deferred its original metadata write");
}

async fn open(running: &Running, owner: &[(&str, &str)]) {
    let result = running.call("POST", SHELL, "{}", owner).await;
    assert_eq!(result.status, 200, "{}", result.json);
}

fn seed(data: &Fixture, other: i32) {
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    let shell = |id| json!({"id":id,"mode":"shell","status":"idle","workingDir":data.0,"custom":{"future":5},"paneExit":{"reason":"old"}});
    data.write("state.json", json!({"sessions":{(ID):shell(ID),(COLLISION):shell(COLLISION)},"unknownTopLevel":{"bytes":"kept"}}));
    data.write("mux-sessions.json", json!([{"sessionId":"other-tab","muxName":"reverie-ac","pid":other,"future":{"keep":true}}]));
}

fn binding(data: &Fixture, tmux: &PrivateTmux) -> i32 {
    let mux: Value =
        serde_json::from_slice(&fs::read(data.0.join("mux-sessions.json")).unwrap()).unwrap();
    assert_eq!(mux[0]["future"], json!({"keep":true}));
    assert_eq!(mux[1]["sessionId"], ID);
    assert_eq!(mux[1]["muxName"], NAME);
    assert_eq!(mux[1]["attached"], false);
    let pid = shell_pid(tmux);
    assert_eq!(mux[1]["pid"], pid);
    let state: Value =
        serde_json::from_slice(&fs::read(data.0.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["sessions"][ID]["custom"], json!({"future":5}));
    assert!(state["sessions"][ID].get("paneExit").is_none());
    assert!(state["__providerLaunchIntentsV1"]["rows"].get(ID).is_none());
    assert_eq!(state["unknownTopLevel"], json!({"bytes":"kept"}));
    pid
}

fn headers<'a>(cookie: &'a str, origin: &'a str) -> [(&'static str, &'a str); 3] {
    [
        ("cookie", cookie),
        ("origin", origin),
        ("content-type", "application/json"),
    ]
}
