//! The exact command vector an Office-issued Docker viewer pane may run.
//! Confirming one grants no pane, input or launch authority by itself.
use crate::boxed_provider::{
    ENVIRONMENT, HookMode, Hooks, Namespace, PROGRAM, Pane, Probe, ProbeMode,
};
use crate::plan_install_receipt::placement;
use reverie_core::ids::{NativeOperationId, ProfileSessionId};
use serde::Deserialize;
use serde_json::{Map, Value, json};

const MAX_ARGUMENTS: usize = 2048;
const MAX_BYTES: usize = 262_144;
const MAX_ROW: usize = 64 * 1024;
const MAX_PID: u64 = 2_147_483_647;
const DAEMON: &str = "unix:///run/reverie-engine/docker.sock";
const DEFAULT_IDENTITY: &str = "/home/agent/.reverie/docker-worker-identity";
const CLIENT: &str = "/opt/reverie-worker-client/bin/reverie";
/// Placement keys that must be absent: each would widen what the viewer runs.
const FORBIDDEN: [&str; 4] = ["context", "extraExecArgs", "extraCreateArgs", "commands"];
/// What the attached client needs from its own terminal.
const TERMINAL: [&str; 3] = [
    "TERM=xterm-256color",
    "COLORTERM=truecolor",
    "LC_ALL=C.UTF-8",
];
/// No startup file of the laptop shell may run under the probe.
const UNSET_STARTUP: [&str; 2] = ["ENV=", "BASH_ENV="];
const INSPECTED: &str = "{{.Image}} {{.State.Running}} {{.Id}}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    argv: Vec<String>,
    shell: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    session_id: String,
    #[serde(default)]
    remote: Value,
    #[serde(default)]
    discovered: Value,
    docker: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Principal {
    operation_id: String,
    api_url: String,
    plan_replacement: Option<Replacement>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Replacement {
    provider: Value,
    projection_digest: Value,
    runtime_namespace: Option<String>,
}

struct Scope<'a> {
    session: &'a str,
    principal: Principal,
    namespace: Namespace,
    container: &'a str,
    prefix: [&'a str; 7],
}

impl Command {
    /// Confirms `argv` against the saved row's Docker continuation placement.
    /// `legacy` is the attach prefix of a pre-native image's Node probe, used
    /// only when the vector does not run the native probe.
    pub fn confirm(
        argv: Vec<String>,
        shell: String,
        row: &str,
        legacy: Option<&[String]>,
    ) -> Option<Self> {
        if !bounded(&argv, &shell) || row.len() > MAX_ROW {
            return None;
        }
        let row: Row = serde_json::from_str(row).ok()?;
        let scope = Scope::read(&row)?;
        if argv.get(..7)? != scope.prefix {
            return None;
        }
        let at = scope.environment(&argv)?;
        if argv.get(at)? != scope.container {
            return None;
        }
        scope.inner(&argv[at + 1..], legacy)?;
        Some(Self { argv, shell })
    }

    /// The vector this Office issues to attach its viewer to the provider
    /// pane it observed. It names an existing pane and starts no provider.
    pub fn attach(row: &str, pane: &Pane) -> Option<Self> {
        if row.len() > MAX_ROW {
            return None;
        }
        let saved: Row = serde_json::from_str(row).ok()?;
        let scope = Scope::read(&saved)?;
        let image = saved
            .docker
            .get("image")
            .and_then(Value::as_str)
            .filter(|image| image.strip_prefix("sha256:").is_some_and(digest))?;
        let identity = scope.identity_file()?;
        let mut argv: Vec<String> = scope.prefix.map(str::to_owned).to_vec();
        let required = scope
            .required(&identity)
            .map(|(name, value)| format!("{name}={value}"));
        let fixed = TERMINAL.iter().chain(ENVIRONMENT).chain(&UNSET_STARTUP);
        for flag in required
            .into_iter()
            .chain(fixed.map(|flag| (*flag).to_owned()))
        {
            argv.extend(["--env".to_owned(), flag]);
        }
        argv.push(scope.container.to_owned());
        argv.extend(scope.attach_arguments(pane)?);
        let running = format!("{image} true {}", scope.container);
        let inspect = [
            &scope.prefix[..3],
            &["inspect", "-f", INSPECTED, scope.container][..],
        ]
        .concat();
        let shell = format!(
            "{} | grep -Fx {} && exec {}",
            quoted(inspect),
            quote(&running),
            quoted(argv.iter().map(String::as_str))
        );
        Self::confirm(argv, shell, row, None)
    }

    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    pub fn shell(&self) -> &str {
        &self.shell
    }
}

fn bounded(argv: &[String], shell: &str) -> bool {
    let joined = argv.iter().map(String::len).sum::<usize>() + argv.len().saturating_sub(1);
    argv.len() <= MAX_ARGUMENTS
        && !argv.iter().any(|value| value.contains('\0'))
        && !shell.is_empty()
        && !shell.contains('\0')
        && shell.len() <= MAX_BYTES
        && joined <= MAX_BYTES
}

impl<'a> Scope<'a> {
    fn read(row: &'a Row) -> Option<Self> {
        let docker = &row.docker;
        let text = |key: &str| docker.get(key).and_then(Value::as_str);
        if truthy(&row.remote)
            || truthy(&row.discovered)
            || docker.get("owned") != Some(&Value::Bool(false))
            || text("engine") != Some("docker")
            || text("daemonHost") != Some(DAEMON)
            || FORBIDDEN.iter().any(|key| docker.contains_key(*key))
        {
            return None;
        }
        let container = text("containerName").filter(|name| digest(name))?;
        let continuation = docker.get("continuation").filter(|value| truthy(value))?;
        let principal = Principal::deserialize(continuation).ok()?;
        // An unknown runtime namespace refuses the paid shell as well.
        let namespace = Namespace::parse(
            principal
                .plan_replacement
                .as_ref()
                .and_then(|plan| plan.runtime_namespace.as_deref()),
        )
        .ok()?;
        Some(Self {
            session: &row.session_id,
            principal,
            namespace,
            container,
            prefix: [
                "/bin/docker",
                "--host",
                DAEMON,
                "exec",
                "-it",
                "--workdir",
                text("containerWorkdir")?,
            ],
        })
    }

    fn identity_file(&self) -> Option<String> {
        let Some(plan) = &self.principal.plan_replacement else {
            return Some(DEFAULT_IDENTITY.to_owned());
        };
        // Only the generation's own selection names its directory; the
        // runtime namespace selects the provider socket, never the path.
        let selection = json!({
            "operationId": self.principal.operation_id,
            "projectionDigest": plan.projection_digest,
            "provider": plan.provider,
            "containerId": self.container,
        });
        placement::generation_paths(&selection.to_string())
            .map(|paths| paths.identity_file().to_owned())
    }

    /// Returns the index just past the `--env` pairs once every required
    /// variable appeared exactly once with its exact value.
    fn environment(&self, argv: &[String]) -> Option<usize> {
        let identity = self.identity_file()?;
        let required = self.required(&identity);
        let mut seen = [false; 6];
        let mut at = 7;
        while argv.get(at).map(String::as_str) == Some("--env") {
            let flag = argv.get(at + 1).map_or("", String::as_str);
            if !environment_flag(flag) {
                return None;
            }
            let (key, value) = flag
                .split_once('=')
                .map_or((flag, None), |(key, value)| (key, Some(value)));
            let index = required.iter().position(|(name, _)| *name == key);
            if let Some(index) = index
                && (seen[index] || value != Some(required[index].1))
            {
                return None;
            }
            if let Some(index) = index {
                seen[index] = true;
            }
            at += 2;
        }
        seen.iter().all(|seen| *seen).then_some(at)
    }

    fn inner(&self, inner: &[String], legacy: Option<&[String]>) -> Option<()> {
        if matches!(inner, [sh, lc, script] if sh == "sh" && lc == "-lc" && !script.is_empty()) {
            return Some(());
        }
        let native;
        let prefix: &[String] = if inner.first().map(String::as_str) == Some(PROGRAM) {
            native = self.native_prefix()?;
            &native
        } else {
            legacy?
        };
        let tail = inner.strip_prefix(prefix)?;
        viewer_tail(tail).then_some(())
    }

    fn native_prefix(&self) -> Option<Vec<String>> {
        let probe = self.probe(HookMode::None)?;
        let mut args = probe.arguments(ProbeMode::Attach);
        args.pop();
        Some(args.into_iter().map(str::to_owned).collect())
    }

    fn probe(&self, hooks: HookMode) -> Option<Probe> {
        Some(Probe {
            session: ProfileSessionId::parse(self.session).ok()?,
            operation: NativeOperationId::parse(&self.principal.operation_id).ok()?,
            hooks,
            namespace: self.namespace,
        })
    }

    /// The variables every viewer carries exactly once, with these values.
    fn required<'b>(&'b self, identity: &'b str) -> [(&'static str, &'b str); 6] {
        [
            ("REVERIE_SESSION_ID", self.session),
            ("REVERIE_MUX", "1"),
            (
                "REVERIE_DOCKER_OPERATION_ID",
                self.principal.operation_id.as_str(),
            ),
            ("REVERIE_WORKER_IDENTITY_FILE", identity),
            ("REVERIE_CLI", CLIENT),
            ("REVERIE_API_URL", self.principal.api_url.as_str()),
        ]
    }

    /// The native probe and the observed pane it attaches to.
    fn attach_arguments(&self, pane: &Pane) -> Option<Vec<String>> {
        let (hooks, generation) = match &pane.hooks {
            Hooks::None => (HookMode::None, ""),
            Hooks::Generation(generation) => (HookMode::Generation, generation.as_str()),
        };
        let probe = self.probe(hooks)?;
        let mut args: Vec<String> = probe
            .arguments(ProbeMode::Attach)
            .into_iter()
            .map(str::to_owned)
            .collect();
        args.extend([
            pane.id.clone(),
            pane.pid.to_string(),
            pane.start_ticks.clone(),
            generation.to_owned(),
        ]);
        Some(args)
    }
}

/// One POSIX shell word that reads back as exactly `value`.
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn quoted<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    words.into_iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// `[hooks, pane, process, start ticks, hook generation]` after the probe.
fn viewer_tail(tail: &[String]) -> bool {
    let [hooks, pane, process, start, generation] = tail else {
        return false;
    };
    let generation_ok = match hooks.as_str() {
        "none" => generation.is_empty(),
        "generation" => {
            (1..=256).contains(&generation.len())
                && generation
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
        }
        _ => false,
    };
    generation_ok
        && pane.strip_prefix('%').is_some_and(|id| {
            (1..=10).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit())
        })
        && process.len() <= 10
        && super::decimal(process).is_some_and(|pid| (2..=MAX_PID).contains(&pid))
        && start.len() <= 20
        && super::decimal(start).is_some_and(|ticks| ticks > 0)
}

fn environment_flag(flag: &str) -> bool {
    let key = flag.split_once('=').map_or(flag, |(key, _)| key);
    let mut bytes = key.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// JavaScript truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(test)]
pub(super) mod tests;
