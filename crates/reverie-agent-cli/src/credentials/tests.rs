use super::{custody::Root, install::install_at, references, *};
use crate::{
    api::{Reply, Request, Response},
    fixture::{Home, Office, Run, SID, data, http_json, serve, thrown},
    json::{Lookup, parse},
    transport::Http,
};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
};
use zeroize::Zeroizing;

const EID: &str = "employee-1";
const ID: &str = "22222222-2222-4222-8222-222222222222";
const SECRET: &str = "fixture-PAT-DO-NOT-PROJECT";
const ROW: &str = r#"{"id":"22222222-2222-4222-8222-222222222222","name":"repo-code","repositories":["owner/repo"],"createdAt":1,"updatedAt":2}"#;
const DIRECTORY: &str = ".config/reverie/credentials/github";

fn identity() -> String {
    format!(r#"{{"identity":{{"kind":"agent","employeeId":"{EID}","sessionId":"{SID}"}}}}"#)
}

fn list_of(rows: &str) -> String {
    format!(r#"{{"employeeId":"{EID}","sessionId":"{SID}","credentials":[{rows}]}}"#)
}

fn row_with(extra: &str) -> String {
    format!("{},{extra}}}", ROW.strip_suffix('}').unwrap())
}

fn material(bytes: &[u8], headers: &[(&str, &str)]) -> Response {
    Response {
        status: 200,
        bytes: Some(Zeroizing::new(bytes.to_vec())),
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        ..Response::default()
    }
}

const BOUND: [(&str, &str); 5] = [
    ("content-type", "application/octet-stream"),
    ("cache-control", "no-store"),
    ("x-reverie-employee-id", EID),
    ("x-reverie-session-id", SID),
    ("x-reverie-credential-id", ID),
];

/// The office as the TypeScript fixture answered: identity, the granted list, then material.
fn office<'a>(
    identity_data: String,
    list: String,
    bytes: impl Fn() -> Response + 'a,
) -> Office<'a> {
    Office::new(move |request: &Request| -> Reply {
        match request.path.as_str() {
            "/api/board/identity" => data(&identity_data),
            "/api/publication/credentials" => data(&list),
            _ => Ok(bytes()),
        }
    })
}

fn granted_office<'a>() -> Office<'a> {
    office(identity(), list_of(ROW), || {
        material(SECRET.as_bytes(), &BOUND)
    })
}

fn asked_for_material(office: &Office<'_>) -> bool {
    office
        .paths()
        .iter()
        .any(|path| path.ends_with("/material"))
}

struct Outcome {
    code: u8,
    printed: String,
    last: String,
}

fn install_with(office: &mut Office<'_>, reference: &str, home: &Home, root: Root) -> Outcome {
    let mut run = Run::new();
    let code = install_at(&mut run.deps(office), reference, home.path(), root);
    Outcome {
        code,
        printed: run.io.all(),
        last: run.io.out.last().cloned().unwrap_or_default(),
    }
}

fn install_in(office: &mut Office<'_>, reference: &str, home: &Home) -> Outcome {
    install_with(office, reference, home, Root::Sandbox)
}

fn list_with(office: &mut Office<'_>) -> (u8, Run) {
    let mut run = Run::new();
    let code = list(&mut run.deps(office));
    (code, run)
}

fn state(outcome: &Outcome) -> String {
    parse(&outcome.last).as_ref().field("state").text().unwrap()
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o777
}

#[test]
fn refuses_every_c0_character_in_a_label_and_keeps_printable_and_unicode_labels() {
    for code in 0..32_u32 {
        let label = format!(r#""label":"before\u{code:04x}after""#);
        let mut office = office(identity(), list_of(&row_with(&label)), Response::default);
        assert_eq!(list_with(&mut office).0, 4, "C0 {code}");
        assert!(!asked_for_material(&office));
    }
    let long = "a".repeat(120);
    for label in ["space label", "r\u{e9}sum\u{e9} \u{3bb}", long.as_str()] {
        let row = row_with(&format!(r#""label":"{label}""#));
        let mut office = office(identity(), list_of(&row), Response::default);
        let (code, run) = list_with(&mut office);
        assert_eq!(code, 0);
        let printed = parse(&run.io.out[0]).unwrap();
        let credentials = printed.field("credentials").items().unwrap();
        assert_eq!(credentials[0].field("label").text().as_deref(), Some(label));
    }
    let too_long = row_with(&format!(r#""label":"{}""#, "a".repeat(121)));
    assert_eq!(
        list_with(&mut office(
            identity(),
            list_of(&too_long),
            Response::default
        ))
        .0,
        4
    );
    let null = row_with(r#""label":null"#);
    assert_eq!(
        list_with(&mut office(identity(), list_of(&null), Response::default)).0,
        4
    );
}

#[test]
fn refuses_an_unknown_root_owner() {
    let home = Home::new("pat-cli");
    let outcome = install_with(&mut granted_office(), ID, &home, Root::Unknown);
    assert_eq!(outcome.code, 4);
    assert!(!outcome.printed.contains(SECRET));
    assert!(!home.join(".config").exists());
}

#[test]
fn reuses_a_validated_capability_identity_and_still_matches_the_fresh_list() {
    let mut office = granted_office();
    let mut run = Run::new();
    let actor = parse(&format!(
        r#"{{"kind":"agent","sessionId":"{SID}","employeeId":"{EID}"}}"#
    ))
    .unwrap();
    let list = fetch_granted(&mut run.deps(&mut office), Some(&actor))
        .ok()
        .unwrap();
    assert_eq!(list.credentials.len(), 1);
    assert_eq!(list.credentials[0].name, "repo-code");
    assert_eq!(office.paths(), ["/api/publication/credentials"]);
    let other = parse(&format!(
        r#"{{"kind":"agent","sessionId":"{SID}","employeeId":"another"}}"#
    ))
    .unwrap();
    assert!(fetch_granted(&mut run.deps(&mut office), Some(&other)).is_err());
}

#[test]
fn lists_only_selected_metadata_and_never_requests_material() {
    let smuggled = row_with(&format!(r#""material":"{SECRET}""#));
    let mut office = office(identity(), list_of(&smuggled), Response::default);
    let (code, run) = list_with(&mut office);
    assert_eq!(code, 0);
    assert_eq!(
        run.io.out[0],
        format!(r#"{{"employeeId":"{EID}","sessionId":"{SID}","credentials":[{ROW}]}}"#)
    );
    assert_eq!(
        office.paths(),
        ["/api/board/identity", "/api/publication/credentials"]
    );
    assert!(!run.io.all().contains(SECRET));

    let mut run = Run::new().plain();
    assert_eq!(list(&mut run.deps(&mut granted_office())), 0);
    assert_eq!(
        run.io.out,
        [format!("repo-code ({ID}) \u{2014} owner/repo")]
    );
    let mut run = Run::new().plain();
    let mut empty = office_with_rows("");
    assert_eq!(list(&mut run.deps(&mut empty)), 0);
    assert_eq!(
        run.io.out,
        ["No named GitHub credentials are granted to this expert."]
    );
}

fn office_with_rows<'a>(rows: &str) -> Office<'a> {
    office(identity(), list_of(rows), Response::default)
}

#[test]
fn refuses_a_caller_the_board_identifies_differently() {
    for actor in [
        format!(r#"{{"kind":"owner","employeeId":"{EID}","sessionId":"{SID}"}}"#),
        format!(r#"{{"kind":"agent","employeeId":"{EID}","sessionId":"another"}}"#),
        format!(r#"{{"kind":"agent","sessionId":"{SID}"}}"#),
        format!(r#"{{"kind":"agent","employeeId":"","sessionId":"{SID}"}}"#),
    ] {
        let mut office = office(
            format!(r#"{{"identity":{actor}}}"#),
            list_of(ROW),
            Response::default,
        );
        let (code, run) = list_with(&mut office);
        assert_eq!(code, 4, "{actor}");
        assert_eq!(office.calls.len(), 1);
        assert_eq!(
            run.io.out,
            [
                r#"{"success":false,"error":"Credential access or private destination refused. Existing files were not replaced."}"#
            ]
        );
    }
}

#[test]
fn reads_identity_within_its_bound_over_real_http() {
    for oversized in [false, true] {
        let extra = if oversized {
            format!(r#","extra":"{}""#, "x".repeat(20000))
        } else {
            String::new()
        };
        let (url, server) = serve(if oversized { 1 } else { 2 }, move |head| {
            let body = if head.starts_with("GET /api/board/identity ") {
                let inner = identity();
                format!(
                    r#"{{"success":true,"data":{}{extra}}}}}"#,
                    inner.strip_suffix('}').unwrap()
                )
            } else {
                format!(r#"{{"success":true,"data":{}}}"#, list_of(""))
            };
            http_json(200, &body)
        });
        let mut run = Run::new();
        run.context.api_url = url;
        let code = list(&mut run.deps(&mut Http));
        let seen = server.join().unwrap();
        assert_eq!(code, if oversized { 4 } else { 0 });
        assert_eq!(seen.len(), if oversized { 1 } else { 2 });
        if !oversized {
            assert!(seen[1].starts_with("GET /api/publication/credentials "));
            assert!(run.io.out[0].ends_with(r#""credentials":[]}"#));
        }
    }
}

#[test]
fn refuses_malformed_or_conflicting_grant_metadata() {
    let many = vec![ROW; 65].join(",");
    let escaped = ROW.replace("repo-code", "../escape");
    let newline = ROW.replace("owner/repo", "bad\\nrepo");
    for list in [
        list_of(ROW).replace(EID, "another"),
        list_of(ROW).replace(SID, "another"),
        list_of(&format!("{ROW},{ROW}")),
        list_of(&escaped),
        list_of(&newline),
        list_of(&many),
        list_of(&ROW.replace(r#""createdAt":1"#, r#""createdAt":-1"#)),
        list_of(&ROW.replace(r#""updatedAt":2"#, r#""updatedAt":2.5"#)),
        list_of(&ROW.replace(ID, "not-an-id")),
    ] {
        let mut office = office(identity(), list.clone(), || {
            material(SECRET.as_bytes(), &BOUND)
        });
        let (code, run) = list_with(&mut office);
        assert_eq!(code, 4, "{list}");
        assert!(!run.io.all().contains(SECRET));
    }
}

#[test]
fn installs_exact_bytes_privately_exposes_the_reference_and_repeats_idempotently() {
    let home = Home::new("pat-cli");
    let first = install_in(&mut granted_office(), "repo-code", &home);
    assert_eq!(first.code, 0, "{}", first.printed);
    let directory = home.join(DIRECTORY);
    let token = directory.join("repo-code.token");
    assert_eq!(fs::read_to_string(&token).unwrap(), SECRET);
    assert_eq!(mode(&directory), 0o700);
    for name in ["repo-code.token", "repo-code.json"] {
        let info = fs::symlink_metadata(directory.join(name)).unwrap();
        assert_eq!(info.mode() & 0o777, 0o600);
        assert_eq!(info.nlink(), 1);
    }
    assert_eq!(
        fs::read_to_string(directory.join("repo-code.json")).unwrap(),
        format!("{{\"id\":\"{ID}\",\"name\":\"repo-code\",\"repositories\":[\"owner/repo\"]}}\n")
    );
    assert_eq!(
        first.last,
        format!(
            "{{\"installed\":true,\"state\":\"INSTALLED\",\"employeeId\":\"{EID}\",\"sessionId\":\"{SID}\",\"credential\":{{\"id\":\"{ID}\",\"name\":\"repo-code\",\"repositories\":[\"owner/repo\"]}},\"path\":\"{}/{DIRECTORY}/repo-code.token\",\"note\":\"Repositories are owner-declared. Revocation prevents new retrieval; it cannot recall an installed copy.\"}}",
            home.path()
        )
    );
    assert_eq!(
        references::names(directory.to_str().unwrap()).ok().unwrap(),
        ["repo-code"]
    );
    let original = fs::symlink_metadata(&token).unwrap().ino();
    let again = install_in(&mut granted_office(), ID, &home);
    assert_eq!(again.code, 0);
    assert_eq!(state(&again), "ALREADY_INSTALLED");
    assert_eq!(fs::symlink_metadata(&token).unwrap().ino(), original);
    assert!(!(first.printed + &again.printed).contains(SECRET));

    let mut run = Run::new().plain();
    assert_eq!(
        install_at(
            &mut run.deps(&mut granted_office()),
            ID,
            home.path(),
            Root::Sandbox
        ),
        0
    );
    assert_eq!(
        run.io.out,
        ["Installed named credential repo-code in the private GitHub credential directory."]
    );
}

#[test]
fn finishes_only_a_matching_known_partial_pair() {
    let home = Home::new("pat-cli");
    install_in(&mut granted_office(), ID, &home);
    let token = home.join(DIRECTORY).join("repo-code.token");
    fs::remove_file(&token).unwrap();
    let outcome = install_in(&mut granted_office(), ID, &home);
    assert_eq!(outcome.code, 0);
    assert_eq!(state(&outcome), "INSTALLED");
    assert_eq!(fs::read_to_string(&token).unwrap(), SECRET);
}

#[test]
fn replaces_its_own_earlier_copy_of_a_rotated_grant_and_leaves_other_bindings() {
    let home = Home::new("pat-cli");
    install_in(&mut granted_office(), ID, &home);
    let directory = home.join(DIRECTORY);
    let token = directory.join("repo-code.token");
    fs::write(&token, "rotated-away-material").unwrap();
    fs::write(directory.join("other.token"), "other-binding").unwrap();
    fs::set_permissions(
        directory.join("other.token"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let outcome = install_in(&mut granted_office(), ID, &home);
    assert_eq!(outcome.code, 0, "{}", outcome.printed);
    assert_eq!(state(&outcome), "UPDATED");
    assert_eq!(fs::read_to_string(&token).unwrap(), SECRET);
    let info = fs::symlink_metadata(&token).unwrap();
    assert_eq!((info.mode() & 0o777, info.nlink()), (0o600, 1));
    assert_eq!(
        fs::read_to_string(directory.join("other.token")).unwrap(),
        "other-binding"
    );
    let left: Vec<_> = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(!outcome.printed.contains(SECRET));
}

#[test]
fn updates_the_recorded_repositories_of_the_same_grant() {
    let home = Home::new("pat-cli");
    install_in(&mut granted_office(), ID, &home);
    let wider = ROW.replace(r#"["owner/repo"]"#, r#"["owner/repo","owner/other"]"#);
    let mut office = office(identity(), list_of(&wider), || {
        material(SECRET.as_bytes(), &BOUND)
    });
    let outcome = install_in(&mut office, ID, &home);
    assert_eq!(outcome.code, 0);
    assert_eq!(state(&outcome), "UPDATED");
    let record = fs::read_to_string(home.join(DIRECTORY).join("repo-code.json")).unwrap();
    assert!(
        record.contains(r#""repositories":["owner/repo","owner/other"]"#),
        "{record}"
    );
}

#[test]
fn refuses_differing_material_without_its_own_record_and_preserves_it() {
    let other = "{\"id\":\"33333333-3333-4333-8333-333333333333\",\"name\":\"repo-code\"}\n";
    for record in [
        None,
        Some(other),
        Some("not json"),
        Some("null"),
        Some("[]"),
    ] {
        let home = Home::new("pat-cli");
        install_in(&mut granted_office(), ID, &home);
        let directory = home.join(DIRECTORY);
        fs::write(directory.join("repo-code.token"), "unproven-material").unwrap();
        match record {
            None => fs::remove_file(directory.join("repo-code.json")).unwrap(),
            Some(text) => fs::write(directory.join("repo-code.json"), text).unwrap(),
        }
        let outcome = install_in(&mut granted_office(), ID, &home);
        assert_eq!(outcome.code, 4, "{record:?}");
        assert_eq!(
            fs::read_to_string(directory.join("repo-code.token")).unwrap(),
            "unproven-material"
        );
    }
}

#[test]
fn rejects_a_symbolic_ancestor_before_any_material_is_retrieved() {
    let home = Home::new("pat-cli");
    let target = Home::new("pat-cli");
    symlink(target.path(), home.join(".config")).unwrap();
    let mut office = granted_office();
    assert_eq!(install_in(&mut office, ID, &home).code, 4);
    assert!(!asked_for_material(&office));
    for path in ["relative/home", "/tmp/../tmp", "/tmp//x", "/tmp/x/"] {
        let mut office = granted_office();
        let mut run = Run::new();
        assert_eq!(
            install_at(&mut run.deps(&mut office), ID, path, Root::Sandbox),
            4,
            "{path}"
        );
        assert!(!asked_for_material(&office));
    }
}

#[test]
fn rejects_a_hard_linked_record_and_token_without_projecting_their_bytes() {
    let home = Home::new("pat-cli");
    install_in(&mut granted_office(), ID, &home);
    let directory = home.join(DIRECTORY);
    fs::remove_file(directory.join("repo-code.json")).unwrap();
    fs::hard_link(
        directory.join("repo-code.token"),
        directory.join("repo-code.json"),
    )
    .unwrap();
    let outcome = install_in(&mut granted_office(), ID, &home);
    assert_eq!(outcome.code, 4);
    assert!(!outcome.printed.contains(SECRET));
}

#[test]
fn rejects_a_permissive_directory_and_a_symbolic_final_name() {
    let home = Home::new("pat-cli");
    install_in(&mut granted_office(), ID, &home);
    let directory = home.join(DIRECTORY);
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(install_in(&mut granted_office(), ID, &home).code, 4);
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_file(directory.join("repo-code.token")).unwrap();
    symlink("other", directory.join("repo-code.token")).unwrap();
    assert_eq!(install_in(&mut granted_office(), ID, &home).code, 4);
    fs::remove_file(directory.join("repo-code.token")).unwrap();
    // A file another user could read is never taken for an installed copy.
    fs::write(directory.join("repo-code.token"), SECRET).unwrap();
    fs::set_permissions(
        directory.join("repo-code.token"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert_eq!(install_in(&mut granted_office(), ID, &home).code, 4);
}

#[test]
fn holds_the_install_lock_against_a_second_installer() {
    let home = Home::new("pat-cli");
    install_in(&mut granted_office(), ID, &home);
    let anchor = super::custody::Anchor::open(home.path(), Root::Sandbox)
        .ok()
        .unwrap();
    let held = super::custody::lock(anchor.directory(), ".repo-code.install.lock")
        .ok()
        .unwrap();
    let mut office = granted_office();
    assert_eq!(install_in(&mut office, ID, &home).code, 4);
    assert!(!asked_for_material(&office));
    drop(held);
    assert_eq!(install_in(&mut granted_office(), ID, &home).code, 0);
}

#[test]
fn refuses_unknown_material_replies_with_a_static_error() {
    let plain: Vec<(&str, &str)> = BOUND
        .iter()
        .map(|(name, value)| {
            (
                *name,
                if *name == "content-type" {
                    "text/plain"
                } else {
                    *value
                },
            )
        })
        .collect();
    let replies: Vec<Box<dyn Fn() -> Response>> = vec![
        Box::new(|| Response {
            status: 403,
            text: SECRET.into(),
            ..material(SECRET.as_bytes(), &BOUND)
        }),
        Box::new(|| Response {
            status: 302,
            ..material(SECRET.as_bytes(), &BOUND)
        }),
        Box::new(|| material(b"has whitespace", &BOUND)),
        Box::new(|| material(&[0, 255], &BOUND)),
        Box::new(|| material(&[65; 4097], &BOUND)),
        Box::new(|| material(b"", &BOUND)),
        Box::new(move || material(SECRET.as_bytes(), &plain)),
        Box::new(|| material(SECRET.as_bytes(), &BOUND[..1])),
        Box::new(|| Response {
            bytes: None,
            ..material(SECRET.as_bytes(), &BOUND)
        }),
    ];
    for (index, reply) in replies.iter().enumerate() {
        let home = Home::new("pat-cli");
        let outcome = install_in(&mut office(identity(), list_of(ROW), reply), ID, &home);
        assert_eq!(outcome.code, 4, "reply {index}");
        assert!(!outcome.printed.contains(SECRET));
        assert!(!home.join(DIRECTORY).join("repo-code.token").exists());
    }
}

#[test]
fn never_reveals_the_text_of_a_failed_request() {
    let mut office = Office::new(|_| thrown(SECRET));
    let (code, run) = list_with(&mut office);
    assert_eq!(code, 4);
    assert!(!run.io.all().contains(SECRET));
    let home = Home::new("pat-cli");
    let outcome = install_in(&mut Office::new(|_| thrown(SECRET)), ID, &home);
    assert_eq!(outcome.code, 4);
    assert!(!outcome.printed.contains(SECRET));
}

#[test]
fn refuses_material_bound_to_another_identity() {
    for key in [
        "x-reverie-employee-id",
        "x-reverie-session-id",
        "x-reverie-credential-id",
    ] {
        let headers: Vec<(&str, &str)> = BOUND
            .iter()
            .map(|(name, value)| (*name, if *name == key { "another" } else { *value }))
            .collect();
        let home = Home::new("pat-cli");
        let mut office = office(identity(), list_of(ROW), || {
            material(SECRET.as_bytes(), &headers)
        });
        let outcome = install_in(&mut office, ID, &home);
        assert_eq!(outcome.code, 4, "{key}");
        assert!(!outcome.printed.contains(SECRET));
    }
}

#[test]
fn refuses_a_name_that_is_not_granted_without_retrieving_material() {
    let home = Home::new("pat-cli");
    for reference in [
        "other",
        "../escape",
        "",
        "33333333-3333-4333-8333-333333333333",
    ] {
        let mut office = granted_office();
        assert_eq!(
            install_in(&mut office, reference, &home).code,
            4,
            "{reference}"
        );
        assert!(!asked_for_material(&office));
    }
}

#[test]
fn asks_for_material_once_bounded_and_as_bytes() {
    let home = Home::new("pat-cli");
    let mut office = granted_office();
    assert_eq!(install_in(&mut office, ID, &home).code, 0);
    let call = office.calls.last().unwrap();
    assert_eq!(call.method.as_str(), "POST");
    assert_eq!(
        call.path,
        format!("/api/publication/credentials/{ID}/material")
    );
    assert_eq!(call.binary.map(|bounds| bounds.max_bytes), Some(4096));
    assert_eq!(
        call.headers,
        [("Accept", "application/octet-stream".to_owned())]
    );
    assert_eq!(office.calls.len(), 3);
}

#[test]
fn accepts_only_the_documented_names_ids_and_repositories() {
    for (name, expected) in [
        ("repo-code", true),
        ("a", true),
        ("9lives", false),
        ("Repo", false),
        ("repo_code", false),
        ("", false),
        ("repo-code\n", false),
    ] {
        assert_eq!(valid_name(name), expected, "{name:?}");
    }
    assert!(valid_name(&format!("a{}", "b".repeat(47))));
    assert!(!valid_name(&format!("a{}", "b".repeat(48))));
    assert!(valid_id(ID) && valid_id(&ID.to_uppercase().replace('2', "A")));
    assert!(!valid_id(&ID[1..]) && !valid_id(&ID.replace('-', "_")));
    for (repository, expected) in [
        ("owner/repo", true),
        ("Owner.Name-1/repo_name.git", true),
        ("owner_x/repo", false),
        ("owner/", false),
        ("/repo", false),
        ("owner/a/b", false),
        ("bad\nrepo", false),
    ] {
        assert_eq!(valid_repository(repository), expected, "{repository:?}");
    }
}
