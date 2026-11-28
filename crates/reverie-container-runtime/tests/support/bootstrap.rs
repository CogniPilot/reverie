use serde_json::json;
use std::{env, fs, io::Write, path::Path, process::ExitCode, thread, time::Duration};

/// A voice service: says it started, counts its start when asked to, and fails when asked to.
fn voice(said: &str) -> ExitCode {
    eprintln!("{said}");
    if let Some(starts) = env::var_os("REVERIE_BOOT_FIXTURE_STARTS") {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(starts)
            .unwrap();
        writeln!(file, "{said}").unwrap();
    }
    if env::var_os("REVERIE_BOOT_FIXTURE_VOICE_FAILS").is_some() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Whether the supervisor has published every service it started as past `starting`.
fn voice_started(status: &std::ffi::OsStr) -> bool {
    let text = fs::read_to_string(status).unwrap_or_default();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let parts = value["parts"].as_object().cloned().unwrap_or_default();
    !parts.is_empty() && parts.values().all(|part| part["state"] != "starting")
}

/// The office: once the voice supervisor has started every service, it stays for
/// `REVERIE_BOOT_FIXTURE_HOLD_MS` (by default a moment when there is voice, so a service can say it started).
fn office_runs() {
    let status = env::var_os("REVERIE_VOICE_STATUS_FILE");
    if let Some(status) = &status {
        for _ in 0..200 {
            if voice_started(status) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
    let moment = if status.is_some() { 300 } else { 0 };
    let hold = env::var("REVERIE_BOOT_FIXTURE_HOLD_MS").map_or(moment, |ms| ms.parse().unwrap());
    thread::sleep(Duration::from_millis(hold));
}

pub(super) fn run() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match Path::new(&args[0]).file_name().unwrap().to_str().unwrap() {
        "reverie-install-clis" => {
            eprintln!("synthetic provider installation unavailable");
            ExitCode::FAILURE
        }
        "reverie-kokoro" => voice("synthetic Kokoro started"),
        "reverie-speech" => voice("synthetic speech started"),
        "codex" => {
            println!("managed-provider-guard");
            ExitCode::SUCCESS
        }
        "reverie" if args.get(1).is_some_and(|argument| argument == "check-data") => {
            println!(
                "{}",
                json!({"argv": &args[1..], "console": env::var("REVERIE_DATA_DIR").unwrap()})
            );
            ExitCode::SUCCESS
        }
        "reverie" => {
            office_runs();
            let value = |key| env::var(key).unwrap();
            println!(
                "{}",
                json!({
                    "argv": &args[1..],
                    "console": value("REVERIE_DATA_DIR"),
                    "setup": value("REVERIE_OWNER_SETUP"),
                    "username": value("REVERIE_USERNAME"),
                    "credentialLength": value("REVERIE_PASSWORD").len(),
                    "claude": value("CLAUDE_CONFIG_DIR"),
                    "codex": value("CODEX_HOME"),
                    "backupFailed": env::var("REVERIE_VERSION_BACKUP_FAILED").ok(),
                    "voiceStatus": env::var("REVERIE_VOICE_STATUS_FILE").ok(),
                })
            );
            ExitCode::SUCCESS
        }
        name => panic!("unexpected startup fixture {name}"),
    }
}
