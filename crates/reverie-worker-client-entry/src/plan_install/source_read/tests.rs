use super::*;
use crate::plan_install::{
    args::Home,
    input::{Material, Payload, Role, Source},
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

const THREAD: &str = "12345678-1234-4234-8234-123456789abc";
const OPERATION: &str = "87654321-1234-4234-8234-123456789abc";

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    account: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("plan-source-{}-{nonce}", std::process::id()));
        let home = root.join("home");
        let account = root.join("account");
        for dir in [&root, &home, &account] {
            fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
        }
        Self {
            root,
            home,
            account,
        }
    }

    fn identity(path: &Path) -> Home {
        let metadata = fs::metadata(path).unwrap();
        Home {
            dev: metadata.dev(),
            ino: metadata.ino(),
        }
    }

    fn observe(&self, read: Read) -> Result<Receipt> {
        let request = Request {
            capsule: "a".repeat(64),
            home: Self::identity(&self.home),
            read,
        };
        observe(&request, &self.home, &self.account)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn context(source: args::Source) -> Read {
    Read::Context {
        thread: THREAD.to_owned(),
        provider: Provider::Anthropic,
        source,
    }
}

fn transcript(root: &Path) -> PathBuf {
    let project = root.join("projects/project");
    fs::create_dir_all(&project).unwrap();
    let file = project.join(format!("{THREAD}.jsonl"));
    fs::write(&file, b"synthetic conversation\n").unwrap();
    file
}

#[test]
fn only_the_selected_transcript_is_hashed_and_account_intake_has_no_instructions() {
    let fixture = Fixture::new();
    let config = fixture.home.join(".claude");
    transcript(&config);
    fs::write(config.join("CLAUDE.md"), "local instructions").unwrap();
    let Receipt::Context(legacy) = fixture
        .observe(context(args::Source::Legacy(None)))
        .unwrap()
    else {
        panic!("expected legacy context");
    };
    assert_eq!(
        legacy.context.roles,
        [Role::ClaudeProjects, Role::ClaudeInstructions]
    );
    let selected = legacy.context.conversation.unwrap();
    assert_eq!(
        selected.relative,
        ["projects", "project", &format!("{THREAD}.jsonl")]
    );
    assert_eq!(selected.sha256, digest(b"synthetic conversation\n"));

    transcript(&fixture.account);
    fs::write(
        fixture.account.join("CLAUDE.md"),
        "unselected account instructions",
    )
    .unwrap();
    let account = args::Source::Account(Fixture::identity(&fixture.account));
    let Receipt::Context(intake) = fixture.observe(context(account)).unwrap() else {
        panic!("expected account context");
    };
    assert!(matches!(intake.context.source, Source::Intake { .. }));
    assert_eq!(intake.context.roles, [Role::ClaudeProjects]);
}

#[test]
fn an_ambiguous_large_or_linked_transcript_refuses_the_read() {
    let fixture = Fixture::new();
    let config = fixture.home.join(".claude");
    let file = transcript(&config);
    let link = config.join("projects/another");
    fs::create_dir(&link).unwrap();
    let duplicate = link.join(file.file_name().unwrap());
    fs::write(&duplicate, "duplicate conversation").unwrap();
    assert!(
        fixture
            .observe(context(args::Source::Legacy(None)))
            .is_err()
    );
    fs::remove_file(&duplicate).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(2 * 1024 * 1024 * 1024 + 1)
        .unwrap();
    assert!(
        fixture
            .observe(context(args::Source::Legacy(None)))
            .is_err()
    );
    fs::remove_file(&file).unwrap();
    symlink(fixture.root.join("external.jsonl"), &file).unwrap();
    assert!(
        fixture
            .observe(context(args::Source::Legacy(None)))
            .is_err()
    );
}

#[test]
fn selected_home_history_resolves_a_retained_link_with_current_custody() {
    let fixture = Fixture::new();
    let config = fixture.home.join(".claude");
    let retained = fixture.home.join(".reverie/seat-auth/claude-work");
    fs::create_dir(&config).unwrap();
    transcript(&retained);
    let link = config.join("projects");
    symlink("/home/agent/.reverie/seat-auth/claude-work/projects", &link).unwrap();
    let history = retained.join("projects");
    fs::set_permissions(&history, fs::Permissions::from_mode(0o777)).unwrap();
    let read = || fixture.observe(context(args::Source::Legacy(None)));
    assert!(read().is_err());
    fs::set_permissions(&history, fs::Permissions::from_mode(0o755)).unwrap();
    let Receipt::Context(selected) = read().unwrap() else {
        panic!("expected selected history");
    };
    let origin = Fixture::identity(&retained);
    assert!(matches!(
        selected.context.source,
        Source::Home { relative, dev, ino }
            if relative == [".reverie", "seat-auth", "claude-work"]
                && dev == origin.dev.to_string() && ino == origin.ino.to_string()
    ));
    assert_eq!(selected.context.conversation.unwrap().native_id, THREAD);

    fs::remove_file(&link).unwrap();
    symlink("/home/agent/../outside/projects", &link).unwrap();
    assert!(read().is_err());
}

#[test]
fn replaced_account_root_and_hardlinked_thread_are_rejected() {
    let fixture = Fixture::new();
    let file = transcript(&fixture.account);
    let account = Fixture::identity(&fixture.account);
    let read = |identity| fixture.observe(context(args::Source::Account(identity)));
    assert!(
        read(Home {
            dev: account.dev,
            ino: account.ino ^ 1
        })
        .is_err()
    );

    let link = fixture.root.join("second-link");
    fs::hard_link(&file, &link).unwrap();
    assert!(read(Fixture::identity(&fixture.account)).is_err());
    fs::remove_file(&link).unwrap();
    assert!(read(Fixture::identity(&fixture.account)).is_ok());
}

#[test]
fn codex_home_and_account_reads_select_only_the_requested_rollout() {
    let fixture = Fixture::new();
    let rollout = format!("rollout-2026-12-17T00-00-00-{THREAD}.jsonl");
    let date = "sessions/2026/12/17";
    let codex_home = fixture.home.join(".codex");
    let recorded = b"synthetic Codex rollout\n";
    for root in [&codex_home, &fixture.account] {
        fs::create_dir_all(root.join(date)).unwrap();
        fs::write(root.join(date).join(&rollout), recorded).unwrap();
        fs::write(root.join("AGENTS.md"), b"synthetic instructions").unwrap();
    }
    let read = |source| {
        fixture.observe(Read::Context {
            thread: THREAD.to_owned(),
            provider: Provider::Openai,
            source,
        })
    };
    let Receipt::Context(home) = read(args::Source::Legacy(None)).unwrap() else {
        panic!("expected Codex home history");
    };
    assert_eq!(
        home.context.roles,
        [Role::CodexSessions, Role::CodexInstructions]
    );
    let selected = home.context.conversation.unwrap();
    assert_eq!(selected.native_id, THREAD);
    assert_eq!(
        selected.relative,
        ["sessions", "2026", "12", "17", &rollout]
    );
    assert_eq!(selected.sha256, digest(recorded));

    let account = args::Source::Account(Fixture::identity(&fixture.account));
    let Receipt::Context(intake) = read(account).unwrap() else {
        panic!("expected Codex account history");
    };
    assert_eq!(intake.context.roles, [Role::CodexSessions]);
    assert_eq!(intake.context.conversation.unwrap().sha256, selected.sha256);
}

#[test]
fn installed_generation_preserves_the_original_digest_when_auth_rotates() {
    let fixture = Fixture::new();
    let payload = Payload {
        version: 1,
        purpose: "reverie-plan-install-v1".into(),
        operation_id: OPERATION.into(),
        session_id: THREAD.into(),
        container_id: "a".repeat(64),
        provider: Provider::Anthropic,
        account_id: "test-plan".into(),
        auth: r#"{"synthetic":"initial"}"#.into(),
        identity: format!("token.{}", "c".repeat(64)),
        context: Context {
            source: Source::None,
            roles: vec![],
            conversation: None,
        },
    };
    let projection = Material::from_payload(&payload).digest().unwrap();
    let receipt = generation::install(
        &fixture.home,
        Fixture::identity(&fixture.home),
        &payload,
        &projection,
        THREAD,
    )
    .unwrap();
    let config = fixture
        .home
        .join(".reverie/plan-moves")
        .join(OPERATION)
        .join(format!("generation-{projection}"))
        .join("claude");
    fs::set_permissions(
        fixture.home.join(".reverie"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = config.parent().unwrap().join("manifest.json");
    fs::set_permissions(manifest, fs::Permissions::from_mode(0o644)).unwrap();
    let path = config.join(".credentials.json");
    let rotated = r#"{"synthetic":"rotated"}"#;
    fs::write(&path, rotated).unwrap();
    let generation = || Generation {
        operation: OPERATION.into(),
        projection: projection.clone(),
        account: "test-plan".into(),
        identity: Fixture::identity(&config),
        context_digest: receipt.context_digest.clone(),
    };
    let read = || Read::Auth {
        provider: Provider::Anthropic,
        generation: generation(),
    };
    let Receipt::Auth(auth) = fixture.observe(read()).unwrap() else {
        panic!("expected auth receipt");
    };
    assert_eq!(auth.installed_auth_digest, digest(payload.auth.as_bytes()));
    assert_eq!(auth.observed_auth_digest, digest(rotated.as_bytes()));
    assert_eq!(auth.auth, rotated);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(fixture.observe(read()).is_err());

    transcript(&config);
    let Receipt::Context(selected) = fixture
        .observe(context(args::Source::Generation(generation())))
        .unwrap()
    else {
        panic!("expected generation context");
    };
    assert!(matches!(selected.context.source, Source::Home { .. }));
    assert_eq!(selected.context.conversation.unwrap().native_id, THREAD);
}
