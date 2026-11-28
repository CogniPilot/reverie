#![cfg(feature = "test-fixtures")]
//! Exercise the real supervisor with native child processes and an empty PATH.
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let mut random = [0_u8; 4];
        getrandom::getrandom(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        // Short: the runtime directory inside it holds Unix sockets, whose paths are bounded.
        let path = std::env::temp_dir().join(format!("rct-{suffix}"));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::write(path.join("model.gguf"), "synthetic model fixture").unwrap();
        Self(path)
    }

    fn command(&self, model: bool) -> Command {
        let fixture = env!("CARGO_BIN_EXE_reverie-container-fixture");
        let mut command = Command::new(env!("CARGO_BIN_EXE_reverie-container-runtime"));
        command
            .env_clear()
            .env("PATH", "")
            .env("TMPDIR", &self.0)
            .env("REVERIE_DATA", &self.0)
            .env("REVERIE_FIXTURE_STATE", &self.0)
            .env("REVERIE_GPU_PUBLISHER", fixture)
            .env("REVERIE_MODEL_RELAY", fixture)
            .env("REVERIE_MODEL_RELAY_SCRIPT", "relay-fixture")
            .arg(fixture)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if model {
            command
                .env("REVERIE_LLAMA_SERVER", fixture)
                .env("REVERIE_LOCAL_MODEL", self.0.join("model.gguf"))
                .env("REVERIE_LOCAL_MODEL_ALIAS", "selected-model")
                .env("REVERIE_LOCAL_MODEL_SAMPLING_PROFILE", "qwen3.8-thinking");
        }
        command
    }

    fn ready(&self, role: &str) -> i32 {
        let path = self.0.join(format!("{role}.pid"));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(value) = fs::read_to_string(&path)
                && let Ok(pid) = value.parse()
            {
                return pid;
            }
            assert!(Instant::now() < deadline, "{role} did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// One command on the runtime's model control socket, and its JSON answer.
    fn control(&self, order: &str) -> serde_json::Value {
        let path = self.0.join("control-path");
        until(Duration::from_secs(5), || path.exists());
        let mut stream = UnixStream::connect(fs::read_to_string(path).unwrap()).unwrap();
        stream.write_all(format!("{order}\n").as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    }

    fn state(&self) -> String {
        self.control("status")["state"].as_str().unwrap().to_owned()
    }

    /// The configured model socket the laptops and the relay use.
    fn front(&self) -> PathBuf {
        self.0.join("runtime/model/default.sock")
    }

    /// What the runtime publishes of one optional part.
    fn part(&self, role: &str) -> serde_json::Value {
        let path = self.0.join("runtime-path");
        until(Duration::from_secs(5), || path.exists());
        let published: serde_json::Value =
            serde_json::from_slice(&fs::read(fs::read_to_string(path).unwrap()).unwrap()).unwrap();
        published["parts"][role].clone()
    }

    fn starts(&self, role: &str) -> usize {
        fs::read_to_string(self.0.join(format!("{role}.starts")))
            .map_or(0, |starts| starts.lines().count())
    }

    fn model_starts(&self) -> usize {
        fs::read_to_string(self.0.join("model.starts")).map_or(0, |starts| starts.lines().count())
    }
}

fn until(limit: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(
            Instant::now() < deadline,
            "condition not reached in {limit:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A request through the configured model socket, as a laptop's relay sends it.
fn request(front: &Path) -> String {
    let mut stream = UnixStream::connect(front).unwrap();
    stream
        .write_all(b"GET /v1/models HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            panic!("container supervisor did not settle its children");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn terminate(child: &mut Child) {
    kill(
        Pid::from_raw(i32::try_from(child.id()).unwrap()),
        Signal::SIGTERM,
    )
    .unwrap();
    assert!(wait(child).success());
}

#[test]
fn runs_without_a_host_profile_or_host_control_programs_and_reaps_children() {
    let fixture = Fixture::new();
    let mut child = fixture.command(true).spawn().unwrap();
    let mut pids: Vec<_> = ["relay", "telemetry", "website"]
        .map(|role| fixture.ready(role))
        .into();
    // The model server is loaded only when the office asks for it.
    assert!(!fixture.0.join("model.pid").exists());
    assert_eq!(fixture.state(), "stopped");
    assert_eq!(fixture.control("start")["wanted"], true);
    pids.push(fixture.ready("model"));
    let model_args = fs::read_to_string(fixture.0.join("model.args")).unwrap();
    assert!(model_args.contains("--alias\nselected-model\n"));
    assert!(model_args.contains("--cache-type-k\nf16\n--cache-type-v\nf16\n"));
    assert!(model_args.contains("preserve_thinking"));
    let telemetry = fs::read_to_string(fixture.0.join("telemetry-path")).unwrap();
    assert!(Path::new(&telemetry).starts_with(&fixture.0));
    let key = fixture.0.join("runtime/model/api-key");
    let original_key = fs::read(&key).unwrap();
    assert_eq!(
        fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    terminate(&mut child);
    for pid in pids {
        assert!(kill(Pid::from_raw(pid), None).is_err());
    }
    assert!(!Path::new(&telemetry).parent().unwrap().exists());
    let mut again = fixture.command(true).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    terminate(&mut again);
    assert_eq!(fs::read(key).unwrap(), original_key);
}

#[test]
fn only_the_website_exit_ends_the_container_and_with_its_own_status() {
    let fixture = Fixture::new();
    let mut child = fixture
        .command(true)
        .env("REVERIE_FIXTURE_FAIL", "website")
        .spawn()
        .unwrap();
    assert_eq!(wait(&mut child).code(), Some(42));
    for role in ["relay", "telemetry", "website"] {
        let path = fixture.0.join(format!("{role}.pid"));
        if let Ok(pid) = fs::read_to_string(path) {
            assert!(kill(Pid::from_raw(pid.parse().unwrap()), None).is_err());
        }
    }
}

#[test]
fn a_part_that_exits_at_once_is_started_again_and_the_website_keeps_running() {
    for role in ["relay", "telemetry"] {
        let fixture = Fixture::new();
        let mut child = fixture
            .command(true)
            .env("REVERIE_FIXTURE_FAIL", role)
            .spawn()
            .unwrap();
        let website = fixture.ready("website");
        until(Duration::from_secs(5), || {
            fixture.part(role)["state"] == "failing"
        });
        let failing = fixture.part(role);
        assert!(
            failing["reason"].as_str().unwrap().contains("42"),
            "{failing}"
        );
        assert_eq!(failing["failures"], 1);
        assert!(failing["nextTryAt"].as_u64().unwrap() > failing["since"].as_u64().unwrap());
        // The first wait is five seconds; the part is started again, and fails again.
        until(Duration::from_secs(9), || fixture.starts(role) == 2);
        until(Duration::from_secs(5), || {
            fixture.part(role)["failures"] == 2
        });
        assert!(child.try_wait().unwrap().is_none());
        assert_eq!(fixture.ready("website"), website);
        terminate(&mut child);
    }
}

#[test]
fn a_part_that_crashes_later_comes_back_and_shows_running() {
    let fixture = Fixture::new();
    let mut child = fixture
        .command(true)
        .env("REVERIE_FIXTURE_CRASH", "relay")
        .spawn()
        .unwrap();
    let website = fixture.ready("website");
    until(Duration::from_secs(5), || {
        fixture.part("relay")["state"] == "running"
    });
    until(Duration::from_secs(5), || {
        fixture.part("relay")["state"] == "failing"
    });
    assert!(
        fixture.part("relay")["reason"]
            .as_str()
            .unwrap()
            .contains("43")
    );
    until(Duration::from_secs(9), || {
        fixture.starts("relay") == 2 && fixture.part("relay")["state"] == "running"
    });
    assert_eq!(fixture.ready("website"), website);
    terminate(&mut child);
}

#[test]
fn telemetry_that_hangs_is_ended_and_started_again() {
    let fixture = Fixture::new();
    let mut child = fixture
        .command(false)
        .env("REVERIE_FIXTURE_HANG", "telemetry")
        .env("REVERIE_GPU_TELEMETRY_STALE_SECONDS", "1")
        .spawn()
        .unwrap();
    fixture.ready("website");
    let hung = fixture.ready("telemetry");
    until(Duration::from_secs(5), || {
        fixture.part("telemetry")["state"] == "failing"
    });
    let failing = fixture.part("telemetry");
    assert!(
        failing["reason"]
            .as_str()
            .unwrap()
            .contains("wrote nothing"),
        "{failing}"
    );
    assert!(kill(Pid::from_raw(hung), None).is_err());
    until(Duration::from_secs(9), || fixture.starts("telemetry") == 2);
    assert!(child.try_wait().unwrap().is_none());
    terminate(&mut child);
}

#[test]
fn telemetry_that_refreshes_its_file_is_left_running() {
    let fixture = Fixture::new();
    let mut child = fixture
        .command(false)
        .env("REVERIE_GPU_TELEMETRY_STALE_SECONDS", "1")
        .spawn()
        .unwrap();
    fixture.ready("website");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(fixture.part("telemetry")["state"], "running");
    assert_eq!(fixture.starts("telemetry"), 1);
    terminate(&mut child);
}

#[test]
fn model_disabled_needs_no_llama_binary_or_model_credentials() {
    let fixture = Fixture::new();
    let mut child = fixture.command(false).spawn().unwrap();
    fixture.ready("website");
    terminate(&mut child);
    assert!(!fixture.0.join("model.pid").exists());
    assert!(!fixture.0.join("relay.pid").exists());
    assert!(!fixture.0.join("runtime").exists());
}

#[test]
fn invalid_model_configuration_is_refused_before_any_child_starts() {
    for (variable, value) in [
        ("REVERIE_LOCAL_MODEL_ALIAS", "name\n[another]"),
        ("REVERIE_LOCAL_MODEL_CACHE_TYPE", "invalid"),
    ] {
        let fixture = Fixture::new();
        let result = fixture.command(true).env(variable, value).output().unwrap();
        assert!(!result.status.success());
        assert!(!fixture.0.join("website.pid").exists());
        assert!(!fixture.0.join("model.pid").exists());
        assert!(!fixture.0.join("runtime").exists());
    }
}

#[test]
fn a_request_waits_while_the_model_loads_and_then_gets_its_answer() {
    let fixture = Fixture::new();
    let mut child = fixture
        .command(true)
        .env("REVERIE_FIXTURE_MODEL_LOAD_MS", "700")
        .spawn()
        .unwrap();
    fixture.ready("website");
    let control = fs::read_to_string(fixture.0.join("control-path")).unwrap();
    let directory = Path::new(&control).parent().unwrap();
    assert_eq!(
        fs::metadata(directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(fixture.model_starts(), 0);
    let front = fixture.front();
    let waiting = std::thread::spawn(move || request(&front));
    until(Duration::from_secs(5), || {
        let status = fixture.control("status");
        status["state"] == "loading" && status["waiting"] == 1 && status["connections"] == 1
    });
    // The request is the demand: the runtime starts the server for it without the office.
    assert_eq!(fixture.control("status")["wanted"], false);
    let answer = waiting.join().unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("synthetic model reply"), "{answer}");
    assert_eq!(fixture.state(), "ready");
    assert_eq!(fixture.model_starts(), 1);
    terminate(&mut child);
}

#[test]
fn stop_is_refused_while_a_request_is_open_and_unloads_once_none_is() {
    let fixture = Fixture::new();
    let mut child = fixture.command(true).spawn().unwrap();
    fixture.ready("website");
    fixture.control("start");
    until(Duration::from_secs(5), || fixture.state() == "ready");
    let model = fixture.ready("model");
    let open = UnixStream::connect(fixture.front()).unwrap();
    until(Duration::from_secs(5), || {
        fixture.control("status")["connections"] == 1
    });
    let refused = fixture.control("stop");
    assert_eq!(refused["accepted"], false);
    assert_eq!(refused["state"], "ready");
    drop(open);
    until(Duration::from_secs(5), || {
        fixture.control("status")["connections"] == 0
    });
    let stopped = fixture.control("stop");
    assert_eq!(stopped["accepted"], true);
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["wanted"], false);
    assert!(kill(Pid::from_raw(model), None).is_err());
    // The container keeps running without its model server, and loads it again for a request.
    assert!(child.try_wait().unwrap().is_none());
    assert!(request(&fixture.front()).ends_with("synthetic model reply"));
    assert_eq!(fixture.model_starts(), 2);
    terminate(&mut child);
}

#[test]
fn a_model_server_that_exits_is_restarted_after_its_backoff_without_ending_the_container() {
    let fixture = Fixture::new();
    let mut child = fixture
        .command(true)
        .env("REVERIE_FIXTURE_FAIL", "model")
        .spawn()
        .unwrap();
    fixture.ready("website");
    fixture.control("start");
    until(Duration::from_secs(5), || fixture.model_starts() == 1);
    until(Duration::from_secs(5), || fixture.state() == "restarting");
    let status = fixture.control("status");
    assert_eq!(status["restarts"], 1);
    assert!(
        status["lastExit"].as_str().unwrap().contains("42"),
        "{status}"
    );
    assert!(status["nextStartAt"].as_u64().is_some());
    assert!(child.try_wait().unwrap().is_none());
    // The first wait is five seconds.
    until(Duration::from_secs(9), || fixture.state() == "ready");
    assert_eq!(fixture.model_starts(), 2);
    terminate(&mut child);
}

#[test]
fn an_unknown_control_command_changes_nothing() {
    let fixture = Fixture::new();
    let mut child = fixture.command(true).spawn().unwrap();
    fixture.ready("website");
    assert_eq!(fixture.control("load")["error"], "unknown command");
    assert_eq!(fixture.state(), "stopped");
    assert_eq!(fixture.model_starts(), 0);
    terminate(&mut child);
}
