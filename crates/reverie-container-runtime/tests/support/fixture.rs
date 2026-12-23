//! Isolated process fixture; never included in the default runtime package.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

mod bootstrap;
mod model;

fn main() -> ExitCode {
    if std::env::var_os("REVERIE_BOOT_FIXTURE").is_some() {
        return bootstrap::run();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .first()
        .is_some_and(|arg| arg.starts_with("--query-gpu="))
    {
        return gpu_provider(&args);
    }
    let role = if std::env::var_os("REVERIE_MODEL_PORT").is_some() {
        "relay"
    } else if args.first().is_some_and(|arg| arg == "--output") {
        "telemetry"
    } else if args.first().is_some_and(|arg| arg == "--model") {
        "model"
    } else {
        "website"
    };
    let state = PathBuf::from(std::env::var_os("REVERIE_FIXTURE_STATE").unwrap());
    if role == "model" {
        fs::write(state.join("model.args"), args.join("\n")).unwrap();
    }
    if role == "website" {
        fs::write(
            state.join("telemetry-path"),
            std::env::var("REVERIE_GPU_STATUS_FILE").unwrap(),
        )
        .unwrap();
        fs::write(
            state.join("runtime-path"),
            std::env::var("REVERIE_RUNTIME_STATUS_FILE").unwrap(),
        )
        .unwrap();
        if let Some(control) = std::env::var_os("REVERIE_MODEL_CONTROL_SOCKET") {
            fs::write(state.join("control-path"), control.into_encoded_bytes()).unwrap();
        }
        if let Some(shared) = std::env::var_os("REVERIE_MODEL_SHARED_DIR") {
            fs::write(state.join("shared-path"), shared.into_encoded_bytes()).unwrap();
        }
    }
    // A sibling may fail and trigger shutdown at any instruction. Publish the
    // complete observation only after its companion records are ready.
    let temporary = state.join(format!("{role}.pid.tmp"));
    fs::write(&temporary, std::process::id().to_string()).unwrap();
    fs::rename(temporary, state.join(format!("{role}.pid"))).unwrap();
    if role == "model" {
        return model::run(&args, &state);
    }
    let mut starts = OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join(format!("{role}.starts")))
        .unwrap();
    writeln!(starts, "{}", std::process::id()).unwrap();
    if selected("REVERIE_FIXTURE_FAIL", role) {
        return ExitCode::from(42);
    }
    // Crashes once, a moment after it started, and runs normally from its next start.
    let crashed = state.join(format!("{role}.crashed"));
    if selected("REVERIE_FIXTURE_CRASH", role) && !crashed.exists() {
        fs::write(crashed, "").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        return ExitCode::from(43);
    }
    let output = (role == "telemetry" && !selected("REVERIE_FIXTURE_HANG", role))
        .then(|| PathBuf::from(&args[1]));
    loop {
        if let Some(output) = &output {
            telemetry(output);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The named stand-in is the one this variable selects.
fn selected(variable: &str, role: &str) -> bool {
    std::env::var(variable).is_ok_and(|value| value == role)
}

/// What the GPU publisher writes when the driver gives no reading.
fn telemetry(output: &Path) {
    let temporary = output.with_extension("fixture");
    fs::write(
        &temporary,
        r#"{"updatedAt":1,"gpus":[],"unavailable":"synthetic driver is absent"}"#,
    )
    .unwrap();
    fs::rename(temporary, output).unwrap();
}

fn gpu_provider(args: &[String]) -> ExitCode {
    use std::io::Write;
    assert_eq!(
        args,
        [
            "--query-gpu=name,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ]
    );
    // The publisher keeps the discovered alias in argv[0]. Each alias owns its
    // inputs while all tests execute the same already-built fixture binary.
    let program = PathBuf::from(std::env::args_os().next().unwrap());
    if program.with_extension("hang").exists() {
        std::thread::sleep(Duration::from_secs(30));
    }
    if program.with_extension("fail").exists() {
        return ExitCode::from(9);
    }
    let csv = fs::read(program.with_extension("csv")).unwrap();
    std::io::stdout().write_all(&csv).unwrap();
    ExitCode::SUCCESS
}
