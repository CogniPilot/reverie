use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = mkdtemp(&std::env::temp_dir().join("reverie-account-fixture-XXXXXX")).unwrap();
        let sign_in = path.join(Provider::Openai.credential());
        let mut file = File::from(
            nix::fcntl::open(
                &sign_in,
                OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL,
                Mode::from_bits_truncate(0o600),
            )
            .unwrap(),
        );
        file.write_all(b"synthetic-auth").unwrap();
        Self(path)
    }

    fn source(&self) -> (Files, usize) {
        let mut files = Files::new();
        let directory = files.root(&self.0, geteuid().as_raw(), true).unwrap();
        (files, directory)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _unused = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn guest_role_requires_the_exact_public_scope() {
    let hash = "a".repeat(64);
    let input = [
        "worker-client",
        ROLE,
        "--expected-digest",
        &hash,
        "--operation",
        "11111111-1111-4111-8111-111111111111",
        "--projection-digest",
        &hash,
        "--provider",
        "openai",
    ];
    let mut raw = input.map(OsString::from).to_vec();
    assert_eq!(
        arguments(&raw).unwrap().unwrap().provider(),
        Provider::Openai
    );
    raw.push("--credential=/elsewhere".into());
    assert!(arguments(&raw).unwrap().is_err());
    raw.pop();
    raw[5] = "../elsewhere".into();
    assert!(arguments(&raw).unwrap().is_err());
}

#[test]
fn credential_reads_are_pinned_and_bootstrap_writes_are_disposable() {
    let fixture = Fixture::new();
    let (mut files, directory) = fixture.source();
    let mut copied_path = PathBuf::new();
    observe(
        &mut files,
        directory,
        Provider::Openai,
        &input::digest(b"synthetic-auth"),
        &fixture.0,
        |_, path| {
            copied_path = path.to_owned();
            let copy = path.join("auth.json");
            assert_eq!(fs::read(&copy).unwrap(), b"synthetic-auth");
            fs::write(&copy, b"temporary rotation").unwrap();
            fs::create_dir(path.join("tmp")).unwrap();
            std::os::unix::fs::symlink(&fixture.0, path.join("tmp/apply_patch")).unwrap();
            Ok(())
        },
    )
    .unwrap();
    assert!(!copied_path.exists());
    assert_eq!(
        fs::read(fixture.0.join("auth.json")).unwrap(),
        b"synthetic-auth"
    );
}

#[test]
fn replacing_the_original_during_cli_observation_refuses_success_and_cleans_scratch() {
    let fixture = Fixture::new();
    let (mut files, directory) = fixture.source();
    let mut copied_path = PathBuf::new();
    assert!(
        observe(
            &mut files,
            directory,
            Provider::Openai,
            &input::digest(b"synthetic-auth"),
            &fixture.0,
            |_, path| {
                copied_path = path.to_owned();
                fs::write(fixture.0.join("auth.json"), b"changed").unwrap();
                Ok(())
            }
        )
        .is_err()
    );
    assert!(!copied_path.exists());
}

#[test]
fn missing_or_symlinked_sign_in_never_invokes_the_provider() {
    let fixture = Fixture::new();
    let (mut files, directory) = fixture.source();
    let auth = fixture.0.join("auth.json");
    fs::rename(&auth, fixture.0.join("real")).unwrap();
    for symlinked in [false, true] {
        if symlinked {
            std::os::unix::fs::symlink(fixture.0.join("real"), &auth).unwrap();
        }
        assert!(
            observe(
                &mut files,
                directory,
                Provider::Openai,
                &input::digest(b"synthetic-auth"),
                &fixture.0,
                |_, _| { panic!("unqualified source reached the provider") }
            )
            .is_err()
        );
    }
}

#[test]
fn a_different_credential_cannot_supply_the_selected_accounts_status() {
    let fixture = Fixture::new();
    let (mut files, directory) = fixture.source();
    assert!(
        observe(
            &mut files,
            directory,
            Provider::Openai,
            &input::digest(b"other-account"),
            &fixture.0,
            |_, _| panic!("another account reached the provider"),
        )
        .is_err()
    );
}
