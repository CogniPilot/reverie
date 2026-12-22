use super::{
    ResourceHelperFailure::{self, *},
    is_read_only_probe, read_probe_lost_process,
};

const ENOENT: &str = "No such file or directory (os error 2)";
const ESRCH: &str = "No such process (os error 3)";
const EFFECT: &str = "; effectIssued=false";

fn located(message: &str, path: &str, subject: &str, tail: &str) -> String {
    format!("BOXED_RESOURCE_IO: {message} at {path} ({subject}){tail}\n")
}

fn classify(line: &str) -> ResourceHelperFailure {
    ResourceHelperFailure::classify(line)
}

#[test]
fn supports_legacy_and_located_process_reads() {
    let id = "d".repeat(64);
    let member = format!("member {id} task 868200");
    for value in [
        format!("BOXED_RESOURCE_IO: {ENOENT}; effectIssued=true\n"),
        format!("BOXED_RESOURCE_IO: {ENOENT}{EFFECT}\n"),
        format!("BOXED_RESOURCE_IO: {ESRCH}{EFFECT}\n"),
        located(ENOENT, "/proc/868200", &member, EFFECT),
        located(ENOENT, "/proc/868200/stat", &member, "; effectIssued=true"),
        located(
            ESRCH,
            "/proc/868200/cgroup",
            &format!("worker {id}"),
            EFFECT,
        ),
        located(
            ENOENT,
            &format!(
                "/sys/fs/cgroup/reverie.slice/reverie-box.slice/docker-{id}.scope/cgroup.threads"
            ),
            "box",
            EFFECT,
        ),
        located(
            ENOENT,
            "/proc/868200/stat",
            &member,
            "; confirmed=memory.high; effectIssued=true",
        ),
        located(
            ENOENT,
            "/proc/868200/stat",
            &member,
            "; confirmed=memory.high,cpu.weight; effectIssued=true",
        ),
        "BOXED_RESOURCE_PID_EXITED; effectIssued=false\n".into(),
        "BOXED_RESOURCE_PID_EXITED; confirmed=memory.high; effectIssued=true\n".into(),
    ] {
        assert_eq!(classify(&value), LostProcess, "{value:?}");
    }
}

#[test]
fn retains_closed_failure_classes_without_diagnostic_text() {
    assert_eq!(
        classify("BOXED_RESOURCE_DEADLINE; effectIssued=false\n"),
        Deadline
    );
    assert_eq!(
        classify("BOXED_RESOURCE_DEADLINE; confirmed=memory.high; effectIssued=true\n"),
        Deadline
    );
    for line in [
        "BOXED_RESOURCE_HARD_POLICY_MISMATCH; effectIssued=false\n",
        "BOXED_RESOURCE_PID_CHANGED; effectIssued=false\n",
        "BOXED_RESOURCE_PID_REPLACED; effectIssued=true\n",
        "BOXED_RESOURCE_LEAF_CHANGED; effectIssued=false\n",
        "BOXED_RESOURCE_FOREIGN_PID; effectIssued=false\n",
        "BOXED_RESOURCE_FOREIGN_CHILD; effectIssued=false\n",
        "BOXED_RESOURCE_WRITABLE_IDENTITY; effectIssued=false\n",
        "BOXED_RESOURCE_WRITE_READBACK; effectIssued=true\n",
        "BOXED_RESOURCE_FINAL_POLICY; confirmed=memory.high,cpu.weight; effectIssued=true\n",
        "BOXED_RESOURCE_ROOT_UID_REQUIRED; effectIssued=false\n",
        "BOXED_STORAGE_WRITABLE_IDENTITY; effectIssued=false\n",
    ] {
        assert_eq!(classify(line), Refused);
    }
    for line in [
        format!(
            "BOXED_RESOURCE_IO: {ENOENT}; BOXED_RESOURCE_CLOSE_UNCONFIRMED: [Os {{ code: 4, kind: Interrupted }}]; effectIssued=true\n"
        ),
        "BOXED_RESOURCE_CLOSE_UNCONFIRMED: [Os { code: 5 }]; effectIssued=true\n".into(),
        "BOXED_RESOURCE_PID_EXITED; BOXED_RESOURCE_CLOSE_UNCONFIRMED: []; effectIssued=false\n"
            .into(),
        "private\nBOXED_RESOURCE_CLOSE_UNCONFIRMED\ntrailing".into(),
    ] {
        assert_eq!(classify(&line), CloseUnconfirmed);
        assert_eq!(classify(&line).as_str(), "close-unconfirmed");
    }
}

#[test]
fn rejects_unbounded_or_unrelated_output_and_invalid_outcomes() {
    let id = "d".repeat(64);
    let member = format!("member {id}");
    let observed = format!("BOXED_RESOURCE_IO: {ENOENT}; effectIssued=true\n");
    for line in [
        "".into(),
        "\n".into(),
        "Error response from daemon: No such container\n".into(),
        "Killed\n".into(),
        observed.trim_end().into(),
        format!("{observed}extra\n"),
        format!("warning\n{observed}"),
        observed.replace("effectIssued=true", "effectIssued=maybe"),
        observed.replace("; effectIssued=true", ""),
        "BOXED_RESOURCE_IO: Permission denied (os error 13); effectIssued=false\n".into(),
        "BOXED_RESOURCE_IO: Input/output error (os error 5); effectIssued=true\n".into(),
        "BOXED_RESOURCE_IO: Device or resource busy (os error 16); effectIssued=true\n".into(),
        format!("BOXED_RESOURCE_IO: {ENOENT} (os error 2); effectIssued=true\n"),
        "BOXED_RESOURCE_PID_EXITED at /proc/7/stat; effectIssued=false\n".into(),
        "BOXED_RESOURCE_DEADLINE: later; effectIssued=false\n".into(),
        "BOXED_resource_policy; effectIssued=false\n".into(),
        "BOXED_RESOURCE_; effectIssued=false\n".into(),
        "BOXED_WORKER_CREDENTIAL_MISMATCH; effectIssued=false\n".into(),
        "BOXED_RESOURCE_PLATFORM_UNSUPPORTED\n".into(),
        format!("{}\n", "A".repeat(8193)),
        format!("{}BOXED_RESOURCE_CLOSE_UNCONFIRMED\n", " ".repeat(9000)),
    ] {
        assert_eq!(classify(&line), Unknown, "{line:?}");
    }
    for (path, subject) in [
        ("/run/reverie-worker-cgroup/memory.high", "leaf"),
        ("/run/reverie-worker-cgroup", "leaf"),
        ("/run/reverie-box-pool/cpu.weight", "pool"),
        ("/proc/7/stat", "leaf"),
        ("/etc/passwd", member.as_str()),
        ("proc/7/stat", member.as_str()),
        ("/proc/7 8/stat", member.as_str()),
        ("/proc/7/stat", &format!("member {}", id.to_uppercase())),
        ("/proc/7/stat", &format!("{member} task 0")),
        ("/proc/7/stat", &format!("owner {id}")),
    ] {
        assert_eq!(classify(&located(ENOENT, path, subject, EFFECT)), Unknown);
    }
    for malformed in [
        "; confirmed=../../etc; effectIssued=true",
        "; confirmed=; effectIssued=true",
    ] {
        assert_eq!(
            classify(&located(ENOENT, "/proc/7/stat", &member, malformed)),
            Unknown
        );
    }
}

#[test]
fn admits_only_bounded_read_probe_invocations() {
    let id = "d".repeat(64);
    let argv = [
        "exec",
        &id,
        "/bin/reverie-docker-resources",
        "probe-pool",
        "--box-id",
        &id,
        "--anchor-id",
        &id,
        "--anchor-pid",
        "100",
    ]
    .map(str::to_owned);
    assert!(is_read_only_probe(&argv));
    let mut worker = argv.clone();
    worker[3] = "probe-worker".to_owned();
    assert!(is_read_only_probe(&worker));
    assert!(!is_read_only_probe(&argv[..9]));
    for (index, value) in [
        (0, "container".to_owned()),
        (1, "F".repeat(64)),
        (2, "/bin/foreign-helper".to_owned()),
        (3, "configure-pool".to_owned()),
        (3, "configure-high".to_owned()),
        (3, "configure-memory-high".to_owned()),
        (3, "restore-pool".to_owned()),
        (3, "anchor".to_owned()),
        (9, "100\n101".to_owned()),
        (9, "100\r101".to_owned()),
        (9, "100\0".to_owned()),
        (9, "🔧".repeat(2049)),
    ] {
        let mut changed = argv.clone();
        changed[index] = value;
        assert!(!is_read_only_probe(&changed));
    }
    let mut more = argv.to_vec();
    more.resize(513, "value".to_owned());
    assert!(!is_read_only_probe(&more));
}

#[test]
fn reads_loss_only_from_a_single_complete_no_effect_probe_line() {
    let id = "a".repeat(64);
    let enoent = format!("BOXED_RESOURCE_IO: {ENOENT}{EFFECT}\n");
    let esrch = format!("BOXED_RESOURCE_IO: {ESRCH}{EFFECT}\n");
    let exited = "BOXED_RESOURCE_PID_EXITED; effectIssued=false\n";
    for line in [
        enoent.clone(),
        esrch.clone(),
        exited.into(),
        located(
            ENOENT,
            "/proc/868200/stat",
            &format!("member {id} task 868200"),
            EFFECT,
        ),
        format!("BOXED_RESOURCE_IO: {ENOENT} at /proc/868200{EFFECT}\n"),
        located(ESRCH, "/proc/100/cgroup", &format!("anchor {id}"), EFFECT),
        located(ESRCH, "/proc/43/stat", &format!("worker {id}"), EFFECT),
        located(
            ENOENT,
            &format!(
                "/sys/fs/cgroup/reverie.slice/reverie-box.slice/docker-{id}.scope/cgroup.threads"
            ),
            "box",
            EFFECT,
        ),
    ] {
        assert!(read_probe_lost_process(&line), "{line:?}");
    }
    for line in [
        enoent.replace("false", "true"),
        enoent.replace("; effectIssued", "; confirmed=memory.high; effectIssued"),
        enoent.trim_end().into(),
        format!("{enoent}extra\n"),
        exited.replace("false", "true"),
        enoent.replace("os error 2", "os error 3"),
        esrch.replace("os error 3", "os error 2"),
        located(ENOENT, "proc/7/stat", "box", EFFECT),
        located(ENOENT, "/proc/7 8/stat", "box", EFFECT),
        located(ENOENT, "/proc/7\n/stat", "box", EFFECT),
        located(ENOENT, "/proc/7/stat; effectIssued=false\nX", "box", EFFECT),
        located(
            ENOENT,
            "/run/reverie-worker-cgroup/memory.high",
            "leaf",
            EFFECT,
        ),
        located(ENOENT, "/run/reverie-box-pool/cpu.weight", "pool", EFFECT),
        located(
            ENOENT,
            "/proc/7/stat",
            &format!("member {}", "D".repeat(64)),
            EFFECT,
        ),
        located(
            ENOENT,
            "/proc/7/stat",
            &format!("member {}", "d".repeat(63)),
            EFFECT,
        ),
        located(
            ENOENT,
            "/proc/7/stat",
            &format!("member {id} task 0"),
            EFFECT,
        ),
        located(ENOENT, "/proc/7/stat", &format!("owner {id}"), EFFECT),
        located(ENOENT, "/proc/7/stat", "box) (box", EFFECT),
        located(
            "Permission denied (os error 13)",
            "/proc/7/stat",
            "box",
            EFFECT,
        ),
        located(
            "Input/output error (os error 5)",
            "/proc/7/stat",
            "box",
            EFFECT,
        ),
        "BOXED_RESOURCE_PID_EXITED at /proc/7/stat; effectIssued=false\n".into(),
        "BOXED_RESOURCE_FOREIGN_PID; effectIssued=false\n".into(),
    ] {
        assert!(!read_probe_lost_process(&line), "{line:?}");
    }
}
