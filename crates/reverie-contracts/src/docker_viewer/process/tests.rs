use super::*;
use serde_json::{Value, json};

const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn file(name: &str, inode: &str) -> Value {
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

fn pin(entry: &Value, leaf: &Value, argv0: &str) -> Value {
    let mut value = leaf.clone();
    value["entry"] = entry.clone();
    value["argv0"] = json!(argv0);
    value
}

fn manifest_pin(pin: &Value) -> Value {
    json!({"entry":pin["entry"]["path"],"executable":pin["path"],"argv0":pin["argv0"]})
}

pub(in crate::docker_viewer) fn stat_line(pid: u32, parent: u32, birth: u32) -> String {
    format!(
        "{pid} (test ) name) S {parent} {} {birth} 0\n",
        ["0"; 17].join(" ")
    )
}

pub(in crate::docker_viewer) fn facts() -> Value {
    let entry = file("docker", "1");
    let leaf = file("docker-real", "2");
    let tmux = file("tmux", "3");
    let bash = file("bash", "4");
    let docker_pin = pin(&entry, &leaf, leaf["path"].as_str().unwrap());
    let bash_pin = pin(&bash, &bash, "/bin/bash");
    let tmux_pin = pin(&tmux, &tmux, "/bin/tmux");
    let mut manifest = file("manifest", "5");
    manifest["text"] = json!(json!({
        "version":1,"purpose":"reverie-docker-viewer-executables-v1","executables":{
           "/bin/docker":manifest_pin(&docker_pin), "/bin/bash":manifest_pin(&bash_pin), "/bin/tmux":manifest_pin(&tmux_pin)
        }
    }).to_string());
    let status = "Name:\tfixture\nUid:\t1000\t1000\t1000\t1000\n";
    json!({
        "procfs": PROCFS_MAGIC, "directoryUid":1000, "selfStat":stat_line(200, 1, 54),
        "selfNamespace":"pid:[921]", "namespace":"pid:[921]", "namespaceAfter":"pid:[921]",
        "stat":stat_line(61, 60, 53), "statAfter":stat_line(61, 60, 53),
        "status":status, "statusAfter":status, "exe":leaf["path"], "exeStat":leaf["stat"],
        "executables": {"/bin/docker":docker_pin,"/bin/bash":bash_pin,"/bin/tmux":tmux_pin},
        "manifest":manifest,
    })
}

fn read(value: &Value, arguments: &str) -> Option<Observation> {
    Observation::read(&value.to_string(), arguments.as_bytes(), 61, 200, 1000)
}

#[test]
fn identifies_the_pinned_docker_and_keeps_the_original_wrapper_distinct() {
    let mut value = facts();
    let command = ["/bin/docker".into(), "exec".into(), "fixture".into()];
    let raw = format!("{}\0exec\0fixture\0", value["exe"].as_str().unwrap());
    let actual = read(&value, &raw).unwrap();
    assert!(matches!(
        actual.kind(&command, ""),
        Some(ViewerKind::Docker)
    ));
    assert_eq!(actual.identity().parent, 60);
    assert_eq!(actual.identity().birth, "53");
    assert_eq!(actual.identity().self_birth, "54");
    assert!(!actual.is_server());
    assert!(actual.kind(&command[..2], "").is_none());
    let wrapper = value["executables"]["/bin/docker"]["entry"].clone();
    value["exe"] = wrapper["path"].clone();
    value["exeStat"] = wrapper["stat"].clone();
    let original = read(&value, "/bin/docker\0exec\0fixture\0").unwrap();
    assert!(matches!(
        original.kind(&command, ""),
        Some(ViewerKind::Shell)
    ));
}

#[test]
fn requires_process_and_file_evidence_to_stay_current() {
    let original = facts();
    for (key, wrong) in [
        ("statAfter", json!(stat_line(61, 60, 97))),
        ("namespaceAfter", json!("pid:[331]")),
        ("directoryUid", json!(1001)),
        ("statusAfter", json!("Uid: 1000 0 1000 1000\n")),
        ("procfs", json!(0)),
    ] {
        let mut value = original.clone();
        value[key] = wrong;
        assert!(read(&value, "fixture\0").is_none(), "{key}");
    }
    let mut value = original;
    value["executables"]["/bin/docker"]["parents"][0]["mode"] = json!(0o40777);
    assert!(read(&value, "fixture\0").is_none());
}

#[test]
fn parses_exact_kernel_columns_and_bounded_nul_arguments() {
    assert_eq!(stat(&stat_line(6, 5, 55), 6), Some((5, "55")));
    assert_eq!(stat(&stat_line(6, 5, 55), 7), None);
    assert_eq!(stat(&stat_line(6, 5, 0), 6), None);
    assert_eq!(stat(&stat_line(6, 5, 55).replace(" S ", " Z "), 6), None);
    assert!(!status_uid("Uid: 1 1 1 1\nUid: 1 1 1 1\n", 1));
    assert!(arguments(b"docker\0\0last\0").is_some());
    assert!(arguments(b"docker\0unterminated").is_none());
    assert!(arguments(b"docker\0\xff\0").is_none());
}
