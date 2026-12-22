use super::*;
use crate::chat_database::office_rooms::LiveChat;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    os::unix::fs::{PermissionsExt, symlink},
};

const ROOM: &str = "room-1";

struct Fixture {
    base: PathBuf,
    root: PathBuf,
    chat: LiveChat,
}

impl Fixture {
    fn new() -> Self {
        let nonce = random_uuid().unwrap();
        let base = std::env::temp_dir().join(format!("chat-files-{nonce}"));
        fs::create_dir(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let root = base.join("data");
        fs::create_dir(&root).unwrap();
        Self {
            base,
            chat: LiveChat::new(root.clone()),
            root,
        }
    }

    fn files(&self) -> ChatFiles {
        ChatFiles::new(self.root.clone(), Places::default())
    }

    fn room(&self) -> PathBuf {
        self.root.join("chatroom-files").join(ROOM)
    }

    fn index(&self) -> String {
        fs::read_to_string(self.room().join("index.json")).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn upload<'a>(name: &'a str, kind: &'a str, data: &'a [u8]) -> Upload<'a> {
    Upload {
        name,
        kind,
        data,
        by: "user",
    }
}

fn refusal<T>(result: Result<T, Error>) -> (u16, String) {
    match result {
        Err(Error::Refused(refusal)) => (refusal.status, refusal.error.into_owned()),
        Err(Error::Io(error)) => panic!("expected a refusal, got {error}"),
        Ok(_) => panic!("expected a refusal"),
    }
}

fn names(directory: &Path) -> Vec<String> {
    let mut names = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn body(opened: Opened) -> (Served, Vec<u8>) {
    let Opened::File(mut served) = opened else {
        panic!("expected a file");
    };
    let mut bytes = Vec::new();
    served.file.read_to_end(&mut bytes).unwrap();
    (served, bytes)
}

#[test]
fn an_upload_is_stored_and_listed_in_the_console_layout() {
    let mut fixture = Fixture::new();
    let files = fixture.files();
    let added = files
        .writer(&mut fixture.chat)
        .unwrap()
        .add(
            ROOM,
            &upload("../Plan v2.PDF", "Application/PDF", b"%PDF-1.4"),
            1_700,
        )
        .unwrap();
    assert!(crate::uuid_wire::canonical_lower(&added.id));
    assert_eq!(added.name, "Plan v2.PDF");
    assert_eq!(
        (added.size, added.kind.as_str(), added.at),
        (8, "application/pdf", 1_700)
    );
    let stored = format!("{}-Plan v2.PDF", added.id);
    let mut expected = ["index.json".to_owned(), stored.clone()];
    expected.sort();
    assert_eq!(names(&fixture.room()), expected);
    assert_eq!(fs::read(fixture.room().join(&stored)).unwrap(), b"%PDF-1.4");
    assert_eq!(mode(&fixture.room().join(&stored)), 0o600);
    assert_eq!(mode(&fixture.room().join("index.json")), 0o600);
    assert_eq!(mode(&fixture.room()), 0o700);
    assert_eq!(
        fixture.index(),
        format!(
            r#"[{{"id":"{}","name":"Plan v2.PDF","size":8,"type":"application/pdf","at":1700,"by":"user","stored":"{stored}"}}]"#,
            added.id
        )
    );
    assert_eq!(files.list(ROOM), std::slice::from_ref(&added));
    assert_eq!(files.find(ROOM, &added.id), Some(added.clone()));
    assert_eq!(files.find("other", &added.id), None);
    let (served, bytes) = body(files.open(ROOM, &added.id).unwrap());
    assert_eq!(bytes, b"%PDF-1.4");
    assert_eq!((served.size, served.name.as_str()), (8, "Plan v2.PDF"));
    assert_eq!((served.inline, served.linked), (None, false));
}

#[test]
fn appending_keeps_the_console_entries_byte_for_byte() {
    let mut fixture = Fixture::new();
    fs::create_dir_all(fixture.room()).unwrap();
    let id = "11111111-1111-4111-8111-111111111111";
    let existing = format!(
        r#"{{"id":"{id}","name":"old.png","size":3,"type":"image/png","at":5,"by":"session-7","stored":"{id}-old.png","future":{{"kept":[1,2]}}}}"#
    );
    let unknown = r#"{"shape":"this reader does not know"}"#;
    fs::write(
        fixture.room().join("index.json"),
        format!("[{existing},{unknown}]"),
    )
    .unwrap();
    fs::write(fixture.room().join(format!("{id}-old.png")), b"old").unwrap();
    let files = fixture.files();
    assert_eq!(files.list(ROOM).len(), 1);
    let added = files
        .writer(&mut fixture.chat)
        .unwrap()
        .add(ROOM, &upload("new.txt", "", b"new"), 9)
        .unwrap();
    let index = fixture.index();
    assert!(index.starts_with(&format!("[{existing},{unknown},{{\"id\":\"{}\"", added.id)));
    assert_eq!(added.kind, "application/octet-stream");
    let ids = files
        .list(ROOM)
        .into_iter()
        .map(|file| file.id)
        .collect::<Vec<_>>();
    assert_eq!(ids, [id.to_owned(), added.id]);
    assert_eq!(body(files.open(ROOM, id).unwrap()).1, b"old");
}

#[test]
fn uploads_are_refused_as_the_console_refuses_them() {
    let mut fixture = Fixture::new();
    let files = fixture.files().with_limits(8, 10);
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    assert_eq!(
        refusal(writer.add(ROOM, &upload("a", "", b""), 1)),
        (400, "Empty file".to_owned())
    );
    assert_eq!(
        refusal(writer.add(ROOM, &upload("a", "", &[0; 9]), 1)).0,
        413
    );
    for room in ["", "a/b", "..", "a_b", &"r".repeat(65)] {
        assert_eq!(
            refusal(writer.add(room, &upload("a", "", b"x"), 1)),
            (400, "Bad room id".to_owned()),
            "{room}"
        );
        assert_eq!(
            refusal(writer.prune_unreferenced(room, &HashSet::new(), 1, 0)).0,
            400
        );
    }
    writer.add(ROOM, &upload("a", "", &[1; 6]), 1).unwrap();
    assert_eq!(
        refusal(writer.add(ROOM, &upload("b", "", &[1; 5]), 1)),
        (
            413,
            "This room has used its 2 GB of attachments; delete the room or older files".to_owned()
        )
    );
    writer.add(ROOM, &upload("b", "", &[1; 4]), 1).unwrap();
    assert_eq!(files.list(ROOM).len(), 2);
    assert_eq!(
        refusal(
            fixture
                .files()
                .writer(&mut LiveChat::new(fixture.root.clone()))
                .unwrap()
                .add(ROOM, &upload("big", "", &vec![0; MAX_FILE_BYTES + 1]), 1)
        ),
        (413, "A file can be at most 25 MB".to_owned())
    );
    let mut elsewhere = LiveChat::new(fixture.base.clone());
    assert!(matches!(files.writer(&mut elsewhere), Err(Error::Io(_))));
}

#[test]
fn a_shared_attachments_folder_holds_the_rooms_and_laptops_can_read_the_files() {
    let mut fixture = Fixture::new();
    let shared = fixture.base.join("workspace").join("attachments");
    let files = ChatFiles::new(
        fixture.root.clone(),
        Places {
            attachments: Some(shared.clone()),
            ..Places::default()
        },
    );
    let added = files
        .writer(&mut fixture.chat)
        .unwrap()
        .add(ROOM, &upload("a.png", "image/png", b"png"), 1)
        .unwrap();
    let stored = shared.join(ROOM).join(format!("{}-a.png", added.id));
    assert_eq!(fs::read(&stored).unwrap(), b"png");
    assert_eq!(mode(&stored), 0o444);
    assert_eq!(mode(&shared.join(ROOM).join("index.json")), 0o600);
    assert!(!fixture.root.join("chatroom-files").exists());
    let (served, bytes) = body(files.open(ROOM, &added.id).unwrap());
    assert_eq!(
        (served.inline, bytes.as_slice()),
        (Some("image/png"), b"png".as_slice())
    );

    // A relative setting is no setting, and a linked shared folder is refused, as at console start.
    let relative = ChatFiles::new(
        fixture.root.clone(),
        Places {
            attachments: Some("workspace/attachments".into()),
            ..Places::default()
        },
    );
    assert_eq!(relative.list(ROOM), []);
    let alias = fixture.base.join("alias");
    symlink(&shared, &alias).unwrap();
    let linked = ChatFiles::new(
        fixture.root.clone(),
        Places {
            attachments: Some(alias),
            ..Places::default()
        },
    );
    assert_eq!(linked.list(ROOM), []);
    assert!(matches!(
        linked
            .writer(&mut fixture.chat)
            .unwrap()
            .add(ROOM, &upload("b", "", b"x"), 1),
        Err(Error::Io(_))
    ));
}

#[test]
fn the_sweep_drops_old_unreferenced_uploads_and_only_forgets_links() {
    let mut fixture = Fixture::new();
    let target = fixture.base.join("plan.pdf");
    fs::write(&target, b"%PDF").unwrap();
    let files = fixture.files();
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    let kept = writer.add(ROOM, &upload("kept", "", b"k"), 100).unwrap();
    let stale = writer.add(ROOM, &upload("stale", "", b"s"), 100).unwrap();
    let fresh = writer.add(ROOM, &upload("fresh", "", b"f"), 900).unwrap();
    let checked = Checked {
        path: target.to_str().unwrap().to_owned(),
        real: target.to_str().unwrap().to_owned(),
        name: "plan.pdf".to_owned(),
        size: 10_000_000_000,
        kind: "application/pdf",
    };
    let link = writer.add_link(ROOM, &checked, "user", 100).unwrap();
    assert_eq!(link.link(), Some(checked.path.as_str()));
    assert!(fixture.index().ends_with(&format!(
        r#"{{"id":"{}","name":"plan.pdf","size":10000000000,"type":"application/pdf","at":100,"by":"user","stored":"","link":"{}"}}]"#,
        link.id, checked.path
    )));
    let referenced = HashSet::from([kept.id.clone()]);
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    assert_eq!(
        writer
            .prune_unreferenced(ROOM, &referenced, 1_000, 900)
            .unwrap(),
        0
    );
    assert_eq!(
        writer
            .prune_unreferenced(ROOM, &referenced, 1_001, 900)
            .unwrap(),
        2
    );
    assert_eq!(
        writer
            .prune_unreferenced(ROOM, &referenced, 1_001, 900)
            .unwrap(),
        0
    );
    assert_eq!(
        writer
            .prune_unreferenced("empty", &referenced, 1_001, 900)
            .unwrap(),
        0
    );
    let left = files
        .list(ROOM)
        .into_iter()
        .map(|file| file.id)
        .collect::<Vec<_>>();
    assert_eq!(left, [kept.id.clone(), fresh.id.clone()]);
    assert_eq!(names(&fixture.room()), {
        let mut expected = vec![
            format!("{}-fresh", fresh.id),
            format!("{}-kept", kept.id),
            "index.json".to_owned(),
        ];
        expected.sort();
        expected
    });
    assert!(!fixture.room().join(format!("{}-stale", stale.id)).exists());
    assert_eq!(fs::read(&target).unwrap(), b"%PDF");
    assert!(!fixture.root.join("chatroom-files").join("empty").exists());
}

#[test]
fn a_rewritten_index_cannot_move_a_read_or_a_removal_outside_the_room() {
    let mut fixture = Fixture::new();
    let secret = fixture.root.join("hook-secret");
    fs::write(&secret, b"secret").unwrap();
    fs::create_dir_all(fixture.room()).unwrap();
    symlink(&secret, fixture.room().join("b-link")).unwrap();
    fs::write(fixture.room().join("d-other"), b"not c").unwrap();
    let entry = |id: &str, stored: &str| json!({"id":id,"name":"n","size":6,"type":"text/plain","at":1,"by":"x","stored":stored});
    let index = json!([
        entry("a", "../../hook-secret"),
        entry("b", "b-link"),
        entry("c", "d-other"),
        entry("e", "e-missing"),
        {"id":"f","name":"n","size":-1,"type":"t","at":1,"stored":"f-x"},
        {"id":"g","name":"n","size":1.5,"type":"t","at":1,"stored":"g-x"},
    ]);
    fs::write(fixture.room().join("index.json"), index.to_string()).unwrap();
    let files = fixture.files();
    let listed = files
        .list(ROOM)
        .into_iter()
        .map(|file| file.id)
        .collect::<Vec<_>>();
    assert_eq!(listed, ["b", "e"]);
    for id in ["a", "b", "c", "e", "f", "g", "absent"] {
        assert!(
            matches!(files.open(ROOM, id).unwrap(), Opened::Missing),
            "{id}"
        );
    }
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    assert_eq!(
        writer
            .prune_unreferenced(ROOM, &HashSet::new(), 10, 1)
            .unwrap(),
        2
    );
    assert_eq!(fs::read(&secret).unwrap(), b"secret");
    assert_eq!(fs::read(fixture.room().join("d-other")).unwrap(), b"not c");
    assert!(fs::symlink_metadata(fixture.room().join("b-link")).is_err());
    // Entries this reader does not open are carried along, not dropped.
    let kept: Vec<Value> = serde_json::from_str(&fixture.index()).unwrap();
    let kept = kept
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(kept, ["a", "c", "f", "g"]);

    // A room folder that is a link is not followed either.
    let outside = fixture.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(
        outside.join("index.json"),
        json!([entry("z", "z-file")]).to_string(),
    )
    .unwrap();
    fs::write(outside.join("z-file"), b"zzzzzz").unwrap();
    symlink(&outside, fixture.root.join("chatroom-files").join("linked")).unwrap();
    assert_eq!(files.list("linked"), []);
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    assert!(matches!(
        writer.add("linked", &upload("a", "", b"x"), 1),
        Err(Error::Io(_))
    ));
    assert_eq!(names(&outside), ["index.json", "z-file"]);
}

#[test]
fn an_unreadable_index_reads_as_empty_and_is_set_aside_by_the_next_write() {
    let mut fixture = Fixture::new();
    fs::create_dir_all(fixture.room()).unwrap();
    fs::write(fixture.room().join("index.json"), b"{not a list").unwrap();
    let files = fixture.files();
    assert_eq!(files.list(ROOM), []);
    let added = files
        .writer(&mut fixture.chat)
        .unwrap()
        .add(ROOM, &upload("a", "", b"x"), 1)
        .unwrap();
    assert_eq!(files.list(ROOM), [added]);
    let aside = names(&fixture.room())
        .into_iter()
        .find(|name| name.starts_with("index.json.unreadable-"))
        .unwrap();
    assert_eq!(
        fs::read(fixture.room().join(aside)).unwrap(),
        b"{not a list"
    );
}

#[test]
fn images_and_real_video_are_shown_in_place_and_everything_else_is_a_download() {
    let mut fixture = Fixture::new();
    let files = fixture.files();
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    let mut inline = |name: &str, kind: &str, data: &[u8]| {
        let added = writer.add(ROOM, &upload(name, kind, data), 1).unwrap();
        body(files.open(ROOM, &added.id).unwrap()).0.inline
    };
    assert_eq!(inline("a.jpg", "image/JPEG", b"jpeg"), Some("image/jpeg"));
    assert_eq!(inline("a.svg", "image/svg+xml", b"<svg/>"), None);
    assert_eq!(inline("a.html", "text/html", b"<html>"), None);
    assert_eq!(
        inline("a.mp4", "video/mp4", b"\0\0\0\x18ftypmp42...."),
        Some("video/mp4")
    );
    assert_eq!(
        inline("b.mp4", "video/mp4", b"<html><script>alert(1)"),
        None
    );
    assert_eq!(inline("c.mp4", "video/mp4", b"short"), None);
    assert_eq!(inline("a.ogv", "video/ogg", b"OggS"), Some("video/ogg"));
}

fn emote<'a>(name: &'a str, scope: Scope<'a>, kind: &'a str, data: &'a [u8]) -> NewEmote<'a> {
    NewEmote {
        name,
        scope,
        kind,
        data,
    }
}

fn seen(files: &ChatFiles, room: &str) -> Vec<(String, String)> {
    files
        .emotes_for(room)
        .into_iter()
        .map(|emote| (emote.name, emote.scope))
        .collect()
}

fn pair(name: &str, scope: &str) -> (String, String) {
    (name.to_owned(), scope.to_owned())
}

fn image(files: &ChatFiles, room: &str, name: &str) -> (&'static str, Vec<u8>) {
    let image = files.emote_image(room, name).unwrap().unwrap();
    (image.kind, image.bytes)
}

/// A global `party` and `wave`, and the room's own `party`.
fn three_emotes(writer: &mut Writer<'_>) {
    let global = writer
        .add_emote(&emote("party", Scope::Global, "image/PNG", b"global"), 5)
        .unwrap();
    assert_eq!(global.scope, "global");
    assert!(global.global());
    writer
        .add_emote(&emote("wave", Scope::Global, "image/gif", b"wave"), 6)
        .unwrap();
    let own = writer
        .add_emote(&emote("party", Scope::Room(ROOM), "image/jpeg", b"room"), 7)
        .unwrap();
    assert_eq!((own.name.as_str(), own.scope.as_str()), ("party", ROOM));
}

#[test]
fn emotes_are_stored_and_listed_in_the_console_layout() {
    let mut fixture = Fixture::new();
    let files = fixture.files();
    let emotes = fixture.root.join("chatroom-emotes");
    three_emotes(&mut files.writer(&mut fixture.chat).unwrap());
    assert_eq!(
        fs::read_to_string(emotes.join("index.json")).unwrap(),
        concat!(
            r#"[{"name":"party","scope":"global","type":"image/png","file":"global/party.png","at":5},"#,
            r#"{"name":"wave","scope":"global","type":"image/gif","file":"global/wave.gif","at":6},"#,
            r#"{"name":"party","scope":"room-1","type":"image/jpeg","file":"room-1/party.jpg","at":7}]"#,
        )
    );
    assert_eq!(names(&emotes), ["global", "index.json", "room-1"]);
    assert_eq!(names(&emotes.join("global")), ["party.png", "wave.gif"]);
    assert_eq!(mode(&emotes.join("global").join("party.png")), 0o600);
    assert_eq!(mode(&emotes.join("index.json")), 0o600);
    assert_eq!(mode(&emotes.join("global")), 0o700);
    assert_eq!(
        seen(&files, ROOM),
        [pair("party", ROOM), pair("wave", "global")]
    );
    assert_eq!(
        seen(&files, "other"),
        [pair("party", "global"), pair("wave", "global")]
    );
    assert_eq!(
        image(&files, ROOM, "party"),
        ("image/jpeg", b"room".to_vec())
    );
    assert_eq!(
        image(&files, "other", "party"),
        ("image/png", b"global".to_vec())
    );
    assert!(files.emote_image(ROOM, "absent").unwrap().is_none());
}

#[test]
fn an_emote_is_replaced_and_removed_with_its_image() {
    let mut fixture = Fixture::new();
    let files = fixture.files();
    let emotes = fixture.root.join("chatroom-emotes");
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    three_emotes(&mut writer);

    // Another image type under the same name leaves one entry and one image.
    writer
        .add_emote(&emote("party", Scope::Global, "image/webp", b"webp"), 8)
        .unwrap();
    assert_eq!(names(&emotes.join("global")), ["party.webp", "wave.gif"]);
    assert_eq!(
        image(&files, "other", "party"),
        ("image/webp", b"webp".to_vec())
    );
    assert_eq!(
        seen(&files, "other"),
        [pair("wave", "global"), pair("party", "global")]
    );

    assert!(!writer.remove_emote("party", Scope::Room("other")).unwrap());
    assert!(writer.remove_emote("party", Scope::Room(ROOM)).unwrap());
    assert!(!writer.remove_emote("party", Scope::Room(ROOM)).unwrap());
    assert!(names(&emotes.join(ROOM)).is_empty());
    assert_eq!(
        seen(&files, ROOM),
        [pair("wave", "global"), pair("party", "global")]
    );
    assert!(writer.remove_emote("wave", Scope::Global).unwrap());
    assert_eq!(names(&emotes.join("global")), ["party.webp"]);
    assert_eq!(seen(&files, ROOM), [pair("party", "global")]);
}

#[test]
fn emotes_are_refused_as_the_console_refuses_them() {
    let mut fixture = Fixture::new();
    let files = fixture.files();
    let mut writer = files.writer(&mut fixture.chat).unwrap();
    let big = vec![0; MAX_EMOTE_BYTES + 1];
    for (name, scope, kind, data, status, error) in [
        (
            "P",
            Scope::Global,
            "image/png",
            b"x".as_slice(),
            400,
            "An emote name is 2-32 lowercase letters, digits or underscores",
        ),
        (
            "has-dash",
            Scope::Global,
            "image/png",
            b"x",
            400,
            "An emote name is 2-32 lowercase letters, digits or underscores",
        ),
        (
            "ok",
            Scope::Global,
            "image/svg+xml",
            b"x",
            415,
            "An emote is a PNG, GIF, WebP or JPEG image",
        ),
        (
            "ok",
            Scope::Global,
            "",
            b"x",
            415,
            "An emote is a PNG, GIF, WebP or JPEG image",
        ),
        (
            "ok",
            Scope::Global,
            "image/png",
            b"",
            413,
            "An emote image can be at most 256 KB",
        ),
        (
            "ok",
            Scope::Global,
            "image/png",
            big.as_slice(),
            413,
            "An emote image can be at most 256 KB",
        ),
        (
            "ok",
            Scope::Room("../x"),
            "image/png",
            b"x",
            400,
            "Bad room id",
        ),
    ] {
        let emote = NewEmote {
            name,
            scope,
            kind,
            data,
        };
        assert_eq!(
            refusal(writer.add_emote(&emote, 1)),
            (status, error.to_owned()),
            "{name}"
        );
    }
    assert!(
        !fixture
            .root
            .join("chatroom-emotes")
            .join("index.json")
            .exists()
    );
    assert!(!writer.remove_emote("ok", Scope::Global).unwrap());
}

#[test]
fn an_emote_entry_from_the_console_is_usable_and_a_strange_one_serves_no_image() {
    let fixture = Fixture::new();
    let emotes = fixture.root.join("chatroom-emotes");
    fs::create_dir_all(emotes.join("global")).unwrap();
    fs::write(emotes.join("global").join("ok.png"), b"png").unwrap();
    fs::write(fixture.root.join("hook-secret"), b"secret").unwrap();
    fs::write(
        emotes.join("index.json"),
        json!([
            {"name":"ok","scope":"global","type":"image/png","file":"global/ok.png","at":1},
            {"name":"bare","scope":"general"},
            {"name":"escape","scope":"global","type":"image/png","file":"../hook-secret","at":1},
            {"name":"cross","scope":"general","type":"image/png","file":"global/ok.png","at":1},
            {"name":"html","scope":"global","type":"text/html","file":"global/ok.png","at":1},
        ])
        .to_string(),
    )
    .unwrap();
    let files = fixture.files();
    let seen = files
        .emotes_for("general")
        .into_iter()
        .map(|emote| emote.name)
        .collect::<Vec<_>>();
    assert_eq!(seen, ["bare", "cross", "ok", "escape", "html"]);
    assert_eq!(
        files.emote_image("general", "ok").unwrap().unwrap().bytes,
        b"png"
    );
    for name in ["bare", "escape", "cross", "html"] {
        assert!(
            files.emote_image("general", name).unwrap().is_none(),
            "{name}"
        );
    }
}

struct Drive {
    fixture: Fixture,
    shared: PathBuf,
    laptop: PathBuf,
    plan: String,
}

fn drive() -> Drive {
    let fixture = Fixture::new();
    let (shared, laptop) = (fixture.base.join("shared"), fixture.base.join("laptop"));
    fs::create_dir_all(shared.join("reports")).unwrap();
    fs::create_dir_all(shared.join(".private")).unwrap();
    fs::create_dir_all(&laptop).unwrap();
    fs::write(shared.join("reports").join("plan.pdf"), b"%PDF-1.4 first").unwrap();
    fs::write(shared.join(".private").join("notes.txt"), b"hidden").unwrap();
    fs::write(shared.join("reports").join(".env"), b"KEY=1").unwrap();
    fs::write(shared.join("reports").join("credentials.json"), b"{}").unwrap();
    fs::write(laptop.join("local.txt"), b"local").unwrap();
    symlink(
        laptop.join("local.txt"),
        shared.join("reports").join("escape.txt"),
    )
    .unwrap();
    symlink(
        shared.join("reports").join("plan.pdf"),
        shared.join("reports").join("alias.pdf"),
    )
    .unwrap();
    let plan = shared
        .join("reports")
        .join("plan.pdf")
        .to_str()
        .unwrap()
        .to_owned();
    Drive {
        fixture,
        shared,
        laptop,
        plan,
    }
}

fn with_workspace(fixture: &Fixture, workspace: Option<&Path>) -> ChatFiles {
    ChatFiles::new(
        fixture.root.clone(),
        Places {
            workspace: workspace.map(Path::to_owned),
            ..Places::default()
        },
    )
}

#[test]
fn only_a_regular_file_on_the_shared_drive_can_be_linked() {
    let drive = drive();
    let files = with_workspace(&drive.fixture, Some(&drive.shared));
    let text = |path: PathBuf| path.to_str().unwrap().to_owned();
    assert_eq!(
        files.check_link(&drive.plan),
        Ok(Checked {
            path: drive.plan.clone(),
            real: drive.plan.clone(),
            name: "plan.pdf".to_owned(),
            size: 14,
            kind: "application/pdf",
        })
    );
    let shared = text(drive.shared.clone());
    for (path, status) in [
        (text(drive.laptop.join("local.txt")), 403),
        ("reports/plan.pdf".to_owned(), 400),
        (format!("{shared}/reports/../reports/plan.pdf"), 400),
        (format!("{shared}//reports/plan.pdf"), 400),
        (format!("{shared}/reports/plan.pdf/"), 400),
        (format!("{shared}/reports/plan\n.pdf"), 400),
        (format!("{shared}/{}", "a".repeat(4097)), 400),
        (format!("{shared}/.private/notes.txt"), 403),
        (format!("{shared}/reports/.env"), 403),
        (format!("{shared}/reports/credentials.json"), 403),
        (format!("{shared}/reports/escape.txt"), 403),
        (format!("{shared}/reports/alias.pdf"), 403),
        (format!("{shared}/reports"), 400),
        (format!("{shared}/reports/gone.pdf"), 404),
        (format!("{shared}-sibling/plan.pdf"), 403),
        (shared.clone(), 403),
    ] {
        assert_eq!(
            files.check_link(&path).unwrap_err().status,
            status,
            "{path}"
        );
    }
    assert_eq!(
        files
            .check_link(&text(drive.laptop.join("local.txt")))
            .unwrap_err()
            .error,
        format!(
            "Only files on the shared drive ({shared}) can be linked. Attach a copy of a laptop-local file instead."
        )
    );
    let unset = with_workspace(&drive.fixture, None);
    assert_eq!(unset.check_link(&drive.plan).unwrap_err().status, 409);

    // The path stays as laptops see it when the shared root is itself a link; the real file is opened.
    let mount = drive.fixture.base.join("mount");
    symlink(&drive.shared, &mount).unwrap();
    let mounted = with_workspace(&drive.fixture, Some(&mount));
    let seen = format!("{}/reports/plan.pdf", mount.to_str().unwrap());
    let checked = mounted.check_link(&seen).unwrap();
    assert_eq!((checked.path, checked.real), (seen, drive.plan.clone()));
}

#[test]
fn a_linked_file_is_read_live_and_refused_once_it_is_no_longer_the_file_itself() {
    let mut drive = drive();
    let files = with_workspace(&drive.fixture, Some(&drive.shared));
    let checked = files.check_link(&drive.plan).unwrap();
    let link = files
        .writer(&mut drive.fixture.chat)
        .unwrap()
        .add_link(ROOM, &checked, "user", 1)
        .unwrap();
    assert_eq!(
        (link.name.as_str(), link.size, link.kind.as_str()),
        ("plan.pdf", 14, "application/pdf")
    );
    assert_eq!(names(&drive.fixture.room()), ["index.json"]);
    let (served, bytes) = body(files.open(ROOM, &link.id).unwrap());
    assert_eq!(
        (bytes.as_slice(), served.size, served.linked),
        (b"%PDF-1.4 first".as_slice(), 14, true)
    );

    fs::write(&drive.plan, b"%PDF-1.4 second, longer").unwrap();
    let (served, bytes) = body(files.open(ROOM, &link.id).unwrap());
    assert_eq!(
        (bytes.as_slice(), served.size),
        (b"%PDF-1.4 second, longer".as_slice(), 23)
    );

    fs::remove_file(&drive.plan).unwrap();
    symlink(drive.laptop.join("local.txt"), &drive.plan).unwrap();
    let Opened::Blocked(refusal) = files.open(ROOM, &link.id).unwrap() else {
        panic!("a link to a laptop file was followed");
    };
    assert_eq!(refusal.status, 403);
    fs::remove_file(&drive.plan).unwrap();
    assert!(matches!(
        files.open(ROOM, &link.id).unwrap(),
        Opened::Missing
    ));

    // Without a shared drive the link is not readable at all.
    fs::write(&drive.plan, b"back").unwrap();
    let unset = with_workspace(&drive.fixture, None);
    assert!(matches!(
        unset.open(ROOM, &link.id).unwrap(),
        Opened::Missing
    ));
}
