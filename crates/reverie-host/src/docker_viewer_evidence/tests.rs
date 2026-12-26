use super::*;
use std::{
    os::unix::{fs::PermissionsExt, net::UnixListener},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Sleeper(Child);

impl Sleeper {
    fn start() -> Self {
        let child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let mut nonce = [0; 8];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("viewer-{label}-{:016x}", u64::from_ne_bytes(nonce)));
        fs::DirBuilder::new().create(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn unpackaged(manifest: &Path) -> ViewerEvidence {
    ViewerEvidence {
        manifest: manifest.to_owned(),
        uid: crate::native::uid(),
    }
}

#[test]
fn reads_one_live_process_of_this_account_twice() {
    let child = Sleeper::start();
    let pid = child.0.id();
    let expected_cmdline = b"sleep\x0030\x00";
    let cmdline_path = format!("/proc/{pid}/cmdline");
    // The parent's spawn can return before procfs exposes the child's arguments.
    let deadline = Instant::now() + Duration::from_secs(3);
    while fs::read(&cmdline_path).unwrap() != expected_cmdline {
        assert!(
            Instant::now() < deadline,
            "sleep fixture did not expose its arguments"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let uid = crate::native::uid();
    let (facts, cmdline) = Process::open(pid, uid).unwrap().finish().unwrap();
    let text = |key: &str| facts[key].as_str().unwrap().to_owned();
    assert_eq!(facts["procfs"], json!(0x9fa0));
    assert_eq!(facts["directoryUid"], json!(uid));
    let born = |key: &str| {
        let stat = text(key);
        let fields = stat.strip_prefix(&format!("{pid} (sleep) ")).unwrap();
        fields.split(' ').nth(19).unwrap().to_owned()
    };
    assert_eq!(born("stat"), born("statAfter"));
    assert!(born("stat").parse::<u64>().unwrap() > 0);
    for key in ["status", "statusAfter"] {
        assert!(text(key).starts_with("Name:\tsleep\n"));
    }
    assert!(text("selfStat").starts_with(&format!("{} (", std::process::id())));
    let namespace = fs::read_link("/proc/self/ns/pid").unwrap();
    for key in ["selfNamespace", "namespace", "namespaceAfter"] {
        assert_eq!(Path::new(&text(key)), namespace);
    }
    assert_eq!(cmdline, expected_cmdline);
    let exe = fs::canonicalize(format!("/proc/{pid}/exe")).unwrap();
    assert_eq!(Path::new(&text("exe")), exe);
    assert_eq!(facts["exeStat"], stat_of(&fs::metadata(&exe).unwrap()));
    assert_eq!(facts.len(), 12);
}

#[test]
fn records_a_file_with_every_directory_above_it() {
    let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
    let seen = file(&exe).unwrap();
    let stat = fs::metadata(&exe).unwrap();
    assert_eq!(seen["path"], json!(exe.to_str().unwrap()));
    assert_eq!(seen["stat"]["ino"], json!(stat.ino().to_string()));
    assert_eq!(seen["stat"]["size"], json!(stat.size().to_string()));
    let modified = i128::from(stat.mtime()) * 1_000_000_000 + i128::from(stat.mtime_nsec());
    assert_eq!(seen["stat"]["modified"], json!(modified.to_string()));
    let parents = seen["parents"].as_array().unwrap();
    assert_eq!(
        parents[0]["path"],
        json!(exe.parent().unwrap().to_str().unwrap())
    );
    assert_eq!(parents.last().unwrap()["path"], json!("/"));
    assert_eq!(parents.len(), exe.ancestors().count() - 1);
    // A symlink is recorded at the file it names.
    let scratch = Scratch::new("link");
    let named = scratch.0.join("named");
    std::os::unix::fs::symlink(&exe, &named).unwrap();
    assert_eq!(file(&named), Some(seen));
    assert!(file(&scratch.0.join("absent")).is_none());
}

#[test]
fn refuses_other_processes_and_an_unpackaged_manifest() {
    let uid = crate::native::uid();
    assert!(Process::open(1, uid).is_none());
    assert!(Process::open(0, uid).is_none());
    assert!(Process::open(MAX_PID + 1, uid).is_none());
    let mut gone = Sleeper::start();
    let pid = gone.0.id();
    gone.0.kill().unwrap();
    gone.0.wait().unwrap();
    assert!(Process::open(pid, uid).is_none());
    let child = Sleeper::start();
    assert!(Process::open(child.0.id(), uid + 1).is_none());
    // Only a root-owned regular manifest is read, never through a link.
    let scratch = Scratch::new("manifest");
    let manifest = scratch.0.join("docker-viewer-executables.json");
    fs::write(&manifest, "{}").unwrap();
    assert!(read(&manifest, 16_384, uid).is_some());
    assert!(read(&manifest, 1, uid).is_none());
    assert!(read(&manifest, 16_384, 0).is_none());
    let linked = scratch.0.join("linked");
    std::os::unix::fs::symlink(&manifest, &linked).unwrap();
    assert!(read(&linked, 16_384, uid).is_none());
    assert!(unpackaged(&manifest).process(child.0.id()).is_none());
    assert!(
        unpackaged(&scratch.0.join("absent"))
            .process(child.0.id())
            .is_none()
    );
}

#[test]
fn stamps_only_this_accounts_private_socket_at_its_exact_path() {
    let scratch = Scratch::new("socket");
    let path = scratch.0.join("office");
    let _listener = UnixListener::bind(&path).unwrap();
    let evidence = unpackaged(Path::new("/nonexistent"));
    let text = path.to_str().unwrap();
    let stat = fs::symlink_metadata(&path).unwrap();
    let stamp = format!(
        "{}:{}:{}:{}:{}:{}",
        stat.dev(),
        stat.ino(),
        stat.rdev(),
        stat.uid(),
        stat.gid(),
        stat.mode() & !0o111
    );
    // The peer is the process that accepts on the socket: this test.
    let peer = std::process::id();
    let birth = super::birth(peer, evidence.uid()).unwrap();
    let seen = evidence.socket(text, "office").unwrap();
    assert_eq!(seen.stamp, format!("{stamp}:{peer}:{birth}"));
    assert_eq!(seen.peer, peer);
    // A path no process accepts on has no stamp. A test beside this one may have forked
    // with the listener and hold it until its child execs, so wait for that to pass.
    drop(_listener);
    let closed = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        evidence.socket(text, "office").is_none()
    });
    assert!(closed);
    fs::remove_file(&path).unwrap();
    let _listener = UnixListener::bind(&path).unwrap();
    assert!(evidence.socket(text, "office").is_some());
    assert!(evidence.socket(text, "other").is_none());
    assert!(evidence.socket("office", "office").is_none());
    assert!(
        evidence
            .socket(&format!("{text}/../office"), "office")
            .is_none()
    );
    let plain = scratch.0.join("plain");
    fs::write(&plain, "").unwrap();
    assert!(evidence.socket(plain.to_str().unwrap(), "plain").is_none());
    let linked = scratch.0.join("linked");
    std::os::unix::fs::symlink(&path, &linked).unwrap();
    assert!(
        evidence
            .socket(linked.to_str().unwrap(), "linked")
            .is_none()
    );
    // A directory other accounts can enter is not private.
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(evidence.socket(text, "office").is_none());
}

/// A root-owned read-only program in the Nix store, where one is installed.
fn store_program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter_map(|directory| directory.join(name).canonicalize().ok())
        .find(|program| {
            program.starts_with("/nix/store")
                && fs::metadata(program)
                    .is_ok_and(|stat| stat.uid() == 0 && stat.mode() & 0o7222 == 0)
        })
}

#[test]
fn a_pinned_process_reads_back_as_the_contract_observation() {
    use reverie_contracts::docker_viewer::ViewerKind;
    use std::os::unix::process::CommandExt;
    // The shell waits on its input and starts no other process.
    let Some(program) = store_program("bash") else {
        return;
    };
    let path = program.to_str().unwrap();
    let mut child = Sleeper(
        Command::new(&program)
            .arg0(path)
            .args(["-c", "read"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id();
    let text = json!({
        "version": 1,
        "purpose": "reverie-docker-viewer-executables-v1",
        "executables": {
            "/bin/docker": {"entry": path, "executable": path, "argv0": path},
            "/bin/bash": {"entry": path, "executable": path, "argv0": "/bin/bash"},
            "/bin/tmux": {"entry": path, "executable": path, "argv0": "/bin/tmux"},
        },
    })
    .to_string();
    let read = |text: String| {
        let before = Process::open(pid, crate::native::uid())?;
        before.observe(pins(&program, text, |_| program.clone())?)
    };
    let seen = read(text.clone()).unwrap();
    assert_eq!(seen.identity().parent, std::process::id());
    assert!(seen.is_server());
    let issued = ["/bin/docker", "-c", "read"].map(str::to_owned);
    assert_eq!(seen.kind(&issued, "exec docker"), Some(ViewerKind::Docker));
    assert_eq!(seen.kind(&issued[..1], "exec docker"), None);
    // The same reads refuse a manifest that pins another file.
    assert!(read(text.replace(path, "/nix/store/absent")).is_none());
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    assert!(read(text).is_none());
}
