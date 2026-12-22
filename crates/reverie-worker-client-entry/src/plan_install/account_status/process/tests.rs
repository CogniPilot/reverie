use super::*;
use std::io::Write;
use zeroize::Zeroizing;

fn status(stdout: &[u8], stderr: &[u8]) -> Output {
    Output {
        stdout: Zeroizing::new(stdout.to_vec()),
        stderr: Zeroizing::new(stderr.to_vec()),
    }
}

#[test]
fn accepts_only_the_stock_provider_sign_in_shapes() {
    let claude = br#"{"loggedIn":true,"authMethod":"oauth_token","apiProvider":"firstParty","email":"synthetic@example.invalid"}"#;
    assert!(is_authenticated(Provider::Anthropic, &status(claude, b"")));
    let wrong_provider = br#"{"loggedIn":true,"authMethod":"oauth_token","apiProvider":"bedrock"}"#;
    assert!(!is_authenticated(
        Provider::Anthropic,
        &status(wrong_provider, b"")
    ));
    assert!(!is_authenticated(
        Provider::Anthropic,
        &status(b"not JSON", b"Logged in")
    ));
    assert!(is_authenticated(
        Provider::Openai,
        &status(b"", b"WARNING: no aliases\nLogged in using ChatGPT\n")
    ));
    assert!(is_authenticated(
        Provider::Openai,
        &status(b"LOGGED IN\n", b"")
    ));
    assert!(!is_authenticated(
        Provider::Openai,
        &status(b"Not logged in\nLogged into another provider", b"")
    ));
}

#[test]
fn fixed_commands_do_not_inherit_provider_endpoint_or_loader_overrides() {
    let scratch = Path::new("/tmp/private-probe");
    let path = OsStr::new("/provider/bin");
    let cmd = command(Provider::Anthropic, scratch, path);
    assert_eq!(cmd.as_std().get_program(), "claude");
    assert_eq!(
        cmd.as_std().get_args().collect::<Vec<_>>(),
        ["auth", "status", "--json"]
    );
    assert_eq!(cmd.as_std().get_current_dir(), Some(scratch));
    let env = cmd
        .as_std()
        .get_envs()
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(env.len(), 5);
    assert_eq!(
        env[OsStr::new("CLAUDE_CONFIG_DIR")],
        Some(scratch.as_os_str())
    );
    assert_eq!(env[OsStr::new("PATH")], Some(path));
}

#[test]
fn fake_status_process() {
    match std::env::var("REVERIE_TEST_ACCOUNT_CHILD").as_deref() {
        Ok("stderr") => eprintln!("Warning\nLogged in using synthetic account"),
        Ok("overflow") => std::io::stderr().write_all(&vec![b'x'; CAP + 1]).unwrap(),
        Ok("timeout") => std::thread::sleep(Duration::from_secs(20)),
        _ => (),
    }
}

async fn run_child(mode: &str, budget: Duration) -> Result<Output> {
    let mut command = Command::new(std::env::current_exe().unwrap());
    let (_, tests) = module_path!().split_once("::").unwrap();
    let entry = format!("{tests}::fake_status_process");
    command
        .env("REVERIE_TEST_ACCOUNT_CHILD", mode)
        .args(["--nocapture", "--exact", &entry]);
    bounded_process::capture(command, budget, CAP).await
}

#[tokio::test]
async fn actual_process_preserves_stderr_and_refuses_overflow_and_timeout() {
    let output = run_child("stderr", Duration::from_secs(4)).await.unwrap();
    assert!(is_authenticated(Provider::Openai, &output));
    let overflow = run_child("overflow", Duration::from_secs(4))
        .await
        .err()
        .unwrap();
    assert!(overflow.to_string().contains("worker-process-output-limit"));
    let expired = run_child("timeout", Duration::from_millis(100))
        .await
        .err()
        .unwrap();
    assert!(expired.to_string().contains("worker-process-deadline"));
}
