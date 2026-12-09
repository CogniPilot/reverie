use super::*;

const OFFICE: &str = "10 1 0:30 / / rw - overlay overlay rw\n11 10 8:1 /private/data /instances/default rw - ext4 /dev/sda rw\n";
const WORKER: &str = "15 1 0:35 / / rw - overlay overlay rw\n";

#[test]
fn derives_physical_office_scope_and_detects_aliases_regardless_of_guest_path() {
    let table = mount_table(OFFICE).unwrap();
    let (row, scope) = office_scope(&table).unwrap();
    assert_eq!(scope, PosixPath::from_scalar_text("/private/data/console"));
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
            require_disjoint(row, &scope, &guest),
            Err(Error::Refused(EXPOSED))
        ));
    }
    let guest = mount_table(&format!(
        "{WORKER}16 15 8:1 /private/data/console-copy /elsewhere rw - ext4 /dev/sda rw\n"
    ))
    .unwrap();
    assert!(require_disjoint(row, &scope, &guest).is_ok());
}

#[test]
fn refuses_an_unproven_office_directory_or_opaque_nested_worker_mount() {
    assert!(office_scope(&mount_table(WORKER).unwrap()).is_err());
    let shadowed = mount_table(&format!(
        "{OFFICE}12 11 0:31 / /instances/default/console/subdir rw - tmpfs tmpfs rw\n"
    ))
    .unwrap();
    assert!(office_scope(&shadowed).is_err());
    let table = mount_table(OFFICE).unwrap();
    let (row, scope) = office_scope(&table).unwrap();
    let guest = mount_table(&format!(
        "{WORKER}16 15 0:41 / /overlay-with-unknown-backing rw - overlay overlay rw\n"
    ))
    .unwrap();
    assert!(require_disjoint(row, &scope, &guest).is_err());
}

#[test]
fn rejects_duplicate_zero_and_unknown_process_claims() {
    let valid = r#"{"version":1,"purpose":"reverie-boxed-goal-mounts-v1","office":{"pid":11,"startTicks":23},"workers":[{"pid":29,"startTicks":31}]}"#;
    assert!(Request::read(valid.as_bytes()).is_ok());
    for altered in [
        valid.replace("29", "11"),
        valid.replace("23", "0"),
        valid.replace("\"workers\":", "\"path\":\"/other\",\"workers\":"),
    ] {
        assert!(Request::read(altered.as_bytes()).is_err());
    }
}
