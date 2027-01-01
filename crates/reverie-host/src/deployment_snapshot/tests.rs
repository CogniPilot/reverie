use super::*;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, FileTimes},
    os::unix::{
        ffi::OsStringExt,
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    },
    time::{Duration, SystemTime},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).unwrap();
        let name: String = random.iter().map(|value| format!("{value:02x}")).collect();
        let path = std::env::temp_dir().join(format!("reverie-snapshot-{name}"));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(path.join("console")).unwrap();
        Self(path)
    }
    fn end(&self) -> Instant {
        Instant::now() + Duration::from_secs(60)
    }
    fn destination(&self) -> PathBuf {
        self.0.join("output").join("snapshot")
    }
    fn output(&self) {
        fs::create_dir(self.0.join("output")).unwrap();
        fs::set_permissions(self.0.join("output"), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn source(&self) -> PathBuf {
        self.0.join("source")
    }
    fn separate(&self) {
        fs::create_dir(self.source()).unwrap();
        fs::rename(self.0.join("console"), self.source().join("console")).unwrap();
        self.output();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn tool(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|path| path.join(name))
        .find(|path| path.is_file())
        .map(|path| fs::canonicalize(path).unwrap())
        .unwrap_or_else(|| panic!("owning snapshot test requires installed {name}"))
}
fn tools() -> SnapshotTools {
    SnapshotTools::capture_installed(&tool("tar"), &tool("getfattr"), &tool("getfacl")).unwrap()
}
fn fixture_command(name: &str, args: &[&OsStr]) {
    assert!(
        std::process::Command::new(tool(name))
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn archive_digest_preserves_the_shared_reader_position() {
    use std::io::{Read, Seek, SeekFrom};
    let fixture = Fixture::new();
    let path = fixture.0.join("archive");
    fs::write(&path, b"abc").unwrap();
    let file = File::open(path).unwrap();
    let mut reader = file.try_clone().unwrap();
    reader.seek(SeekFrom::Start(1)).unwrap();
    assert_eq!(
        manifest::file_digest(&file, fixture.end()).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let mut remaining = Vec::new();
    reader.read_to_end(&mut remaining).unwrap();
    assert_eq!(remaining, b"bc");
}

#[test]
fn complete_owned_copy_restores_bytes_modes_acl_xattrs_hardlinks_and_symlinks() {
    let fixture = Fixture::new();
    fixture.separate();
    let console = fixture.source().join("console");
    fs::create_dir(console.join("accounts")).unwrap();
    let file = console.join("accounts/unknown.extension");
    fs::write(&file, [0, 255, 42, 0]).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_times(
            FileTimes::new()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789)),
        )
        .unwrap();
    fs::hard_link(&file, console.join("accounts/hardlink")).unwrap();
    symlink("unknown.extension", console.join("accounts/link")).unwrap();
    fs::hard_link(
        console.join("accounts/link"),
        console.join("accounts/link-alias"),
    )
    .unwrap();
    fs::write(
        console.join(OsString::from_vec(vec![b'x', 0xff])),
        b"non-UTF8 filename",
    )
    .unwrap();
    fixture_command(
        "setfattr",
        &[
            OsStr::new("-n"),
            OsStr::new("user.snapshot"),
            OsStr::new("-v"),
            OsStr::new("0x0001ff"),
            file.as_os_str(),
        ],
    );
    fixture_command(
        "setfacl",
        &[
            OsStr::new("-m"),
            OsStr::new("u:12345:r--"),
            file.as_os_str(),
        ],
    );
    let mut snapshot = tools()
        .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
        .unwrap();
    assert!(snapshot.entry_count() >= 7);
    snapshot.rehearse(fixture.end()).unwrap();
    assert!(snapshot.restore_rehearsed());
    assert_eq!(
        fs::read(
            fixture
                .destination()
                .join("rehearsal/console/accounts/unknown.extension")
        )
        .unwrap(),
        [0, 255, 42, 0]
    );
    assert_eq!(snapshot.scope_note(), SCOPE_NOTE);
    snapshot.close().unwrap();
}

#[test]
fn capture_and_rehearsal_preserve_sparse_file_holes() {
    use std::os::unix::fs::{FileExt, MetadataExt};

    let fixture = Fixture::new();
    fixture.separate();
    let path = fixture.source().join("console/sparse");
    let length = 8 << 20;
    let file = File::create_new(path).unwrap();
    file.write_all_at(b"start", 0).unwrap();
    file.write_all_at(b"end", length - 3).unwrap();
    drop(file);

    let mut snapshot = tools()
        .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
        .unwrap();
    assert!(fs::metadata(snapshot.archive_path()).unwrap().len() < length / 2);
    snapshot.rehearse(fixture.end()).unwrap();
    let restored = fs::metadata(fixture.destination().join("rehearsal/console/sparse")).unwrap();
    assert_eq!(restored.len(), length);
    assert!(restored.blocks() * 512 < length / 2);
    snapshot.close().unwrap();
}

#[test]
fn source_content_and_archive_replacement_are_refusals() {
    let fixture = Fixture::new();
    fixture.separate();
    fs::write(fixture.source().join("console/data"), b"old").unwrap();
    let mut snapshot = tools()
        .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
        .unwrap();
    fs::write(fixture.source().join("console/data"), b"new").unwrap();
    assert!(snapshot.verify_source(fixture.end()).is_err());
    fs::rename(
        snapshot.archive_path(),
        fixture.destination().join("original.tar"),
    )
    .unwrap();
    fs::write(snapshot.archive_path(), b"foreign").unwrap();
    assert!(snapshot.rehearse(fixture.end()).is_err());
    assert_eq!(fs::read(snapshot.archive_path()).unwrap(), b"foreign");
    snapshot.close().unwrap();
}

#[test]
fn occupied_destination_and_source_overlap_preserve_existing_entries() {
    let fixture = Fixture::new();
    fixture.separate();
    fs::create_dir(fixture.destination()).unwrap();
    fs::write(fixture.destination().join("foreign"), b"keep").unwrap();
    assert!(
        tools()
            .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
            .is_err()
    );
    assert_eq!(
        fs::read(fixture.destination().join("foreign")).unwrap(),
        b"keep"
    );
    assert!(
        tools()
            .capture_console(
                &fixture.source(),
                &fixture.source().join("console/snapshot"),
                fixture.end()
            )
            .is_err()
    );
    assert!(!fixture.source().join("console/snapshot").exists());
}

#[test]
fn external_hardlinks_and_special_files_are_not_silently_omitted() {
    let fixture = Fixture::new();
    fixture.separate();
    let file = fixture.source().join("console/linked");
    fs::write(&file, b"value").unwrap();
    fs::hard_link(&file, fixture.0.join("outside")).unwrap();
    let error = tools()
        .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
        .err()
        .unwrap();
    assert_eq!(error.code(), "SNAPSHOT_EXTERNAL_HARDLINK");
    fs::remove_file(file).unwrap();
    let listener = UnixListener::bind(fixture.source().join("console/socket")).unwrap();
    let error = tools()
        .capture_console(
            &fixture.source(),
            &fixture.0.join("output/second"),
            fixture.end(),
        )
        .err()
        .unwrap();
    assert_eq!(error.code(), "SNAPSHOT_UNSUPPORTED_FILE_TYPE");
    drop(listener);
}

#[test]
fn observed_directory_rebind_and_expired_capture_refuse() {
    let fixture = Fixture::new();
    fixture.separate();
    let observed = ObservedDirectory::capture(&fixture.source()).unwrap();
    fs::rename(fixture.source(), fixture.0.join("original")).unwrap();
    fs::create_dir(fixture.source()).unwrap();
    assert!(observed.verify().is_err());
    observed.close().unwrap();
    let error = tools()
        .capture_console(&fixture.source(), &fixture.destination(), Instant::now())
        .err()
        .unwrap();
    assert_eq!(error.code(), "SNAPSHOT_DEADLINE");
    assert!(!fixture.destination().exists());
}

#[test]
fn observed_files_retain_entries_and_ancestors_and_refuse_special_types() {
    let fixture = Fixture::new();
    fixture.separate();
    let file = fixture.source().join("console/passwd");
    fs::write(&file, b"owned").unwrap();
    let observed = ObservedPath::capture(&file).unwrap();
    observed.verify().unwrap();
    let identity = observed.identity();
    fs::rename(fixture.source(), fixture.0.join("old-parent")).unwrap();
    fs::create_dir(fixture.source()).unwrap();
    fs::rename(
        fixture.0.join("old-parent/console"),
        fixture.source().join("console"),
    )
    .unwrap();
    use std::os::unix::fs::MetadataExt;
    let info = fs::metadata(&file).unwrap();
    assert_eq!(identity, (info.dev(), info.ino()));
    assert_eq!(
        observed.verify().unwrap_err().code(),
        "SNAPSHOT_ANCESTOR_CHANGED"
    );
    observed.close().unwrap();
    let observed = ObservedPath::capture(&file).unwrap();
    fs::write(&file, b"changed").unwrap();
    assert!(observed.verify().is_err());
    observed.close().unwrap();
    let _listener = UnixListener::bind(fixture.source().join("console/socket")).unwrap();
    assert_eq!(
        ObservedPath::capture(&fixture.source().join("console/socket"))
            .err()
            .unwrap()
            .code(),
        "SNAPSHOT_BIND_TYPE"
    );
}

#[test]
fn ambiguous_xattr_dump_cannot_forge_verified_values() {
    let fixture = Fixture::new();
    fixture.separate();
    let file = fixture.source().join("console/data");
    fs::write(&file, b"owned").unwrap();
    fixture_command(
        "setfattr",
        &[
            OsStr::new("-n"),
            OsStr::new("user.spoof=0x01\nuser.other"),
            OsStr::new("-v"),
            OsStr::new("0x02"),
            file.as_os_str(),
        ],
    );
    assert!(
        tools()
            .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
            .is_err()
    );
}

#[test]
fn separate_rehearsal_root_retains_the_archive_in_the_operation() {
    let fixture = Fixture::new();
    fixture.separate();
    let root = fixture.0.join("restore");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let selected = RehearsalRoot::open(
        &root,
        &fixture.source(),
        fixture.destination().parent().unwrap(),
        fixture.end(),
    )
    .unwrap();
    fs::write(fixture.source().join("console/hello"), b"hello").unwrap();
    let mut snapshot = tools()
        .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
        .unwrap();
    snapshot
        .rehearse_at(Some(&selected), fixture.end())
        .unwrap();
    assert!(snapshot.restore_rehearsed());
    assert!(fixture.destination().join("console.tar").is_file());
    assert!(!fixture.destination().join("rehearsal").exists());
    assert_eq!(
        fs::read(root.join("rehearsal/console/hello")).unwrap(),
        b"hello"
    );
    selected.close().unwrap();
    snapshot.close().unwrap();
    assert!(
        RehearsalRoot::open(
            &root,
            &fixture.source(),
            fixture.destination().parent().unwrap(),
            fixture.end()
        )
        .is_err()
    );
}

#[test]
fn retained_inspection_matches_the_snapshot_and_refuses_extra_or_replaced_storage() {
    let fixture = Fixture::new();
    fixture.separate();
    let source = fixture.source();
    fs::write(source.join("console/original"), b"before").unwrap();
    let root = fixture.0.join("restore");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let pinned = RehearsalRoot::open(
        &root,
        &source,
        fixture.destination().parent().unwrap(),
        fixture.end(),
    )
    .unwrap();
    let tools = tools();
    let mut snapshot = tools
        .capture_console(&source, &fixture.destination(), fixture.end())
        .unwrap();
    snapshot.rehearse_at(Some(&pinned), fixture.end()).unwrap();
    let identity = pinned.identity();
    let digest = snapshot.manifest_sha256();
    let inspect = || tools.inspect_rehearsal(&root, identity, &[&source], fixture.end());
    let matched = inspect().unwrap();
    assert_eq!(matched.manifest_sha256, digest);
    assert_eq!(matched.entries, snapshot.entry_count());
    assert_eq!(matched.regular_bytes, snapshot.regular_bytes());
    assert!(
        tools
            .inspect_rehearsal(&root, identity, &[&fixture.0], fixture.end())
            .is_err()
    );
    assert!(
        tools
            .inspect_rehearsal(&root, (identity.0, 0), &[&source], fixture.end())
            .is_err()
    );
    pinned.close().unwrap();
    snapshot.close().unwrap();

    let copy = root.join("rehearsal/console/original");
    fs::write(&copy, b"change").unwrap();
    assert_ne!(inspect().unwrap().manifest_sha256, digest);
    for extra in ["snapshot", "rehearsal/unrelated"] {
        let extra = root.join(extra);
        fs::write(&extra, b"keep").unwrap();
        assert_eq!(
            inspect().err().unwrap().code(),
            "SNAPSHOT_REHEARSAL_CONTENTS"
        );
        assert_eq!(fs::read(&extra).unwrap(), b"keep");
        fs::remove_file(extra).unwrap();
    }
    fs::hard_link(&copy, fixture.0.join("outside")).unwrap();
    assert_eq!(
        inspect().err().unwrap().code(),
        "SNAPSHOT_EXTERNAL_HARDLINK"
    );
    fs::rename(&root, fixture.0.join("moved")).unwrap();
    symlink(fixture.0.join("moved"), &root).unwrap();
    assert_eq!(inspect().err().unwrap().code(), "SNAPSHOT_REHEARSAL_ROOT");
    assert_eq!(fs::read(&copy).unwrap(), b"change");
}

#[test]
fn separate_rehearsal_requires_private_disjoint_storage() {
    let fixture = Fixture::new();
    fixture.separate();
    let root = fixture.0.join("restore");
    fs::create_dir(&root).unwrap();
    let open = |path: &Path| {
        RehearsalRoot::open(
            path,
            &fixture.source(),
            fixture.destination().parent().unwrap(),
            fixture.end(),
        )
    };
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        open(&root).err().unwrap().code(),
        "SNAPSHOT_DESTINATION_CUSTODY"
    );
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let alias = fixture.0.join("alias");
    symlink(&root, &alias).unwrap();
    assert_eq!(
        open(&alias).err().unwrap().code(),
        "SNAPSHOT_REHEARSAL_ROOT"
    );
    let nested = fixture.source().join("private");
    fs::create_dir(&nested).unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(open(&nested).err().unwrap().code(), "SNAPSHOT_MOUNT_ALIAS");
}

#[test]
fn a_staged_archive_rechecks_the_source_before_extracting() {
    let fixture = Fixture::new();
    fixture.separate();
    let path = fixture.source().join("console/example");
    fs::write(&path, b"first").unwrap();
    let stage = tools()
        .stage_console(&fixture.source(), &fixture.destination(), fixture.end())
        .unwrap();
    fs::write(path, b"later").unwrap();
    assert_eq!(
        stage.rehearse(None, fixture.end()).err().unwrap().code(),
        "SNAPSHOT_SOURCE_CHANGED"
    );
    assert!(!fixture.destination().join("rehearsal").exists());
}

#[test]
fn compressed_backup_verifies_the_rehearsed_raw_archive_on_separate_storage() {
    use std::io::Read;
    let fixture = Fixture::new();
    fixture.separate();
    let staging = fixture.0.join("staging");
    fs::create_dir(&staging).unwrap();
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).unwrap();
    let selected = RehearsalRoot::open(
        &staging,
        &fixture.source(),
        fixture.destination().parent().unwrap(),
        fixture.end(),
    )
    .unwrap();
    fs::write(fixture.source().join("console/example"), vec![b'A'; 65536]).unwrap();
    let mut snapshot = selected
        .capture(&tools(), &fixture.source(), fixture.end())
        .unwrap();
    assert!(
        snapshot
            .compressed_copy(&fixture.destination(), fixture.end())
            .is_err()
    );
    snapshot.rehearse(fixture.end()).unwrap();
    let (path, compressed_sha) = snapshot
        .compressed_copy(&fixture.destination(), fixture.end())
        .unwrap();
    let bytes = fs::read(&path).unwrap();
    let mut decoded = Vec::new();
    flate2::read::MultiGzDecoder::new(&bytes[..])
        .read_to_end(&mut decoded)
        .unwrap();
    assert_eq!(decoded, fs::read(snapshot.archive_path()).unwrap());
    assert!(bytes.len() < decoded.len());
    assert_eq!(
        compressed_sha,
        manifest::file_digest(&File::open(path).unwrap(), fixture.end()).unwrap()
    );
    assert!(
        snapshot
            .compressed_copy(&fixture.destination(), fixture.end())
            .is_err()
    );
    snapshot.close().unwrap();
    selected.close().unwrap();
}

#[test]
fn a_live_console_is_sized_and_admitted_without_creating_anything() {
    let fixture = Fixture::new();
    fixture.separate();
    let console = fixture.source().join("console");
    fs::write(console.join("first"), vec![7; 1000]).unwrap();
    fs::create_dir(console.join("nested")).unwrap();
    fs::write(console.join("nested/second"), vec![9; 24]).unwrap();
    symlink("first", console.join("link")).unwrap();
    let estimate = estimate_console(&fixture.source(), fixture.end()).unwrap();
    assert_eq!(estimate.entries(), 5);
    assert_eq!(estimate.regular_bytes(), 1024);
    assert_eq!(
        estimate.stopped_write_bytes(),
        estimate.archive_bytes() + estimate.rehearsal_bytes()
    );
    assert!(estimate.stopped_read_bytes() > estimate.stopped_write_bytes());
    admit_console(&fixture.source(), &fixture.destination(), fixture.end()).unwrap();
    assert!(!fixture.destination().exists());
    // The verified copy that follows fits what was planned for it.
    let mut snapshot = tools()
        .capture_console(&fixture.source(), &fixture.destination(), fixture.end())
        .unwrap();
    assert_eq!(snapshot.regular_bytes(), estimate.regular_bytes());
    assert_eq!(snapshot.entry_count() as u64, estimate.entries());
    assert!(fs::metadata(snapshot.archive_path()).unwrap().len() <= estimate.archive_bytes());
    snapshot.rehearse(fixture.end()).unwrap();
    snapshot.close().unwrap();
}

#[test]
fn admission_refuses_first_what_staging_would_refuse_after_the_stop() {
    let fixture = Fixture::new();
    fixture.separate();
    let admit = |destination: &Path| {
        admit_console(&fixture.source(), destination, fixture.end())
            .err()
            .map(|error| error.code())
    };
    assert_eq!(admit(&fixture.destination()), None);
    assert_eq!(
        admit(&fixture.source().join("console/snapshot")),
        Some("SNAPSHOT_OVERLAP")
    );
    fs::create_dir(fixture.destination()).unwrap();
    assert_eq!(
        admit(&fixture.destination()),
        Some("SNAPSHOT_DESTINATION_OCCUPIED")
    );
    fs::remove_dir(fixture.destination()).unwrap();
    let output = fixture.0.join("output");
    fs::set_permissions(&output, fs::Permissions::from_mode(0o770)).unwrap();
    assert_eq!(
        admit(&fixture.destination()),
        Some("SNAPSHOT_DESTINATION_CUSTODY")
    );
    fs::set_permissions(&output, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        admit_console(&fixture.source(), &fixture.destination(), Instant::now())
            .unwrap_err()
            .code(),
        "SNAPSHOT_DEADLINE"
    );
    fs::remove_dir(fixture.source().join("console")).unwrap();
    assert!(admit(&fixture.destination()).is_some());
    assert!(estimate_console(&fixture.source(), fixture.end()).is_err());
    assert!(!fixture.destination().exists());
    fs::create_dir(fixture.source().join("console")).unwrap();
}

#[test]
fn the_estimate_refuses_a_console_deeper_than_the_capture_allows() {
    let fixture = Fixture::new();
    fixture.separate();
    let mut path = fixture.source().join("console");
    for _ in 0..manifest::MAX_DEPTH {
        path.push("d");
        fs::create_dir(&path).unwrap();
    }
    assert_eq!(
        estimate_console(&fixture.source(), fixture.end())
            .unwrap_err()
            .code(),
        "SNAPSHOT_DEPTH_BOUND"
    );
}

#[test]
fn a_missing_or_relative_rehearsal_root_is_named_before_anything_stops() {
    let fixture = Fixture::new();
    fixture.separate();
    let open = |path: &Path| {
        RehearsalRoot::open(
            path,
            &fixture.source(),
            fixture.destination().parent().unwrap(),
            fixture.end(),
        )
        .err()
        .map(|error| error.code())
    };
    assert_eq!(
        open(&fixture.0.join("never-created")),
        Some("SNAPSHOT_REHEARSAL_ROOT_MISSING")
    );
    assert_eq!(
        open(Path::new("relative/root")),
        Some("SNAPSHOT_REHEARSAL_ROOT")
    );
    let file = fixture.0.join("file");
    fs::write(&file, b"not a directory").unwrap();
    assert_eq!(open(&file), Some("SNAPSHOT_REHEARSAL_ROOT"));
    let root = fixture.0.join("restore");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let selected = RehearsalRoot::open(
        &root,
        &fixture.source(),
        fixture.destination().parent().unwrap(),
        fixture.end(),
    )
    .unwrap();
    use std::os::unix::fs::MetadataExt;
    let info = fs::metadata(&root).unwrap();
    assert_eq!(selected.identity(), (info.dev(), info.ino()));
    assert_eq!(selected.path(), fs::canonicalize(&root).unwrap());
    selected.close().unwrap();
}

struct Live {
    fixture: Fixture,
    rehearsal: RehearsalRoot,
}
impl Live {
    fn new() -> Self {
        let fixture = Fixture::new();
        fixture.separate();
        let selected = fixture.0.join("rehearsal-root");
        fs::create_dir(&selected).unwrap();
        fs::set_permissions(&selected, fs::Permissions::from_mode(0o700)).unwrap();
        let rehearsal = RehearsalRoot::open(
            &selected,
            &fixture.source(),
            &fixture.0.join("output"),
            fixture.end(),
        )
        .unwrap();
        Self { fixture, rehearsal }
    }
    fn console(&self) -> PathBuf {
        self.fixture.source().join("console")
    }
    /// Every entry of a fixture is new; a window of zero settles those written
    /// before the capture.
    fn capture(&self, settled_seconds: i64) -> LiveBase {
        LiveBase::capture_settling(
            &tools(),
            (&self.fixture.source(), Some(&self.fixture.destination())),
            &self.rehearsal,
            settled_seconds,
            self.fixture.end(),
        )
        .unwrap()
    }
    fn copy(&self) -> PathBuf {
        self.rehearsal.path().join("rehearsal/console")
    }
}

#[test]
fn a_live_base_finishes_with_what_changed_before_the_stop() {
    let live = Live::new();
    let console = live.console();
    fs::create_dir_all(console.join("accounts/gone")).unwrap();
    fs::write(console.join("accounts/kept"), b"kept").unwrap();
    fs::write(console.join("accounts/edited"), b"before").unwrap();
    fs::write(console.join("accounts/becomes-directory"), b"file").unwrap();
    fs::write(console.join("accounts/gone/file"), b"gone").unwrap();
    fs::write(console.join("linked"), b"one").unwrap();
    fs::hard_link(console.join("linked"), console.join("alias")).unwrap();
    symlink("kept", console.join("accounts/link")).unwrap();
    let base = live.capture(0);

    fs::write(console.join("accounts/edited"), b"after!").unwrap();
    fs::set_permissions(
        console.join("accounts/kept"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::remove_file(console.join("accounts/becomes-directory")).unwrap();
    fs::create_dir(console.join("accounts/becomes-directory")).unwrap();
    fs::write(console.join("accounts/becomes-directory/new"), b"new").unwrap();
    fs::remove_dir_all(console.join("accounts/gone")).unwrap();
    fs::remove_file(console.join("alias")).unwrap();
    fs::write(console.join("linked"), b"two").unwrap();
    let pending = base.pending(live.fixture.end()).unwrap();
    assert_eq!(pending.bytes, 6 + 4 + 3 + 3, "only what changed");

    let done = base.finish(live.fixture.end()).unwrap();
    let read = |name: &str| fs::read(live.copy().join(name)).unwrap();
    assert_eq!(read("accounts/edited"), b"after!");
    assert_eq!(read("accounts/becomes-directory/new"), b"new");
    assert_eq!(read("linked"), b"two");
    assert!(!live.copy().join("accounts/gone").exists());
    assert!(!live.copy().join("alias").exists());
    let mode = fs::metadata(live.copy().join("accounts/kept")).unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
    assert!(done.base.is_file() && done.delta.is_file() && done.removed.is_file());
    assert_eq!(done.base_sha256.len(), 64);
    assert_eq!(
        done.delta_sha256,
        manifest::file_digest(&File::open(done.delta).unwrap(), live.fixture.end()).unwrap(),
    );
    assert!(done.read_after_stop < done.entries);
}

#[test]
fn a_live_backup_on_the_rehearsal_disk_keeps_verified_archives_beside_the_copy() {
    let live = Live::new();
    let file = live.console().join("account");
    fs::write(&file, b"before").unwrap();
    let base = LiveBase::capture_on_rehearsal_disk(
        &tools(),
        &live.fixture.source(),
        &live.rehearsal,
        live.fixture.end(),
    )
    .unwrap();
    fs::write(file, b"after").unwrap();
    let verified = base.finish(live.fixture.end()).unwrap();
    let archive = live.rehearsal.path().join("snapshot");
    assert_eq!(verified.base, archive.join("base.tar"));
    assert_eq!(verified.delta, archive.join("delta.tar"));
    assert_eq!(verified.removed, archive.join("removed"));
    for path in [verified.base, verified.delta, verified.removed] {
        let info = fs::symlink_metadata(path).unwrap();
        assert!(info.is_file());
        assert_eq!(info.permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(fs::read(live.copy().join("account")).unwrap(), b"after");
    assert!(!live.fixture.destination().exists());
    live.rehearsal.close().unwrap();
}

#[test]
fn settled_entries_are_not_read_again_and_an_edit_behind_an_old_time_is() {
    let live = Live::new();
    let console = live.console();
    fs::write(console.join("a"), b"aaaa").unwrap();
    let source = SnapshotSource::observe(&live.fixture.source()).unwrap();
    let output = Arc::new(Directory::create(&live.fixture.destination()).unwrap());
    let capture = |known: Option<&manifest::Known>| {
        Manifest::capture_reusing(&source.root, &output, &tools().0, known, live.fixture.end())
            .unwrap()
    };
    let first = capture(None);
    let known = first.known();
    assert_eq!(capture(Some(&known)).changed(&known).count(), 0);
    // Same size and modification time: only the change time tells.
    let kept = fs::metadata(console.join("a")).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    fs::write(console.join("a"), b"bbbb").unwrap();
    File::options()
        .write(true)
        .open(console.join("a"))
        .unwrap()
        .set_times(FileTimes::new().set_modified(kept))
        .unwrap();
    let second = capture(Some(&known));
    assert_eq!(
        second.changed(&known).collect::<Vec<_>>(),
        [Path::new("console/a")]
    );
    assert!(!first.same_restored(&second));
    close_directory(output).unwrap();
    close_directory(source.root).unwrap();
}

#[test]
fn a_file_written_just_before_the_live_read_is_read_after_the_stop() {
    let live = Live::new();
    let bytes = vec![0xa5; 128 * 1024];
    fs::write(live.console().join("recent"), &bytes).unwrap();
    let base = live.capture(manifest::SETTLED_SECONDS);
    assert_eq!(
        base.pending(live.fixture.end()).unwrap().bytes,
        bytes.len() as u64
    );
    assert_eq!(fs::read(live.copy().join("recent")).unwrap(), bytes);
    let done = base.finish(live.fixture.end()).unwrap();
    assert!(done.read_after_stop >= 1);
    assert!(fs::metadata(&done.base).unwrap().len() > bytes.len() as u64);
    assert!(fs::metadata(&done.delta).unwrap().len() < bytes.len() as u64);
    assert_eq!(fs::read(live.copy().join("recent")).unwrap(), bytes);
}

#[test]
fn a_new_alias_rewrites_its_whole_link_group_from_the_stopped_source() {
    use std::os::unix::fs::MetadataExt;

    let live = Live::new();
    let console = live.console();
    fs::write(console.join("a"), b"linked").unwrap();
    fs::hard_link(console.join("a"), console.join("b")).unwrap();
    let base = live.capture(manifest::SETTLED_SECONDS);
    fs::hard_link(console.join("a"), console.join("c")).unwrap();
    base.finish(live.fixture.end()).unwrap();

    let copied = fs::metadata(live.copy().join("a")).unwrap();
    assert_eq!(copied.nlink(), 3);
    for name in ["b", "c"] {
        let alias = fs::metadata(live.copy().join(name)).unwrap();
        assert_eq!((alias.dev(), alias.ino()), (copied.dev(), copied.ino()));
    }
}

#[test]
fn a_removed_child_restores_its_parents_original_modification_time() {
    let live = Live::new();
    let directory = live.console().join("folder");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("removed"), b"temporary").unwrap();
    let before = fs::metadata(&directory).unwrap().modified().unwrap();
    let base = live.capture(manifest::SETTLED_SECONDS);
    fs::remove_file(directory.join("removed")).unwrap();
    File::open(directory)
        .unwrap()
        .set_times(FileTimes::new().set_modified(before))
        .unwrap();
    base.finish(live.fixture.end()).unwrap();

    let restored = live.copy().join("folder");
    assert!(!restored.join("removed").exists());
    assert_eq!(fs::metadata(restored).unwrap().modified().unwrap(), before);
}

#[test]
fn a_source_that_changes_while_it_is_finished_is_refused() {
    let live = Live::new();
    fs::write(live.console().join("a"), b"aaaa").unwrap();
    let base = live.capture(0);
    // The copy no longer holds what the source does: an entry edited in it.
    fs::write(live.copy().join("a"), b"zzzz").unwrap();
    let error = base.finish(live.fixture.end()).unwrap_err();
    assert_eq!(error.code(), "SNAPSHOT_RESTORE_MISMATCH");
}

#[test]
fn the_archives_alone_restore_the_finished_copy() {
    let live = Live::new();
    let console = live.console();
    fs::create_dir(console.join("dir")).unwrap();
    fs::write(console.join("dir/kept"), b"kept").unwrap();
    fs::write(console.join("dir/gone"), b"gone").unwrap();
    fs::write(console.join("dir/edited"), b"before").unwrap();
    let base = live.capture(0);
    fs::remove_file(console.join("dir/gone")).unwrap();
    fs::write(console.join("dir/edited"), b"after!").unwrap();
    let done = base.finish(live.fixture.end()).unwrap();

    let restored = live.fixture.0.join("restored");
    fs::create_dir(&restored).unwrap();
    let extract = |archive: &Path| {
        let file = OsString::from(format!("--file={}", archive.display()));
        let at = OsString::from(format!("--directory={}", restored.display()));
        fixture_command("tar", &[OsStr::new("--extract"), &file, &at]);
    };
    extract(&done.base);
    for path in fs::read(&done.removed).unwrap().split(|byte| *byte == 0) {
        if !path.is_empty() {
            fs::remove_file(restored.join(OsString::from_vec(path.to_vec()))).unwrap();
        }
    }
    extract(&done.delta);
    assert_eq!(
        fs::read(restored.join("console/dir/kept")).unwrap(),
        b"kept"
    );
    assert_eq!(
        fs::read(restored.join("console/dir/edited")).unwrap(),
        b"after!"
    );
    assert!(!restored.join("console/dir/gone").exists());
}
