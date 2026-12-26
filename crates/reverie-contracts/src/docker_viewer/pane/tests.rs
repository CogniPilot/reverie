use super::*;
use crate::docker_viewer::{command::tests as vector, process::tests as kernel};
use serde_json::{Value, json};
use std::collections::HashMap;

const PANE: u32 = 61;
const SERVER: u32 = 60;
const OBSERVER: u32 = 200;
const UID: u32 = 1000;
const SOCKET: &str = "/run/user/1000/tmux-office/office";
const STAMP: &str = "2:51:0:1000:1000:49536";
const SHELL: &str = "exec docker";

/// The numbered read a change lands before, and the change.
type Drift = (usize, fn(&mut Stage));

#[derive(Clone)]
struct Stage {
    rows: HashMap<u32, (Value, Vec<u8>)>,
    socket: Option<String>,
    placed: bool,
    admitted: bool,
    log: Vec<String>,
    /// Applied just before the numbered read is served.
    drift: Option<Drift>,
}

impl Stage {
    fn new() -> Self {
        let mut server = kernel::facts();
        let tmux = server["executables"]["/bin/tmux"].clone();
        server["exe"] = tmux["path"].clone();
        server["exeStat"] = tmux["stat"].clone();
        let mut stage = Self {
            rows: HashMap::from([
                (PANE, (kernel::facts(), Vec::new())),
                (SERVER, (server, b"tmux: server\0".to_vec())),
            ]),
            socket: Some(STAMP.to_owned()),
            placed: true,
            admitted: true,
            log: Vec::new(),
            drift: None,
        };
        stage.birth(SERVER, 1, 40);
        stage.run_docker();
        stage
    }

    fn edit(&mut self, pid: u32, change: impl FnOnce(&mut Value)) {
        change(&mut self.rows.get_mut(&pid).unwrap().0);
    }

    fn birth(&mut self, pid: u32, parent: u32, birth: u32) {
        let line = json!(kernel::stat_line(pid, parent, birth));
        self.edit(pid, |facts| {
            facts["stat"] = line.clone();
            facts["statAfter"] = line;
        });
    }

    fn run(&mut self, executable: &str, first: Option<&str>, rest: &[String]) {
        let row = self.rows.get_mut(&PANE).unwrap();
        let pin = row.0["executables"][executable].clone();
        row.0["exe"] = pin["path"].clone();
        row.0["exeStat"] = pin["stat"].clone();
        let first = first.unwrap_or_else(|| pin["argv0"].as_str().unwrap());
        row.1 = first.as_bytes().to_vec();
        for value in rest {
            row.1.push(0);
            row.1.extend(value.as_bytes());
        }
        row.1.push(0);
    }

    fn run_docker(&mut self) {
        self.run("/bin/docker", None, &command().argv()[1..]);
    }

    fn run_shell(&mut self) {
        self.run("/bin/bash", None, &["-c".to_owned(), SHELL.to_owned()]);
    }

    fn seen(&mut self, read: String) {
        self.log.push(read);
        if let Some((at, change)) = self.drift
            && at == self.log.len()
        {
            self.drift = None;
            change(self);
        }
    }

    fn reads(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }
}

impl Witness for Stage {
    fn admitted(&mut self) -> bool {
        self.seen("admitted".to_owned());
        self.admitted
    }

    fn scope(&mut self) -> bool {
        self.seen("scope".to_owned());
        self.placed
    }

    fn process(&mut self, pid: u32) -> Option<Observation> {
        self.seen(format!("process {pid}"));
        let (facts, arguments) = self.rows.get(&pid)?;
        Observation::read(&facts.to_string(), arguments, pid, OBSERVER, UID)
    }

    fn socket(&mut self) -> Option<String> {
        self.seen("socket".to_owned());
        self.socket.clone()
    }
}

fn command() -> Command {
    let argv = vector::argv(&vector::identity(false), &["sh", "-lc", "exec claude"]);
    Command::confirm(argv, SHELL.to_owned(), &vector::row(None).to_string(), None).unwrap()
}

fn issue() -> Issue<'static> {
    Issue {
        command: command(),
        pane: PANE,
        server: SERVER,
        socket_path: SOCKET,
        socket_name: "office",
        mux_name: "reverie-worker",
    }
}

fn client() -> ClientServer {
    ClientServer {
        server: SERVER,
        birth: "40".to_owned(),
        socket_path: SOCKET.to_owned(),
        socket_stamp: STAMP.to_owned(),
    }
}

const ISSUED: [&str; 8] = [
    "admitted",
    "scope",
    "socket",
    "process 60",
    "process 60",
    "scope",
    "socket",
    "admitted",
];

#[test]
fn brackets_the_exact_docker_viewer_between_socket_and_currency_reads() {
    let mut stage = Stage::new();
    let mut pane = Pane::capture(issue(), &mut stage).unwrap();
    assert_eq!(
        stage.reads(),
        [
            "socket",
            "process 61",
            "process 60",
            "process 61",
            "process 60",
            "scope",
            "socket"
        ]
    );
    assert!(pane.issued(&mut stage));
    assert_eq!(stage.reads(), ISSUED);
    assert!(pane.attachable(&mut stage));
    let reads = stage.reads();
    assert_eq!(reads[..8], ISSUED);
    assert_eq!(reads[8..12], ["scope", "process 61", "process 61", "scope"]);
    assert_eq!(reads[12..], ISSUED);
}

#[test]
fn the_original_shell_keeps_the_proof_without_being_ready() {
    let mut stage = Stage::new();
    stage.run_shell();
    let mut pane = Pane::capture(issue(), &mut stage).unwrap();
    assert!(!pane.attachable(&mut stage));
    assert!(pane.issued(&mut stage));
    stage.run_docker();
    assert!(pane.attachable(&mut stage));
    // Docker never returns to the shell that started it.
    stage.run_shell();
    assert!(!pane.attachable(&mut stage));
    stage.run_docker();
    assert!(!pane.attachable(&mut stage));
    assert!(!pane.issued(&mut stage));
}

#[test]
fn a_requester_refusal_reads_nothing_and_retires_nothing() {
    let mut stage = Stage::new();
    let mut pane = Pane::capture(issue(), &mut stage).unwrap();
    stage.reads();
    stage.admitted = false;
    assert!(!pane.attachable(&mut stage));
    assert_eq!(stage.reads(), ["admitted"]);
    stage.admitted = true;
    // Admission withdrawn by the read itself refuses that request only.
    stage.drift = Some((8, |stage| stage.admitted = false));
    assert!(!pane.issued(&mut stage));
    stage.admitted = true;
    assert!(pane.attachable(&mut stage));
}

#[test]
fn foreign_evidence_is_never_confirmed_again() {
    let drifts: [fn(&mut Stage); 7] = [
        |stage| stage.placed = false,
        |stage| stage.socket = Some("9:9:0:1000:1000:49536".to_owned()),
        |stage| stage.socket = None,
        |stage| stage.birth(SERVER, 1, 41),
        |stage| stage.birth(PANE, SERVER, 54),
        |stage| {
            stage.rows.remove(&PANE);
        },
        |stage| {
            stage.edit(PANE, |facts| {
                let text = format!("{} ", facts["manifest"]["text"].as_str().unwrap());
                facts["manifest"]["text"] = json!(text);
            });
        },
    ];
    for (index, drift) in drifts.into_iter().enumerate() {
        let mut stage = Stage::new();
        let mut pane = Pane::capture(issue(), &mut stage).unwrap();
        let original = stage.clone();
        drift(&mut stage);
        assert!(!pane.attachable(&mut stage), "{index}");
        stage = original;
        assert!(!pane.attachable(&mut stage), "{index}");
        assert!(!pane.issued(&mut stage), "{index}");
        assert!(
            !pane.client_server(&mut stage, || Some(client())),
            "{index}"
        );
    }
}

#[test]
fn an_exited_pane_keeps_only_its_issuance_until_the_server_changes() {
    let mut stage = Stage::new();
    let mut pane = Pane::capture(issue(), &mut stage).unwrap();
    stage.rows.remove(&PANE);
    assert!(pane.issued(&mut stage));
    assert!(pane.client_server(&mut stage, || Some(client())));
    stage.reads();
    stage.drift = Some((5, |stage| stage.birth(SERVER, 1, 41)));
    assert!(!pane.issued(&mut stage));
}

#[test]
fn pairs_a_client_only_with_the_captured_server_and_socket() {
    let mut stage = Stage::new();
    let mut pane = Pane::capture(issue(), &mut stage).unwrap();
    stage.reads();
    assert!(pane.client_server(&mut stage, || Some(client())));
    assert_eq!(stage.reads(), [ISSUED, ISSUED].concat());
    let foreign = [
        ClientServer {
            server: SERVER + 1,
            ..client()
        },
        ClientServer {
            birth: "41".to_owned(),
            ..client()
        },
        ClientServer {
            socket_path: format!("{SOCKET}-foreign"),
            ..client()
        },
        ClientServer {
            socket_stamp: format!("{STAMP}0"),
            ..client()
        },
    ];
    for scope in foreign {
        assert!(!pane.client_server(&mut stage, || Some(scope)));
        assert_eq!(stage.reads(), ISSUED);
    }
    assert!(!pane.client_server(&mut stage, || None));
    // Another caller's scope is that caller's refusal alone.
    assert!(pane.client_server(&mut stage, || Some(client())));
    stage.admitted = false;
    let mut asked = false;
    assert!(!pane.client_server(&mut stage, || {
        asked = true;
        Some(client())
    }));
    assert!(!asked);
}

#[test]
fn issues_nothing_from_an_inexact_or_moving_origin() {
    type Change = fn(&mut Stage, &mut Issue<'static>);
    let changes: [Change; 14] = [
        |_, issue| issue.server = PANE,
        |_, issue| issue.pane = 1,
        |_, issue| issue.server = MAX_PID + 1,
        |_, issue| issue.socket_name = "tmux/office",
        |_, issue| issue.socket_name = "",
        |_, issue| issue.mux_name = "worker",
        |_, issue| issue.mux_name = "reverie-",
        |stage, _| stage.birth(PANE, SERVER + 1, 53),
        |stage, _| stage.placed = false,
        |stage, _| stage.socket = None,
        |stage, _| stage.run("/bin/bash", None, &["-c".to_owned(), "other".to_owned()]),
        |stage, _| stage.drift = Some((3, |stage| stage.birth(PANE, SERVER, 99))),
        |stage, _| stage.drift = Some((3, Stage::run_shell)),
        |stage, _| stage.drift = Some((6, |stage| stage.socket = Some("moved".to_owned()))),
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let (mut stage, mut issue) = (Stage::new(), issue());
        change(&mut stage, &mut issue);
        assert!(Pane::capture(issue, &mut stage).is_none(), "{index}");
    }
    // The server must be the pinned tmux, and the same one in both reads.
    let mut stage = Stage::new();
    stage.edit(SERVER, |facts| {
        facts["exe"] = facts["executables"]["/bin/bash"]["path"].clone();
        facts["exeStat"] = facts["executables"]["/bin/bash"]["stat"].clone();
    });
    assert!(Pane::capture(issue(), &mut stage).is_none());
    let mut stage = Stage::new();
    stage.drift = Some((4, |stage| stage.birth(SERVER, 1, 41)));
    assert!(Pane::capture(issue(), &mut stage).is_none());
}

/// The shell's exec of Docker can land between the read of its arguments and the read of its
/// executable. The same process in that moment is not ready, and it keeps its proof.
#[test]
fn a_shell_caught_in_its_exec_of_docker_is_not_ready_and_keeps_its_proof() {
    let mut stage = Stage::new();
    stage.run_shell();
    let mut pane = Pane::capture(issue(), &mut stage).unwrap();
    // Docker's executable with the shell's arguments: neither kind.
    let docker = stage.rows[&PANE].0["executables"]["/bin/docker"].clone();
    stage.edit(PANE, |facts| {
        facts["exe"] = docker["path"].clone();
        facts["exeStat"] = docker["stat"].clone();
    });
    assert!(!pane.attachable(&mut stage));
    assert!(pane.issued(&mut stage));
    stage.run_docker();
    assert!(pane.attachable(&mut stage));
    // Once Docker ran, an unrecognised program in the pane retires the proof.
    stage.edit(PANE, |facts| {
        let bash = facts["executables"]["/bin/bash"].clone();
        facts["exe"] = bash["path"].clone();
        facts["exeStat"] = bash["stat"].clone();
    });
    assert!(!pane.attachable(&mut stage));
    stage.run_docker();
    assert!(!pane.attachable(&mut stage));
    assert!(!pane.issued(&mut stage));
}

/// A dead pane retires its proof, and the original server may still be confirmed so the pane
/// can be launched again under it.
#[test]
fn the_server_outlives_a_retired_pane_and_retires_nothing() {
    let mut stage = Stage::new();
    let mut pane = Pane::capture(issue(), &mut stage).unwrap();
    stage.rows.remove(&PANE);
    assert!(!pane.attachable(&mut stage));
    assert!(!pane.issued(&mut stage));
    stage.reads();
    assert!(pane.server(&mut stage));
    assert_eq!(stage.reads(), ISSUED);
    stage.admitted = false;
    assert!(!pane.server(&mut stage));
    stage.admitted = true;
    stage.birth(SERVER, 1, 41);
    assert!(!pane.server(&mut stage));
}
