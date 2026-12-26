//! Metadata-only fixture files: no installer and no real credential bindings.
use super::*;
use crate::fixture::Home;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

const LEGACY: &str =
    "{\n  \"name\": \"example\",\n  \"repositories\": [\n    \"ExampleOrg/project\"\n  ]\n}\n";

struct Fixture {
    home: Home,
    directory: PathBuf,
}

fn private(path: &PathBuf, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn fixture() -> Fixture {
    let home = Home::new("references");
    let directory = home.join(".config/reverie/credentials/github");
    fs::create_dir_all(&directory).unwrap();
    for level in [".config", ".config/reverie", ".config/reverie/credentials"] {
        fs::set_permissions(home.join(level), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    private(&directory.join("example.token"), b"synthetic-unread-marker");
    private(&directory.join("example.json"), LEGACY.as_bytes());
    Fixture { home, directory }
}

fn listed(fixture: &Fixture) -> Vec<String> {
    names(fixture.directory.to_str().unwrap()).unwrap_or_default()
}

#[test]
fn lists_a_reference_with_the_legacy_private_metadata_format() {
    let fixture = fixture();
    assert_eq!(listed(&fixture), ["example"]);
    fs::remove_file(fixture.directory.join("example.json")).unwrap();
    assert_eq!(listed(&fixture), ["example"], "a reference needs no record");
}

#[test]
fn lists_only_private_regular_named_token_references() {
    let fixture = fixture();
    let directory = &fixture.directory;
    private(
        &directory.join("cognipilot.token"),
        b"SECRET-SENTINEL-DO-NOT-READ",
    );
    fs::write(directory.join("public.token"), "SECRET-UNSAFE").unwrap();
    fs::set_permissions(
        directory.join("public.token"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    symlink(
        directory.join("cognipilot.token"),
        directory.join("linked.token"),
    )
    .unwrap();
    private(&directory.join("bad name.token"), b"SECRET-BAD-NAME");
    private(&directory.join("empty.token"), b"");
    private(&directory.join("notes.txt"), b"not a token");
    fs::create_dir(directory.join("folder.token")).unwrap();
    assert_eq!(listed(&fixture), ["cognipilot", "example"]);
    fs::set_permissions(directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(listed(&fixture).is_empty());
}

#[test]
fn refuses_a_hard_linked_token_and_metadata_alias() {
    let fixture = fixture();
    let record = fixture.directory.join("example.json");
    fs::remove_file(&record).unwrap();
    fs::hard_link(fixture.directory.join("example.token"), &record).unwrap();
    assert!(listed(&fixture).is_empty());
}

#[test]
fn refuses_oversized_permissive_symbolic_or_unparsable_metadata() {
    for kind in ["oversize", "mode", "symlink", "text", "null"] {
        let fixture = fixture();
        let record = fixture.directory.join("example.json");
        match kind {
            "oversize" => private(&record, "x".repeat(16385).as_bytes()),
            "mode" => fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).unwrap(),
            "symlink" => {
                fs::remove_file(&record).unwrap();
                symlink(fixture.directory.join("example.token"), &record).unwrap();
            }
            "text" => private(&record, b"not json"),
            _ => private(&record, b"null"),
        }
        assert!(listed(&fixture).is_empty(), "{kind}");
    }
}

#[test]
fn refuses_metadata_that_is_another_token() {
    let fixture = fixture();
    private(
        &fixture.directory.join("other.token"),
        b"synthetic-other-unread",
    );
    let record = fixture.directory.join("example.json");
    fs::remove_file(&record).unwrap();
    fs::hard_link(fixture.directory.join("other.token"), &record).unwrap();
    assert!(listed(&fixture).is_empty());
}

#[test]
fn bounds_directory_enumeration() {
    let fixture = fixture();
    for index in 0..127 {
        fs::write(fixture.directory.join(format!("marker-{index}")), "").unwrap();
    }
    assert!(listed(&fixture).is_empty(), "129 entries");
    fs::remove_file(fixture.directory.join("marker-0")).unwrap();
    assert_eq!(listed(&fixture), ["example"], "128 entries");
}

#[test]
fn lists_at_most_sixty_four_names_in_order() {
    let fixture = fixture();
    fs::remove_file(fixture.directory.join("example.json")).unwrap();
    for index in 0..70 {
        private(&fixture.directory.join(format!("n{index:02}.token")), b"x");
    }
    let names = listed(&fixture);
    assert_eq!(names.len(), 64);
    assert_eq!((names[0].as_str(), names[63].as_str()), ("example", "n62"));
}

#[test]
fn refuses_symbolic_home_ancestry_rather_than_resolving_it_into_another_home() {
    let fixture = fixture();
    let alias = fixture.home.join("alias");
    symlink(fixture.home.path(), &alias).unwrap();
    let through = alias.join(".config/reverie/credentials/github");
    assert!(names(through.to_str().unwrap()).is_err());
    for path in ["relative/path", "/tmp/../tmp", ""] {
        assert!(names(path).is_err(), "{path}");
    }
    let absent = fixture
        .home
        .join("absent/.config/reverie/credentials/github");
    assert!(names(absent.to_str().unwrap()).is_err());
}

#[test]
fn refuses_a_replaced_ancestor_though_the_held_directory_still_opens() {
    let fixture = fixture();
    let anchored = Anchored::open(fixture.directory.to_str().unwrap())
        .ok()
        .unwrap();
    assert!(anchored.check().is_ok());
    let moved = fixture.directory.with_file_name("github.old");
    fs::rename(&fixture.directory, &moved).unwrap();
    fs::create_dir(&fixture.directory).unwrap();
    fs::set_permissions(&fixture.directory, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(anchored.check().is_err());
}

#[test]
fn refuses_metadata_replaced_after_its_token_was_observed() {
    let fixture = fixture();
    let anchored = Anchored::open(fixture.directory.to_str().unwrap())
        .ok()
        .unwrap();
    let token = fs::symlink_metadata(fixture.directory.join("example.token")).unwrap();
    let other = fixture.directory.join("other.token");
    private(&other, b"synthetic-other-unread");
    let late = fs::symlink_metadata(&other).unwrap();
    assert!(record(anchored.last(), "example", &[token.clone(), late.clone()]).is_ok());
    // A token renamed over the record after the tokens were observed is refused before a read.
    fs::rename(&other, fixture.directory.join("example.json")).unwrap();
    assert!(record(anchored.last(), "example", &[token, late]).is_err());
}
