use super::Command;
use crate::boxed_provider::{Hooks, Pane};
use reverie_core::provider_hooks::Generation;
use serde_json::{Value, json};

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const OPERATION: &str = "11111111-2222-4333-8444-555555555555";
const PROGRAM: &str = "/opt/reverie-worker-tools/reverie-docker-resources";

fn container() -> String {
    "c".repeat(64)
}

pub(in crate::docker_viewer) fn row(plan: Option<Value>) -> Value {
    let mut continuation = json!({
        "operationId": OPERATION,
        "apiUrl": "https://office.invalid:8443",
        "employeeId": "worker",
    });
    if let Some(plan) = plan {
        continuation["planReplacement"] = plan;
    }
    json!({
        "sessionId": SESSION,
        "muxName": "reverie-worker",
        "pid": 4242,
        "docker": {
            "engine": "docker",
            "owned": false,
            "daemonHost": "unix:///run/reverie-engine/docker.sock",
            "containerName": container(),
            "containerWorkdir": "/home/agent/work",
            "continuation": continuation,
        },
    })
}

pub(in crate::docker_viewer) fn identity(plan: bool) -> String {
    if plan {
        format!(
            "/home/agent/.reverie/plan-moves/{OPERATION}/generation-{}/worker-identity-{}",
            "d".repeat(64),
            container()
        )
    } else {
        "/home/agent/.reverie/docker-worker-identity".to_owned()
    }
}

pub(in crate::docker_viewer) fn argv(identity: &str, inner: &[&str]) -> Vec<String> {
    let mut argv: Vec<String> = [
        "/bin/docker",
        "--host",
        "unix:///run/reverie-engine/docker.sock",
        "exec",
        "-it",
        "--workdir",
        "/home/agent/work",
        "--env",
        "TERM=xterm-256color",
    ]
    .map(str::to_owned)
    .to_vec();
    for flag in [
        format!("REVERIE_SESSION_ID={SESSION}"),
        "REVERIE_MUX=1".to_owned(),
        format!("REVERIE_DOCKER_OPERATION_ID={OPERATION}"),
        format!("REVERIE_WORKER_IDENTITY_FILE={identity}"),
        "REVERIE_CLI=/opt/reverie-worker-client/bin/reverie".to_owned(),
        "REVERIE_API_URL=https://office.invalid:8443".to_owned(),
    ] {
        argv.extend(["--env".to_owned(), flag]);
    }
    argv.push(container());
    argv.extend(inner.iter().map(|value| (*value).to_owned()));
    argv
}

fn native(namespace: Option<&str>, tail: [&str; 5]) -> Vec<String> {
    let mut inner = vec![PROGRAM, "provider-view"];
    inner.extend(namespace);
    inner.extend(["attach", SESSION, OPERATION]);
    inner.extend(tail);
    inner.into_iter().map(str::to_owned).collect()
}

fn confirm(argv: Vec<String>, row: &Value) -> Option<Command> {
    Command::confirm(argv, "exec docker".to_owned(), &row.to_string(), None)
}

const READY: [&str; 5] = ["none", "%3", "4242", "987654", ""];

#[test]
fn accepts_the_exact_native_viewer_and_paid_shell() {
    let inner = native(None, READY);
    let inner: Vec<&str> = inner.iter().map(String::as_str).collect();
    let command = confirm(argv(&identity(false), &inner), &row(None)).unwrap();
    assert_eq!(command.argv().last().unwrap(), "");
    assert_eq!(command.shell(), "exec docker");
    assert!(
        confirm(
            argv(&identity(false), &["sh", "-lc", "exec claude"]),
            &row(None)
        )
        .is_some()
    );
    assert!(confirm(argv(&identity(false), &["sh", "-lc", ""]), &row(None)).is_none());
    let hooked = native(None, ["generation", "%3", "4242", "987654", "gen.1:a-b"]);
    let hooked: Vec<&str> = hooked.iter().map(String::as_str).collect();
    assert!(confirm(argv(&identity(false), &hooked), &row(None)).is_some());
}

#[test]
fn plan_viewers_name_their_generation_identity_in_either_namespace() {
    let plan = json!({"provider": "anthropic", "projectionDigest": "d".repeat(64)});
    let inner = native(None, READY);
    let inner: Vec<&str> = inner.iter().map(String::as_str).collect();
    assert!(confirm(argv(&identity(true), &inner), &row(Some(plan.clone()))).is_some());
    assert!(confirm(argv(&identity(false), &inner), &row(Some(plan))).is_none());
    // The session runtime namespace selects the probe socket, not the identity path.
    let session = json!({
        "provider": "openai", "projectionDigest": "d".repeat(64), "runtimeNamespace": "session-v1"
    });
    let scoped = native(Some("--runtime-namespace=session-v1"), READY);
    let scoped: Vec<&str> = scoped.iter().map(String::as_str).collect();
    assert!(confirm(argv(&identity(true), &scoped), &row(Some(session.clone()))).is_some());
    assert!(confirm(argv(&identity(true), &inner), &row(Some(session))).is_none());
}

#[test]
fn refuses_widened_placement_and_environment() {
    let inner = native(None, READY);
    let inner: Vec<&str> = inner.iter().map(String::as_str).collect();
    let good = argv(&identity(false), &inner);
    for (pointer, value) in [
        ("/docker/owned", json!(true)),
        ("/docker/engine", json!("podman")),
        ("/docker/daemonHost", json!("unix:///var/run/docker.sock")),
        ("/docker/containerName", json!("C".repeat(64))),
        ("/docker/context", Value::Null),
        ("/docker/extraExecArgs", json!([])),
        ("/remote", json!({"host": "elsewhere"})),
        ("/discovered", json!(true)),
        ("/docker/continuation", Value::Null),
    ] {
        let mut changed = row(None);
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let target = if parent.is_empty() {
            &mut changed
        } else {
            changed.pointer_mut(parent).unwrap()
        };
        target[key] = value;
        assert!(confirm(good.clone(), &changed).is_none(), "{pointer}");
    }
    let mut duplicated = good.clone();
    duplicated.splice(7..7, ["--env".to_owned(), "REVERIE_MUX=1".to_owned()]);
    assert!(confirm(duplicated, &row(None)).is_none());
    let mut bare = good.clone();
    bare.splice(7..7, ["--env".to_owned(), "REVERIE_MUX".to_owned()]);
    assert!(confirm(bare, &row(None)).is_none());
    let mut invalid = good.clone();
    invalid.splice(7..7, ["--env".to_owned(), "1BAD=x".to_owned()]);
    assert!(confirm(invalid, &row(None)).is_none());
    let missing: Vec<String> = good
        .iter()
        .filter(|value| !value.starts_with("REVERIE_CLI="))
        .cloned()
        .collect();
    assert!(confirm(missing, &row(None)).is_none());
    let mut nul = good;
    nul.push("\0".to_owned());
    assert!(confirm(nul, &row(None)).is_none());
}

#[test]
fn refuses_inexact_viewer_tails_and_unproved_legacy_probes() {
    for tail in [
        ["other", "%3", "4242", "987654", ""],
        ["none", "3", "4242", "987654", ""],
        ["none", "%3", "1", "987654", ""],
        ["none", "%3", "2147483648", "987654", ""],
        ["none", "%3", "04242", "987654", ""],
        ["none", "%3", "4242", "0", ""],
        ["none", "%3", "4242", "18446744073709551616", ""],
        ["none", "%3", "4242", "987654", "unexpected"],
        ["generation", "%3", "4242", "987654", ""],
        ["generation", "%3", "4242", "987654", "a/b"],
    ] {
        let inner = native(None, tail);
        let inner: Vec<&str> = inner.iter().map(String::as_str).collect();
        assert!(
            confirm(argv(&identity(false), &inner), &row(None)).is_none(),
            "{tail:?}"
        );
    }
    let legacy = [
        "/opt/reverie-worker-client/bin/node",
        "-e",
        "program",
        "--",
        "attach",
        SESSION,
        OPERATION,
    ];
    let mut inner = legacy.to_vec();
    inner.extend(READY);
    let command = argv(&identity(false), &inner);
    assert!(confirm(command.clone(), &row(None)).is_none());
    let prefix: Vec<String> = legacy.map(str::to_owned).to_vec();
    let shell = "exec docker".to_owned();
    assert!(Command::confirm(command, shell, &row(None).to_string(), Some(&prefix)).is_some());
}

fn imaged(plan: Option<Value>) -> Value {
    let mut saved = row(plan);
    saved["docker"]["image"] = json!(format!("sha256:{}", "a".repeat(64)));
    saved
}

fn observed(hooks: Hooks) -> Pane {
    Pane {
        id: "%3".to_owned(),
        pid: 4242,
        start_ticks: "987654".to_owned(),
        hooks,
    }
}

#[test]
fn issues_the_attach_vector_it_would_confirm() {
    let saved = imaged(None).to_string();
    let issued = Command::attach(&saved, &observed(Hooks::None)).unwrap();
    let argv = issued.argv();
    assert_eq!(argv[argv.len() - 10..], native(None, READY));
    assert_eq!(argv[..7], self::argv("", &[])[..7]);
    for flag in [
        format!("REVERIE_WORKER_IDENTITY_FILE={}", identity(false)),
        "TERM=xterm-256color".to_owned(),
        "TMUX=".to_owned(),
        "BASH_ENV=".to_owned(),
    ] {
        assert_eq!(argv.iter().filter(|value| **value == flag).count(), 1);
    }
    let (check, exec) = issued.shell().split_once(" && exec ").unwrap();
    assert_eq!(
        check,
        format!(
            "'/bin/docker' '--host' 'unix:///run/reverie-engine/docker.sock' 'inspect' '-f' \
             '{{{{.Image}}}} {{{{.State.Running}}}} {{{{.Id}}}}' '{0}' | grep -Fx 'sha256:{1} true {0}'",
            container(),
            "a".repeat(64)
        )
    );
    let words: Vec<String> = argv.iter().map(|word| format!("'{word}'")).collect();
    assert_eq!(exec, words.join(" "));
    assert_eq!(
        Command::confirm(argv.to_vec(), issued.shell().to_owned(), &saved, None),
        Some(issued)
    );
}

#[test]
fn attaches_with_the_observed_hooks_and_the_plan_generation_identity() {
    let generation = Generation::parse("gen.1:a-b".to_owned()).unwrap();
    let hooked = Command::attach(
        &imaged(None).to_string(),
        &observed(Hooks::Generation(generation)),
    )
    .unwrap();
    let tail = ["generation", "%3", "4242", "987654", "gen.1:a-b"];
    assert_eq!(
        hooked.argv()[hooked.argv().len() - 10..],
        native(None, tail)
    );
    let plan = json!({
        "provider": "openai", "projectionDigest": "d".repeat(64), "runtimeNamespace": "session-v1"
    });
    let moved = Command::attach(&imaged(Some(plan)).to_string(), &observed(Hooks::None)).unwrap();
    let scoped = native(Some("--runtime-namespace=session-v1"), READY);
    assert_eq!(moved.argv()[moved.argv().len() - 11..], scoped);
    let identity = format!("REVERIE_WORKER_IDENTITY_FILE={}", identity(true));
    assert!(moved.argv().contains(&identity));
}

#[test]
fn issues_nothing_for_an_inexact_placement_or_pane() {
    let good = imaged(None);
    let pane = observed(Hooks::None);
    assert!(Command::attach(&row(None).to_string(), &pane).is_none());
    for (pointer, value) in [
        ("/docker/image", json!("reverie-worker:latest")),
        ("/docker/image", json!(format!("sha256:{}", "A".repeat(64)))),
        ("/docker/owned", json!(true)),
        ("/docker/extraExecArgs", json!([])),
        (
            "/docker/continuation/planReplacement",
            json!({
                "provider": "openai", "projectionDigest": "d".repeat(64), "runtimeNamespace": "v2"
            }),
        ),
        ("/remote", json!({"host": "elsewhere"})),
        ("/sessionId", json!("not a session")),
    ] {
        let mut saved = good.clone();
        match pointer.rsplit_once('/').unwrap() {
            (parent, key) if saved.pointer(pointer).is_none() => {
                saved.pointer_mut(parent).unwrap()[key] = value;
            }
            _ => *saved.pointer_mut(pointer).unwrap() = value,
        }
        assert!(
            Command::attach(&saved.to_string(), &pane).is_none(),
            "{pointer}"
        );
    }
    for (id, pid, ticks) in [
        ("3", 4242, "987654"),
        ("%3", 1, "987654"),
        ("%3", 4242, "0"),
    ] {
        let pane = Pane {
            id: id.to_owned(),
            pid,
            start_ticks: ticks.to_owned(),
            hooks: Hooks::None,
        };
        assert!(
            Command::attach(&good.to_string(), &pane).is_none(),
            "{id} {pid} {ticks}"
        );
    }
}
