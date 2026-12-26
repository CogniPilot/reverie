//! The Docker viewer proof as the owner holds it: evidence it reads itself, bound to one
//! registration and the row's placement, and the census of the console's own client.
use super::*;
use reverie_contracts::terminal_lane_v1::{Text, Viewer};
use serde_json::{Value as Json, json};

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const OPERATION: &str = "11111111-2222-4333-8444-555555555555";
const PANE: u32 = 61;
const SERVER: u32 = 60;
const SOCKET: &str = "/run/user/1000/tmux-1000/office";
const STAMP: &str = "2:51:0:1000:1000:49536:60:40";
const SHELL: &str = "exec docker";
const CLIENT: u32 = 5000;
const TTY: &str = "/dev/pts/3";
const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn container() -> String {
    "c".repeat(64)
}

fn registered_row(pid: u32) -> String {
    json!({
        "sessionId": SESSION,
        "muxName": "reverie-worker",
        "pid": pid,
        "createdAt": 1_797_552_009_000_u64,
        "workingDir": "/home/agent/work",
        "mode": "claude",
        "owner": "owner",
        "docker": {
            "engine": "docker",
            "owned": false,
            "daemonHost": "unix:///run/reverie-engine/docker.sock",
            "containerName": container(),
            "containerWorkdir": "/home/agent/work",
            "continuation": {
                "operationId": OPERATION,
                "apiUrl": "https://office.invalid:8443",
                "employeeId": "worker",
            },
        },
    })
    .to_string()
}

fn argv() -> Vec<String> {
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
        "REVERIE_WORKER_IDENTITY_FILE=/home/agent/.reverie/docker-worker-identity".to_owned(),
        "REVERIE_CLI=/opt/reverie-worker-client/bin/reverie".to_owned(),
        "REVERIE_API_URL=https://office.invalid:8443".to_owned(),
    ] {
        argv.extend(["--env".to_owned(), flag]);
    }
    argv.push(container());
    argv.extend(["sh", "-lc", "exec claude"].map(str::to_owned));
    argv
}

fn launched() -> Text {
    Text::Inline(json!({"argv": argv(), "shell": SHELL, "legacy": null}).to_string())
}

fn file(name: &str, inode: &str) -> Json {
    let path = format!("/nix/store/{HASH}-{name}/bin/{name}");
    let mut parents = vec![];
    let mut parent = path.as_str();
    while let Some((prefix, _)) = parent.rsplit_once('/') {
        parent = if prefix.is_empty() { "/" } else { prefix };
        parents.push(json!({"path": parent, "uid": 0, "mode": 0o40555}));
        if parent == "/" {
            break;
        }
    }
    json!({
        "path": path, "parents": parents,
        "stat":{"dev":"1","ino":inode,"rdev":"0","uid":0,"gid":0,"mode":0o100555,
                "size":"42","changed":"9","modified":"9"},
    })
}

fn pin(entry: &Json, leaf: &Json, argv0: &str) -> Json {
    let mut value = leaf.clone();
    value["entry"] = entry.clone();
    value["argv0"] = json!(argv0);
    value
}

fn manifest_pin(pin: &Json) -> Json {
    json!({"entry":pin["entry"]["path"],"executable":pin["path"],"argv0":pin["argv0"]})
}

fn stat_line(pid: u32, parent: u32, birth: u32) -> String {
    format!(
        "{pid} (test ) name) S {parent} {} {birth} 0\n",
        ["0"; 17].join(" ")
    )
}

/// One process of this account, running `executable` with `arguments`.
fn process(
    pid: u32,
    parent: u32,
    birth: u32,
    executable: &str,
    arguments: &[String],
) -> (Json, Vec<u8>) {
    let docker_pin = pin(&file("docker", "1"), &file("docker-real", "2"), "");
    let docker_pin = {
        let mut pinned = docker_pin;
        pinned["argv0"] = pinned["path"].clone();
        pinned
    };
    let bash = file("bash", "4");
    let tmux = file("tmux", "3");
    let bash_pin = pin(&bash, &bash, "/bin/bash");
    let tmux_pin = pin(&tmux, &tmux, "/bin/tmux");
    let mut manifest = file("manifest", "5");
    manifest["text"] = json!(
        json!({
            "version":1,"purpose":"reverie-docker-viewer-executables-v1","executables":{
               "/bin/docker":manifest_pin(&docker_pin), "/bin/bash":manifest_pin(&bash_pin),
               "/bin/tmux":manifest_pin(&tmux_pin)
            }
        })
        .to_string()
    );
    let executables = json!({"/bin/docker":docker_pin,"/bin/bash":bash_pin,"/bin/tmux":tmux_pin});
    let leaf = &executables[executable];
    let status = "Name:\tfixture\nUid:\t1000\t1000\t1000\t1000\n";
    let facts = json!({
        "procfs": 0x9fa0, "directoryUid":1000, "selfStat":stat_line(200, 1, 54),
        "selfNamespace":"pid:[921]", "namespace":"pid:[921]", "namespaceAfter":"pid:[921]",
        "stat":stat_line(pid, parent, birth), "statAfter":stat_line(pid, parent, birth),
        "status":status, "statusAfter":status, "exe":leaf["path"], "exeStat":leaf["stat"],
        "executables": executables, "manifest":manifest,
    });
    let mut bytes = Vec::new();
    let argv0 = leaf["argv0"].as_str().unwrap().to_owned();
    for argument in std::iter::once(&argv0).chain(arguments) {
        bytes.extend(argument.as_bytes());
        bytes.push(0);
    }
    (facts, bytes)
}

fn run_docker(host: &FakeHost) {
    host.viewer
        .lock()
        .unwrap()
        .processes
        .insert(PANE, process(PANE, SERVER, 53, "/bin/docker", &argv()[1..]));
}

fn census(line: &str) -> Option<String> {
    Some(format!("{line}\n"))
}

fn client_line(pane: u32, windows: u32, panes: u32) -> String {
    format!("{CLIENT}|{TTY}|{TTY}|reverie-worker|{SERVER}|{SOCKET}|{pane}|{windows}|{panes}")
}

/// An owner with one Docker row whose pane runs the pinned Docker viewer under the server.
fn viewer() -> (Fixture, Registration) {
    let fixture = fixture(None);
    let registration = registered(fixture.read(Read::MuxRegister {
        row: row(&registered_row(PANE)),
    }));
    {
        let mut viewer = fixture.host.viewer.lock().unwrap();
        viewer.server = Some(format!("{SERVER}|{SOCKET}"));
        viewer.socket = Some((STAMP.to_owned(), SERVER));
        viewer.processes.insert(
            SERVER,
            process(SERVER, 1, 40, "/bin/tmux", &["new-session".to_owned()]),
        );
        viewer.clients = census(&client_line(PANE, 1, 1));
    }
    run_docker(&fixture.host);
    (fixture, registration)
}

async fn ask(fixture: &Fixture, viewer: Viewer) -> bool {
    matches!(
        fixture.mux.tmux(Effect::Viewer(viewer)).await,
        Ok(Outcome::Done(true))
    )
}

fn capture(registration: &Registration) -> Viewer {
    Viewer::Capture {
        registration: registration.clone(),
        command: launched(),
    }
}

fn attachable(registration: &Registration) -> Viewer {
    Viewer::Attachable {
        registration: registration.clone(),
    }
}

fn client(registration: &Registration) -> Viewer {
    Viewer::Client {
        registration: registration.clone(),
        pid: CLIENT,
        tty: TTY.to_owned(),
    }
}

#[tokio::test]
async fn a_captured_proof_confirms_the_pane_its_server_and_the_console_client() {
    let (fixture, registration) = viewer();
    assert!(ask(&fixture, capture(&registration)).await);
    let issued = Viewer::Issued {
        registration: registration.clone(),
    };
    assert!(ask(&fixture, issued).await);
    assert!(ask(&fixture, attachable(&registration)).await);
    assert!(ask(&fixture, client(&registration)).await);
}

#[tokio::test]
async fn nothing_is_proven_without_a_proof_or_its_evidence() {
    let (fixture, registration) = viewer();
    assert!(!ask(&fixture, attachable(&registration)).await);
    // A command other than the one the row's placement allows issues nothing.
    let other =
        Text::Inline(json!({"argv": ["/bin/docker"], "shell": SHELL, "legacy": null}).to_string());
    let foreign = Viewer::Capture {
        registration: registration.clone(),
        command: other,
    };
    assert!(!ask(&fixture, foreign).await);
    // A socket another process accepts on is not the server's.
    fixture.host.viewer.lock().unwrap().socket = Some((STAMP.to_owned(), SERVER + 1));
    assert!(!ask(&fixture, capture(&registration)).await);
}

/// Review finding 7: the proof is bound to the registration and the row's placement, so a
/// reconciliation that notes another process id in place leaves the row without a proof.
#[tokio::test]
async fn a_changed_placement_or_a_new_registration_has_no_proof() {
    let (fixture, registration) = viewer();
    assert!(ask(&fixture, capture(&registration)).await);
    let moved = Read::MuxPut {
        registration: registration.clone(),
        row: row(&registered_row(PANE + 1)),
    };
    fixture.read(moved).unwrap();
    assert!(!ask(&fixture, attachable(&registration)).await);
    // Put back, the proof stays retired.
    let back = Read::MuxPut {
        registration: registration.clone(),
        row: row(&registered_row(PANE)),
    };
    fixture.read(back).unwrap();
    assert!(!ask(&fixture, attachable(&registration)).await);
    // A new registration of the id is a new pane and needs a proof of its own.
    let again = registered(fixture.read(Read::MuxRegister {
        row: row(&registered_row(PANE)),
    }));
    assert_ne!(again, registration);
    assert!(!ask(&fixture, attachable(&again)).await);
    assert!(ask(&fixture, capture(&again)).await);
    assert!(ask(&fixture, attachable(&again)).await);
    assert!(!ask(&fixture, attachable(&registration)).await);
}

/// Review finding 4: the console's client must show the registered pane alone.
#[tokio::test]
async fn a_client_showing_another_pane_or_beside_another_client_is_refused() {
    let (fixture, registration) = viewer();
    assert!(ask(&fixture, capture(&registration)).await);
    for census_text in [
        census(&client_line(PANE + 1, 1, 1)),
        census(&client_line(PANE, 2, 1)),
        census(&client_line(PANE, 1, 2)),
        census(&format!(
            "{}\n{CLIENT}|/dev/pts/4|/dev/pts/4|reverie-worker|{SERVER}|{SOCKET}|{PANE}|1|1",
            client_line(PANE, 1, 1)
        )),
        census(&client_line(PANE, 1, 1).replace("reverie-worker", "reverie-other")),
        census(&client_line(PANE, 1, 1).replace(SOCKET, "/tmp/elsewhere")),
        Some(String::new()),
        None,
    ] {
        fixture.host.viewer.lock().unwrap().clients = census_text.clone();
        assert!(
            !ask(&fixture, client(&registration)).await,
            "{census_text:?}"
        );
    }
    // A refused client is that request's refusal alone.
    fixture.host.viewer.lock().unwrap().clients = census(&client_line(PANE, 1, 1));
    assert!(ask(&fixture, client(&registration)).await);
}

/// Review finding 5: a dead pane retires its proof, and the original server may still be
/// confirmed so the pane can be launched again.
#[tokio::test]
async fn the_server_check_outlives_a_dead_pane() {
    let (fixture, registration) = viewer();
    assert!(ask(&fixture, capture(&registration)).await);
    fixture.host.viewer.lock().unwrap().processes.remove(&PANE);
    assert!(!ask(&fixture, attachable(&registration)).await);
    let server = Viewer::Server {
        registration: registration.clone(),
    };
    assert!(ask(&fixture, server.clone()).await);
    fixture.host.viewer.lock().unwrap().processes.insert(
        SERVER,
        process(SERVER, 1, 41, "/bin/tmux", &["new-session".to_owned()]),
    );
    assert!(!ask(&fixture, server).await);
}

#[tokio::test]
async fn detaches_only_the_console_client_and_reads_when_it_is_gone() {
    let (fixture, registration) = viewer();
    let detach = Viewer::Detach {
        registration: registration.clone(),
        pid: CLIENT,
        tty: TTY.to_owned(),
    };
    let gone = Viewer::Gone {
        registration: registration.clone(),
        pid: CLIENT,
        tty: TTY.to_owned(),
    };
    assert!(!ask(&fixture, gone.clone()).await);
    // Another server answering now is not the one the client was listed on.
    fixture.host.viewer.lock().unwrap().server = Some(format!("{}|{SOCKET}", SERVER + 1));
    assert!(!ask(&fixture, detach.clone()).await);
    fixture.host.viewer.lock().unwrap().server = Some(format!("{SERVER}|{SOCKET}"));
    assert!(ask(&fixture, detach).await);
    assert_eq!(fixture.host.viewer.lock().unwrap().detached, [TTY]);
    fixture.host.viewer.lock().unwrap().clients = Some(String::new());
    assert!(ask(&fixture, gone.clone()).await);
    fixture.host.viewer.lock().unwrap().clients = None;
    assert!(!ask(&fixture, gone).await);
}
