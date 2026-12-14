//! The service supplies these installed paths; public protocol frames cannot
//! choose a command, environment overlay or executable path.
use clap::Parser;
use std::{ffi::OsString, net::SocketAddr, path::PathBuf};

#[derive(Parser)]
#[command(
    version,
    about = "Own Reverie's network listeners and browser sessions",
    long_about = "Own Reverie's network listeners and browser sessions. With --office-listen, serve the standalone Office sign-in and identity API on a Linux loopback address. Use --data-dir to select the installed data directory.\n\nWith --node and --entrypoint, supervise the installed TypeScript service. The child receives the private stream channel on fd 3, the browser-session channel on fd 4 and its original arguments after --. The outer service manager owns restart and deployment.\n\nSupply paired --tls-cert and --tls-key paths to bind HTTPS. The front refuses a TLS bind if either file is missing or invalid. The front requires Unix.",
    after_help = "Service invocation:\n  reverie-front --node /installed/bin/node --entrypoint /installed/reverie/cli.js -- web --port 3000\n\nExit status follows the child (128 + signal when signalled); 70 reports a front failure. Diagnostics go to stderr. This is an installed service entrypoint, not an owner configuration or deployment command."
)]
struct Arguments {
    /// Node executable selected by the installing service
    #[arg(long, value_name = "PATH", required_unless_present = "office_listen")]
    node: Option<PathBuf>,
    /// Installed JavaScript entrypoint for the TypeScript service
    #[arg(long, value_name = "PATH", required_unless_present = "office_listen")]
    entrypoint: Option<PathBuf>,
    /// Serve native Office sign-in, identity, roster and channel listing on loopback
    #[arg(long, value_name = "ADDRESS:PORT", requires = "data_dir", conflicts_with_all = ["node", "entrypoint", "arguments"])]
    office_listen: Option<SocketAddr>,
    /// Absolute Office data directory selected by the installing service
    #[arg(long, value_name = "PATH")]
    data_dir: Option<PathBuf>,
    /// Certificate PEM selected by the installing service; loaded per TLS bind
    #[arg(long, value_name = "PATH", requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    /// Unencrypted private-key PEM selected by the installing service
    #[arg(long, value_name = "PATH", requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    /// Original child arguments, preserved as operating-system strings
    #[arg(last = true, allow_hyphen_values = true, value_name = "TS_ARGUMENT")]
    arguments: Vec<OsString>,
}
#[cfg(unix)]
fn main() {
    let mut arguments = Arguments::parse();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = reverie_diagnostics::stderr(format!("reverie-front: {error}\n").as_bytes());
            std::process::exit(70);
        }
    };
    let tls = match (arguments.tls_cert.take(), arguments.tls_key.take()) {
        (Some(cert), Some(key)) => match reverie_front::tls::TlsFiles::new(cert, key) {
            Ok(files) => Some(files),
            Err(error) => {
                let _ = reverie_diagnostics::stderr(format!("reverie-front: {error}\n").as_bytes());
                finish_runtime(runtime, 70);
            }
        },
        _ => None,
    };
    let result = runtime.block_on(run(arguments, tls));
    let code = match result {
        Ok(code) => code,
        Err(error) => {
            let _ = reverie_diagnostics::stderr(format!("reverie-front: {error}\n").as_bytes());
            70
        }
    };
    finish_runtime(runtime, code);
}

#[cfg(unix)]
async fn run(
    arguments: Arguments,
    tls: Option<reverie_front::tls::TlsFiles>,
) -> std::io::Result<i32> {
    if let Some(address) = arguments.office_listen {
        #[cfg(target_os = "linux")]
        return reverie_front::office_http::run(
            address,
            arguments.data_dir.expect("required by Clap"),
            tls,
        )
        .await;
        #[cfg(not(target_os = "linux"))]
        return Err(std::io::Error::other(format!(
            "Native Office HTTP at {address} requires Linux"
        )));
    }
    reverie_front::supervisor::run_installed(
        reverie_front::process::InstalledChild {
            node: arguments.node.expect("required by Clap"),
            entrypoint: arguments.entrypoint.expect("required by Clap"),
            arguments: arguments.arguments,
        },
        tls,
        arguments.data_dir,
    )
    .await
}
#[cfg(unix)]
fn finish_runtime(runtime: tokio::runtime::Runtime, code: i32) -> ! {
    // Aborting an async hostname bind does not cancel libc getaddrinfo in a
    // Tokio blocking worker. Do not wait for that worker in Runtime::drop:
    // the service process is exiting, which ends its threads. This makes no
    // claim that the resolver completed or that an external lookup was undone.
    runtime.shutdown_background();
    std::process::exit(code);
}
#[cfg(not(unix))]
fn main() {
    let _ = Arguments::parse();
    let _ = reverie_diagnostics::stderr(
        b"reverie-front: this build requires the Unix channel/process adapter\n",
    );
    std::process::exit(78);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    #[test]
    fn tls_bootstrap_requires_a_pair_and_preserves_child_arguments() {
        let base = ["reverie-front", "--node", "/node", "--entrypoint", "/entry"];
        assert!(
            Arguments::try_parse_from(base.iter().copied().chain(["--tls-cert", "/cert"])).is_err()
        );
        assert!(
            Arguments::try_parse_from(base.iter().copied().chain(["--tls-key", "/key"])).is_err()
        );
        let parsed = Arguments::try_parse_from(base.iter().copied().chain([
            "--tls-cert",
            "/cert",
            "--tls-key",
            "/key",
            "--",
            "web",
            "--port",
            "3000",
        ]))
        .unwrap();
        assert_eq!(parsed.tls_cert, Some(PathBuf::from("/cert")));
        assert_eq!(parsed.tls_key, Some(PathBuf::from("/key")));
        assert_eq!(
            parsed.arguments,
            vec![
                OsString::from("web"),
                OsString::from("--port"),
                OsString::from("3000")
            ]
        );
    }
    #[test]
    fn process_exit_does_not_wait_for_a_blocked_resolver_worker() {
        if std::env::var_os("REVERIE_TEST_BLOCKED_RESOLVER_WORKER").is_some() {
            blocked_worker_child();
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::process_exit_does_not_wait_for_a_blocked_resolver_worker",
            ])
            .env("REVERIE_TEST_BLOCKED_RESOLVER_WORKER", "child")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("runtime shutdown waited for blocked resolver worker");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn blocked_worker_child() -> ! {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (started, wait) = std::sync::mpsc::sync_channel(0);
        runtime.spawn_blocking(move || {
            started.send(()).unwrap();
            loop {
                std::thread::park();
            }
        });
        wait.recv().unwrap();
        finish_runtime(runtime, 0);
    }
}
