use super::*;

const OFFICE: &str = "10 1 0:30 / / rw - overlay overlay rw\n11 10 8:1 /private/data /instances/default rw - ext4 /dev/sda rw\n";
const WORKER: &str = "15 1 0:35 / / rw - overlay overlay rw\n";

fn private_proc() -> MountDevice {
    MountDevice::from_native(0, 11)
}

fn storage_scope(table: &MountTable) -> Result<PhysicalScope<'_>> {
    office_scope(table, OFFICE_NAMESPACE, &["ext4", "xfs"])
}

#[test]
fn derives_physical_office_scope_and_detects_aliases_regardless_of_guest_path() {
    let table = mount_table(OFFICE).unwrap();
    let scopes = [storage_scope(&table).unwrap()];
    assert_eq!(
        scopes[0].root,
        PosixPath::from_scalar_text("/private/data/console")
    );
    for exposed in [
        "/private",
        "/private/data/console",
        "/private/data/console/company.json",
    ] {
        let guest = mount_table(&format!(
            "{WORKER}16 15 8:1 {exposed} /elsewhere ro - ext4 /dev/sda ro\n"
        ))
        .unwrap();
        assert!(matches!(
            require_disjoint(&scopes, &guest, &private_proc()),
            Err(Error::Refused(EXPOSED))
        ));
    }
    let guest = mount_table(&format!(
        "{WORKER}16 15 8:1 /private/data/console-copy /elsewhere rw - ext4 /dev/sda rw\n"
    ))
    .unwrap();
    assert!(require_disjoint(&scopes, &guest, &private_proc()).is_ok());
}

#[test]
fn refuses_an_engine_socket_alias_on_a_distinct_tmpfs_device() {
    let table = mount_table(&format!(
        "{OFFICE}12 10 0:45 /docker.sock /run/reverie-engine/docker.sock rw - tmpfs tmpfs rw\n"
    ))
    .unwrap();
    let scopes = [
        storage_scope(&table).unwrap(),
        office_scope(&table, OFFICE_ENGINE, &["tmpfs"]).unwrap(),
    ];
    for alias in ["/", "/docker.sock"] {
        let guest = mount_table(&format!(
            "{WORKER}16 15 0:45 {alias} /renamed ro - tmpfs tmpfs ro\n"
        ))
        .unwrap();
        assert!(matches!(
            require_disjoint(&scopes, &guest, &private_proc()),
            Err(Error::Refused(EXPOSED))
        ));
    }
    let unrelated = mount_table(&format!(
        "{WORKER}16 15 0:45 /worker-tmp /renamed rw - tmpfs tmpfs rw\n"
    ))
    .unwrap();
    assert!(require_disjoint(&scopes, &unrelated, &private_proc()).is_ok());
}

#[test]
fn refuses_an_unproven_office_directory_or_opaque_nested_worker_mount() {
    assert!(storage_scope(&mount_table(WORKER).unwrap()).is_err());
    let shadowed = mount_table(&format!(
        "{OFFICE}12 11 0:31 / /instances/default/console/subdir rw - tmpfs tmpfs rw\n"
    ))
    .unwrap();
    assert!(storage_scope(&shadowed).is_err());
    let table = mount_table(OFFICE).unwrap();
    let scopes = [storage_scope(&table).unwrap()];
    let guest = mount_table(&format!(
        "{WORKER}16 15 0:41 / /overlay-with-unknown-backing rw - overlay overlay rw\n"
    ))
    .unwrap();
    assert!(require_disjoint(&scopes, &guest, &private_proc()).is_err());
}

#[test]
fn refuses_a_second_procfs_even_if_mounted_read_only() {
    let table = mount_table(OFFICE).unwrap();
    let scopes = [storage_scope(&table).unwrap()];
    let guest = mount_table(&format!(
        "{WORKER}16 15 0:11 / /proc ro - proc proc ro\n17 15 0:12 / /host-procs ro - proc proc ro\n"
    ))
    .unwrap();
    assert!(matches!(
        require_disjoint(&scopes, &guest, &private_proc()),
        Err(Error::Refused(EXPOSED))
    ));
}

#[test]
fn rejects_duplicate_zero_and_unknown_process_claims() {
    let office = "a".repeat(64);
    let worker = "b".repeat(64);
    let valid = format!(
        r#"{{"version":{VERSION},"purpose":"{PROTOCOL}","office":{{"pid":11,"containerId":"{office}","startTicks":23}},"workers":[{{"pid":29,"containerId":"{worker}","startTicks":31}}]}}"#
    );
    assert!(Request::read(valid.as_bytes()).is_ok());
    for altered in [
        valid.replace("29", "11"),
        valid.replace("23", "0"),
        valid.replace(&worker, &office),
        valid.replace(&worker, "short"),
        valid.replace("\"workers\":", "\"path\":\"/other\",\"workers\":"),
    ] {
        assert!(Request::read(altered.as_bytes()).is_err());
    }
}

#[test]
fn binds_the_host_pid_to_the_exact_systemd_docker_scope() {
    let id = "a".repeat(64);
    let scope = format!("0::/some.slice/docker-{id}.scope\n");
    assert!(belongs_to_container(&scope, &id));
    assert!(!belongs_to_container(&scope, &"b".repeat(64)));
    assert!(!belongs_to_container(
        &scope.replace(".scope", ".scope/child"),
        &id
    ));
    assert!(!belongs_to_container(&format!("0::/other\n{scope}"), &id));
}
