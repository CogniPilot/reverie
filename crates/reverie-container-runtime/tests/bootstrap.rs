#![cfg(feature = "test-fixtures")]
//! Start the real entrypoint with a PATH that contains no interpreter.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const FIXTURE: &str = env!("CARGO_BIN_EXE_reverie-container-fixture");

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        let mut random = [0; 12];
        getrandom::getrandom(&mut random).unwrap();
        let path = env::temp_dir().join(format!("reverie-boot-{}", URL_SAFE_NO_PAD.encode(random)));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::create_dir(path.join("bin")).unwrap();
        for alias in [
            "reverie",
            "reverie-kokoro",
            "reverie-speech",
            "reverie-install-clis",
            "codex",
        ] {
            symlink(FIXTURE, path.join("bin").join(alias)).unwrap();
        }
        Self(path)
    }

    fn data(&self) -> PathBuf {
        self.0.join("instances/default")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reverie-container-start"));
        command
            .env_clear()
            .env("PATH", self.0.join("bin"))
            .env("HOME", &self.0)
            .env("TMPDIR", self.0.join("scratch/tmp"))
            .env("REVERIE_DATA", self.data())
            .env("REVERIE_BOOT_FIXTURE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn succeeded(output: Output) -> Output {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn real_tool(name: &str) -> PathBuf {
    env::split_paths(&env::var_os("PATH").unwrap())
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{name} missing from the development environment"))
}

#[test]
fn fresh_start_and_recreate_preserve_private_credential_and_owner_state() {
    let root = Root::new();
    let data = root.data();
    let console = data.join("console");
    let output = succeeded(root.command().output().unwrap());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        value["argv"],
        json!(["web", "--host", "0.0.0.0", "--port", "3000"])
    );
    assert_eq!(value["console"], json!(console));
    assert_eq!(value["username"], "owner");
    assert_eq!(value["credentialLength"], 24);
    assert_eq!(value["setup"], "1");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("synthetic provider installation unavailable"));
    assert!(stderr.contains("synthetic Kokoro started"));
    let secret = data.join("owner-password");
    let password = fs::read_to_string(&secret).unwrap();
    assert_eq!(mode(&secret), 0o600);
    assert_eq!(URL_SAFE_NO_PAD.decode(password.trim()).unwrap().len(), 18);
    assert!(!stderr.contains(password.trim()));
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains(password.trim())
    );
    assert!(root.0.join("scratch/tmp").is_dir());
    for name in ["claude", "codex"] {
        let profile = data.join("accounts").join(name);
        assert_eq!(value[name], json!(profile));
        assert_eq!(mode(&profile), 0o700);
    }
    let account = console.join("owner-auth.json");
    let marker = console.join("owner-auth.policy");
    assert!(!account.exists());
    assert!(!marker.exists());
    fs::write(&account, "{}").unwrap();
    let missing = root.0.join("missing-owner-policy");
    symlink(&missing, &marker).unwrap();
    let restarted = succeeded(root.command().output().unwrap());
    assert_eq!(fs::read_to_string(secret).unwrap(), password);
    assert_eq!(fs::read_to_string(account).unwrap(), "{}");
    assert_eq!(fs::read_link(marker).unwrap(), missing);
    assert!(!missing.exists());
    assert!(
        !String::from_utf8(restarted.stderr)
            .unwrap()
            .contains("credential created")
    );
    assert_eq!(fs::read_dir(data.join("backups")).unwrap().count(), 0);
}

#[test]
fn supplied_values_and_explicit_command_are_preserved() {
    let root = Root::new();
    let console = root.0.join("custom instance/nested/data");
    let output = succeeded(
        root.command()
            .arg("reverie")
            .arg("--version")
            .env("REVERIE_DATA_DIR", &console)
            .env("REVERIE_PASSWORD", "chosen")
            .env("CLAUDE_CONFIG_DIR", "/elsewhere/claude")
            .env("CODEX_HOME", "/elsewhere/codex")
            .output()
            .unwrap(),
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["argv"], json!(["--version"]));
    assert_eq!(value["console"], json!(console));
    assert_eq!(value["claude"], "/elsewhere/claude");
    assert_eq!(value["codex"], "/elsewhere/codex");
    assert_eq!(value["credentialLength"], 6);
    assert_eq!(mode(&console), 0o700);
    assert_eq!(mode(&console.join(".env")), 0o600);
    assert_eq!(
        fs::read_to_string(console.join(".env")).unwrap(),
        "REVERIE_USERNAME=owner\nREVERIE_PASSWORD=chosen\n"
    );
    assert_eq!(fs::read_dir(&console).unwrap().count(), 1);
    assert!(!root.data().join("owner-password").exists());
    assert!(
        !String::from_utf8(output.stderr)
            .unwrap()
            .contains("synthetic Kokoro started")
    );
}

#[test]
fn startup_respects_optional_service_settings_and_provider_precedence() {
    let root = Root::new();
    for (name, value) in [
        ("REVERIE_KOKORO_ENABLED", "0"),
        ("REVERIE_KOKORO_URL", "http://operator-service:8091"),
    ] {
        let output = succeeded(root.command().env(name, value).output().unwrap());
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains("synthetic Kokoro started")
        );
    }
    let mutable_bin = root.data().join("tools/bin");
    fs::create_dir(&mutable_bin).unwrap();
    symlink(real_tool("false"), mutable_bin.join("codex")).unwrap();
    let output = succeeded(root.command().arg("codex").output().unwrap());
    assert_eq!(output.stdout, b"managed-provider-guard\n");
    let absent = root
        .command()
        .arg("explicitly-missing-command")
        .output()
        .unwrap();
    assert_eq!(absent.status.code(), Some(127));
}

#[test]
fn concurrent_first_starts_publish_one_credential() {
    let root = Root::new();
    let first = root.command().spawn().unwrap();
    let second = succeeded(root.command().output().unwrap());
    let first = succeeded(first.wait_with_output().unwrap());
    let generated = [first.stderr, second.stderr]
        .iter()
        .filter(|log| String::from_utf8_lossy(log).contains("credential created"))
        .count();
    assert_eq!(generated, 1);
    let data = root.data();
    let password = fs::read_to_string(data.join("owner-password")).unwrap();
    let dotenv = fs::read_to_string(data.join("console/.env")).unwrap();
    assert_eq!(
        dotenv,
        format!("REVERIE_USERNAME=owner\nREVERIE_PASSWORD={password}")
    );
}

#[test]
fn refuses_linked_bootstrap_credential_without_changing_its_target() {
    let root = Root::new();
    let data = root.data();
    fs::create_dir_all(&data).unwrap();
    let target = root.0.join("foreign");
    fs::write(&target, "unrelated").unwrap();
    let password = data.join("owner-password");
    symlink(&target, &password).unwrap();
    let output = root.command().output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read_link(password).unwrap(), target);
    assert_eq!(fs::read_to_string(target).unwrap(), "unrelated");
    assert!(!data.join("console/.env").exists());
}

fn start_version(root: &Root, version: &str) -> Value {
    let output = succeeded(
        root.command()
            .env("REVERIE_VERSION", version)
            .output()
            .unwrap(),
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn record_backups(data: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(data.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("records-")
        })
        .collect();
    found.sort();
    found
}

/// The console as the office leaves it: its records, a chat database whose newest rows are still
/// only in the write-ahead log, and the bulk folders.
fn office_console(console: &Path) -> rusqlite::Connection {
    fs::write(console.join("state.json"), "{\"kept\":true}").unwrap();
    fs::write(console.join("company.json"), "{\"employees\":[]}").unwrap();
    fs::create_dir_all(console.join("people")).unwrap();
    fs::write(console.join("people/owner.json"), "{}").unwrap();
    symlink("state.json", console.join("state-link")).unwrap();
    for bulk in [
        "accounts/codex/sessions",
        "chat-backups",
        "chat-archive",
        "chatroom-files-deleted",
        "chatroom-files-before-shared-1",
    ] {
        fs::create_dir_all(console.join(bulk)).unwrap();
        fs::write(console.join(bulk).join("bulk"), "bulk").unwrap();
    }
    let chat = rusqlite::Connection::open(console.join("chat.db")).unwrap();
    chat.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE messages(text TEXT); INSERT INTO messages VALUES ('kept');",
    )
    .unwrap();
    assert!(console.join("chat.db-wal").metadata().unwrap().len() > 0);
    chat
}

#[test]
fn a_version_change_backs_up_only_the_office_records_and_keeps_the_newest_three() {
    let root = Root::new();
    let data = root.data();
    let console = data.join("console");
    start_version(&root, "v0");
    let _open = office_console(&console);
    fs::write(data.join("backups/console-v-old.tar"), "an earlier archive").unwrap();
    let started = start_version(&root, "v1");
    assert_eq!(started["backupFailed"], Value::Null);
    let backups = record_backups(&data);
    assert_eq!(backups.len(), 1);
    let backup = &backups[0];
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("-v0")
    );
    assert_eq!(
        fs::read_to_string(backup.join("state.json")).unwrap(),
        "{\"kept\":true}"
    );
    assert!(backup.join("company.json").is_file());
    assert!(backup.join("people/owner.json").is_file());
    assert_eq!(
        fs::read_link(backup.join("state-link")).unwrap(),
        Path::new("state.json")
    );
    for left_out in [
        "accounts",
        "chat-backups",
        "chat-archive",
        "chatroom-files-deleted",
        "chatroom-files-before-shared-1",
        "chat.db-wal",
        "chat.db-shm",
    ] {
        assert!(!backup.join(left_out).exists(), "{left_out}");
    }
    // SQLite's backup took in the rows that were only in the log.
    let copy = rusqlite::Connection::open(backup.join("chat.db")).unwrap();
    let text: String = copy
        .query_row("SELECT text FROM messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(text, "kept");
    // The same version starting again makes no backup; each change makes one, and three are kept.
    start_version(&root, "v1");
    assert_eq!(record_backups(&data).len(), 1);
    for version in ["v2", "v3", "v4"] {
        start_version(&root, version);
    }
    let labels: Vec<String> = record_backups(&data)
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .map(|name| name.rsplit('-').next().unwrap().to_owned())
        .collect();
    assert_eq!(labels, ["v1", "v2", "v3"]);
    assert_eq!(
        fs::read_to_string(data.join("backups/console-v-old.tar")).unwrap(),
        "an earlier archive"
    );
}

#[test]
fn a_failed_backup_is_logged_and_the_office_starts_anyway_and_is_told_why() {
    let root = Root::new();
    let data = root.data();
    let console = data.join("console");
    start_version(&root, "v0");
    fs::write(console.join("state.json"), "{\"kept\":true}").unwrap();
    let mut damaged = b"SQLite format 3\0".to_vec();
    damaged.extend_from_slice(&[0xff; 4096]);
    fs::write(console.join("chat.db"), damaged).unwrap();
    let output = succeeded(
        root.command()
            .env("REVERIE_VERSION", "v1")
            .output()
            .unwrap(),
    );
    let started: Value = serde_json::from_slice(&output.stdout).unwrap();
    let reason = started["backupFailed"].as_str().unwrap();
    assert!(
        reason.contains("could not be backed up before v1 first started"),
        "{reason}"
    );
    assert!(reason.contains("chat.db"), "{reason}");
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(log.contains("the office starts anyway"), "{log}");
    assert_eq!(
        fs::read_to_string(data.join(".image-version"))
            .unwrap()
            .trim(),
        "v1"
    );
    // Nothing half-written is left, and the records themselves are unchanged.
    assert_eq!(fs::read_dir(data.join("backups")).unwrap().count(), 0);
    assert_eq!(
        fs::read_to_string(console.join("state.json")).unwrap(),
        "{\"kept\":true}"
    );
    // The failure belongs to that one change: the next start of the same version is quiet.
    assert_eq!(start_version(&root, "v1")["backupFailed"], Value::Null);
}

#[test]
fn speech_starts_only_for_the_opted_in_local_web_service() {
    let root = Root::new();
    let started = |output: Output| {
        String::from_utf8(succeeded(output).stderr)
            .unwrap()
            .contains("synthetic speech started")
    };
    assert!(!started(root.command().output().unwrap()));
    assert!(started(
        root.command()
            .env("REVERIE_VOICE_ENABLED", "1")
            .output()
            .unwrap()
    ));
    assert!(!started(
        root.command()
            .env("REVERIE_VOICE_ENABLED", "1")
            .env("REVERIE_VOICE_TURN_URL", "http://operator-service:8090")
            .output()
            .unwrap()
    ));
    assert!(!started(
        root.command()
            .env("REVERIE_VOICE_ENABLED", "1")
            .args(["reverie", "--version"])
            .output()
            .unwrap()
    ));
}

#[test]
fn the_data_check_hands_the_paths_to_the_office_and_writes_nothing() {
    let root = Root::new();
    let data = root.data();
    let output = succeeded(root.command().arg("--check-data").output().unwrap());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let console = data.join("console");
    assert_eq!(
        value["argv"],
        json!(["check-data", "--data", console.to_str().unwrap()])
    );
    assert_eq!(value["console"], json!(console));
    // Nothing was prepared: no folder, credential, .env, version marker or backup.
    assert!(!data.exists());
    assert!(
        !String::from_utf8(output.stderr)
            .unwrap()
            .contains("synthetic")
    );
}

#[test]
fn a_voice_service_that_ends_is_started_again_and_its_state_is_published() {
    let root = Root::new();
    let starts = root.0.join("voice-starts");
    let runtime = root.0.join("runtime");
    fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
    let output = succeeded(
        root.command()
            .env("REVERIE_RUNTIME_STATUS_FILE", runtime.join("runtime.json"))
            .env("REVERIE_BOOT_FIXTURE_STARTS", &starts)
            .env("REVERIE_BOOT_FIXTURE_VOICE_FAILS", "1")
            .env("REVERIE_BOOT_FIXTURE_HOLD_MS", "7000")
            .output()
            .unwrap(),
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let status = runtime.join("voice.json");
    assert_eq!(value["voiceStatus"], json!(status));
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(
        log.contains("kokoro exited: exit status: 1; started again in 5s"),
        "{log}"
    );
    let started = fs::read_to_string(&starts).unwrap().lines().count();
    assert!(started >= 2, "Kokoro was started {started} times\n{log}");
    // The office has ended: so has the supervisor, which says so last.
    let published: Value = serde_json::from_slice(&fs::read(&status).unwrap()).unwrap();
    assert_eq!(published["parts"]["kokoro"]["state"], "stopped");
    assert!(published["updatedAt"].as_u64().unwrap() > 0);
}
