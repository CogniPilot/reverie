use super::*;
use reverie_host::deployment_snapshot::RehearsalObservation;

fn report_fixture(history: &History, root: &Path) -> RehearsalObservation {
    let active = &history.f.operation;
    ready(active);
    let original = &history.operations[2];
    let snapshot = json!({
        "sha256":"a".repeat(64), "manifestSHA256":"b".repeat(64),
        "entries":2, "regularBytes":5
    });
    for op in [active, original] {
        op.record("snapshot", &snapshot).unwrap();
    }
    let info = fs::metadata(root).unwrap();
    original
        .record_rehearsal_root(root, (info.dev() + 1, info.ino()))
        .unwrap();
    let copy = private_directory(root.join("rehearsal").to_str().unwrap());
    let metadata = fs::metadata(&copy).unwrap();
    fs::create_dir(copy.join("console")).unwrap();
    fs::write(copy.join("console/data"), b"proof").unwrap();
    let report = history.f.service.prune_deployments(true, 2).unwrap();
    assert_eq!(report["success"], true);
    assert!(!archived(original));
    assert!(copy.is_dir());
    RehearsalObservation {
        root: (info.dev(), info.ino()),
        copy: (metadata.dev(), metadata.ino()),
        entries: 2,
        regular_bytes: 5,
        manifest_sha256: "b".repeat(64),
    }
}

fn simulate_renumbering(history: &mut [Operation], witness: &Path) {
    let info = fs::metadata(witness).unwrap();
    // Model two recorded bind observations of the same independent directory.
    for (index, offset) in [(0, 0), (3, 1)] {
        history[index].plan.bind_identities.push(
            serde_json::from_value(json!({
                "path":witness, "device":info.dev() + offset, "inode":info.ino(),
                "mode":info.mode(), "uid":info.uid(), "gid":info.gid(), "file_generation":null,
            }))
            .unwrap(),
        );
    }
}

#[test]
fn renumbering_requires_independent_evidence_and_leaves_the_copy_alone() {
    namespace(
        "retained::renumbering_requires_independent_evidence_and_leaves_the_copy_alone",
        || {
            let h = history();
            let root = private_directory("/tmp/old-extraction");
            let witness = private_directory("/tmp/shared-bind");
            let mut copy = report_fixture(&h, &root);
            let (mut records, end) = h.f.service.claim_history().unwrap();
            assert!(end.is_none());
            let id = &h.operations[2].plan.operation;
            for op in [&h.f.operation, &h.operations[0], &h.operations[2]] {
                assert!(inspection::select(&records, &op.plan.operation).is_err());
            }
            simulate_renumbering(&mut records, &witness);
            let selected = inspection::select(&records, id).unwrap();
            let result = selected.report(&copy).unwrap();
            assert_eq!(result["matched"], true);
            assert_eq!(result["removed"], false);
            copy.manifest_sha256 = "c".repeat(64);
            assert!(selected.report(&copy).is_err());
            copy.manifest_sha256 = "b".repeat(64);
            copy.entries += 1;
            assert!(selected.report(&copy).is_err());
            copy.entries -= 1;
            copy.regular_bytes += 1;
            assert!(selected.report(&copy).is_err());
            fs::set_permissions(&witness, fs::Permissions::from_mode(0o750)).unwrap();
            assert!(inspection::select(&records, id).is_err());
            fs::set_permissions(&witness, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(inspection::select(&records, id).is_ok());
            h.operations[0]
                .record_rehearsal_root(&root, copy.root)
                .unwrap();
            assert!(inspection::select(&records, id).is_err());
            assert_eq!(
                fs::read(root.join("rehearsal/console/data")).unwrap(),
                b"proof"
            );
            h.f.close();
        },
    );
}
