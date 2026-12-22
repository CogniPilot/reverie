//! Chat attachments and emotes from the standalone Office, in the console's on-disk layout.
use super::{Fixture, PASSWORD, Raw, Running, mutate, read, seed_with_history};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

const EMOTES: &str = "/api/chatrooms/general/emotes";
const FILES: &str = "/api/chatrooms/general/files";
const LINKS: &str = "/api/chatrooms/general/links";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-not-really-a-picture";

/// Raw bytes from this console's own page, as the browser uploads a file.
async fn send(office: &Running, method: &str, path: &str, cookie: &str, body: &[u8]) -> Raw {
    office
        .raw(
            method,
            path,
            body,
            &[
                ("cookie", cookie),
                ("origin", &format!("http://{}", office.authority)),
                ("content-type", "application/octet-stream"),
            ],
        )
        .await
}

async fn fetch(office: &Running, path: &str, cookie: &str, range: Option<&str>) -> Raw {
    let mut headers = vec![("cookie", cookie)];
    if let Some(range) = range {
        headers.push(("range", range));
    }
    office.raw("GET", path, b"", &headers).await
}

fn json_of(raw: &Raw) -> Value {
    serde_json::from_slice(&raw.body).unwrap()
}

fn header<'a>(raw: &'a Raw, name: &str) -> &'a str {
    raw.headers
        .get(name)
        .map_or("", |value| value.to_str().unwrap())
}

/// The status, the console's error code and its message.
fn refused(raw: &Raw) -> (u16, String, String) {
    let body = json_of(raw);
    assert_eq!(body["success"], false, "{body}");
    let text = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
    (raw.status, text("errorCode"), text("error"))
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[tokio::test]
async fn the_owner_adds_lists_shows_and_removes_emotes() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let own = format!("{EMOTES}?name=party&type=image%2Fpng&scope=room");
    let added = send(&office, "POST", &own, &owner, PNG).await;
    assert_eq!(added.status, 200, "{}", json_of(&added));
    assert_eq!(
        json_of(&added)["data"],
        json!({"emote":{"name":"party","scope":"general"}})
    );
    let shared = format!("{EMOTES}?name=wave&type=image/gif&scope=global");
    let added = send(&office, "POST", &shared, &owner, b"GIF89a").await;
    assert_eq!(
        json_of(&added)["data"],
        json!({"emote":{"name":"wave","scope":"global"}})
    );

    let listed = read(&office, EMOTES, &owner).await;
    assert_eq!(listed.status, 200, "{}", listed.json);
    assert_eq!(
        listed.json["data"],
        json!({"emotes":[{"name":"party","scope":"room"},{"name":"wave","scope":"global"}]})
    );
    let elsewhere = read(&office, "/api/chatrooms/dm/emotes", &owner).await;
    assert_eq!(
        elsewhere.json["data"]["emotes"],
        json!([{"name":"wave","scope":"global"}])
    );
    let image = fetch(&office, &format!("{EMOTES}/party/image"), &owner, None).await;
    assert_eq!((image.status, image.body.as_ref()), (200, PNG));
    assert_eq!(header(&image, "content-type"), "image/png");
    assert_eq!(header(&image, "x-content-type-options"), "nosniff");
    assert_eq!(
        header(&image, "content-security-policy"),
        "default-src 'none'; sandbox"
    );
    assert_eq!(header(&image, "cache-control"), "private, max-age=3600");

    let stored = fixture.0.join("chatroom-emotes");
    assert_eq!(fs::read(stored.join("general/party.png")).unwrap(), PNG);
    assert_eq!(fs::read(stored.join("global/wave.gif")).unwrap(), b"GIF89a");
    let index: Value =
        serde_json::from_slice(&fs::read(stored.join("index.json")).unwrap()).unwrap();
    assert_eq!(index[0]["file"], "general/party.png");
    assert_eq!(index[1]["type"], "image/gif");
    assert_eq!(mode(&stored.join("index.json")), 0o600);

    // The reaction check reads the same store.
    let react = "/api/chatrooms/general/messages/first/reactions";
    let reacted = mutate(&office, "POST", react, &owner, json!({"emoji":":party:"})).await;
    assert_eq!(reacted.status, 200, "{}", reacted.json);
    let absent = mutate(&office, "POST", react, &owner, json!({"emoji":":nope:"})).await;
    assert_eq!(absent.json["error"], "No emote :nope: in this room");
    office.stop().await;

    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let listed = read(&office, EMOTES, &owner).await;
    assert_eq!(listed.json["data"]["emotes"].as_array().unwrap().len(), 2);
    let room = format!("{EMOTES}/party?scope=room");
    let removed = send(&office, "DELETE", &room, &owner, b"").await;
    assert_eq!(
        (removed.status, json_of(&removed)["data"].clone()),
        (200, json!({"name":"party"}))
    );
    let again = send(&office, "DELETE", &room, &owner, b"").await;
    assert_eq!(
        refused(&again),
        (404, "NOT_FOUND".into(), "No such emote".into())
    );
    // A global emote is removed only as a global one.
    let wrong = send(&office, "DELETE", &format!("{EMOTES}/wave"), &owner, b"").await;
    assert_eq!(wrong.status, 404);
    let global = format!("{EMOTES}/wave?scope=global");
    assert_eq!(
        send(&office, "DELETE", &global, &owner, b"").await.status,
        200
    );
    assert_eq!(
        read(&office, EMOTES, &owner).await.json["data"]["emotes"],
        json!([])
    );
    assert!(!stored.join("general/party.png").exists());
    assert!(!stored.join("global/wave.gif").exists());
    office.stop().await;
}

/// The same request from a page of another site, which no browser write may be.
async fn from_elsewhere(office: &Running, method: &str, path: &str, owner: &str) -> u16 {
    let headers = [
        ("cookie", owner),
        ("origin", "http://elsewhere.example"),
        ("content-type", "application/octet-stream"),
    ];
    office.raw(method, path, PNG, &headers).await.status
}

/// The refusal for raw bytes sent to `path`, as status, code and message.
async fn bytes_refused(office: &Running, path: &str, owner: &str, body: &[u8]) -> (u16, String) {
    let (status, code, error) = refused(&send(office, "POST", path, owner, body).await);
    assert_eq!(code, "INVALID_INPUT", "{path}");
    (status, error)
}

#[tokio::test]
async fn only_the_owner_on_this_site_changes_or_sees_emotes() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let add = format!("{EMOTES}?name=party&type=image/png");
    let remove = format!("{EMOTES}/party");
    let image = format!("{remove}/image");
    assert_eq!(send(&office, "POST", &add, &owner, PNG).await.status, 200);

    let by_guest = refused(&send(&office, "POST", &add, &guest, PNG).await);
    let only_owner = "Only the user adds emotes".to_owned();
    assert_eq!(by_guest, (403, "FORBIDDEN".into(), only_owner));
    let by_guest = refused(&send(&office, "DELETE", &remove, &guest, b"").await);
    assert_eq!(by_guest.2, "You cannot remove emotes here (emotes.remove)");
    assert_eq!(read(&office, EMOTES, &guest).await.status, 403);
    assert_eq!(fetch(&office, &image, &guest, None).await.status, 403);
    assert_eq!(fetch(&office, &image, "", None).await.status, 401);
    assert_eq!(from_elsewhere(&office, "POST", &add, &owner).await, 403);
    assert_eq!(
        from_elsewhere(&office, "DELETE", &remove, &owner).await,
        403
    );
    let unsigned = [("cookie", owner.as_str())];
    let unsigned = office.raw("DELETE", &remove, b"", &unsigned).await;
    assert_eq!(unsigned.status, 403);

    for room in ["missing", "archived", "agents", "personal"] {
        let emotes = format!("/api/chatrooms/{room}/emotes");
        let add = format!("{emotes}?name=party&type=image/png&scope=global");
        let added = send(&office, "POST", &add, &owner, PNG).await;
        assert_eq!(added.status, 404, "{room}");
        assert_eq!(read(&office, &emotes, &owner).await.status, 404, "{room}");
        let image = fetch(&office, &format!("{emotes}/party/image"), &owner, None).await;
        assert_eq!(image.status, 404, "{room}");
        let remove = format!("{emotes}/party?scope=global");
        let removed = send(&office, "DELETE", &remove, &owner, b"").await;
        assert_eq!(removed.status, 404, "{room}");
    }
    let absent = fetch(&office, &format!("{EMOTES}/absent/image"), &owner, None).await;
    let no_emote = (404, "NOT_FOUND".to_owned(), "No such emote".to_owned());
    assert_eq!(refused(&absent), no_emote);
    assert_eq!(
        read(&office, EMOTES, &owner).await.json["data"]["emotes"],
        json!([{"name":"party","scope":"room"}])
    );
    office.stop().await;
}

#[tokio::test]
async fn a_malformed_emote_is_refused_in_the_consoles_words() {
    const NAME: &str = "An emote name is 2-32 lowercase letters, digits or underscores";
    const KIND: &str = "An emote is a PNG, GIF, WebP or JPEG image";
    const SIZE: &str = "An emote image can be at most 256 KB";
    const ONCE: &str = "Send each of name, type and scope once";
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let big = vec![0; 256 * 1024 + 1];
    for (query, body, status, error) in [
        ("name=P&type=image/png", PNG, 400, NAME),
        ("type=image/png", PNG, 400, NAME),
        ("name=ok&type=image/svg%2Bxml", PNG, 415, KIND),
        ("name=ok", PNG, 415, KIND),
        ("name=ok&type=image/png", b"".as_slice(), 413, SIZE),
        ("name=ok&type=image/png", big.as_slice(), 413, SIZE),
        ("name=ok&name=other&type=image/png", PNG, 400, ONCE),
        ("name=%zz&type=image/png", PNG, 400, ONCE),
    ] {
        let reply = bytes_refused(&office, &format!("{EMOTES}?{query}"), &owner, body).await;
        assert_eq!(reply, (status, error.to_owned()), "{query}");
    }
    let add = format!("{EMOTES}?name=ok&type=image/png");
    let as_json = mutate(&office, "POST", &add, &owner, json!({})).await;
    assert_eq!(as_json.status, 400, "{}", as_json.json);
    assert_eq!(
        as_json.json["error"],
        "Send the image as application/octet-stream"
    );
    assert_eq!(
        read(&office, EMOTES, &owner).await.json["data"]["emotes"],
        json!([])
    );
    assert!(!fixture.0.join("chatroom-emotes").exists());
    office.stop().await;
}

fn patterned(length: usize) -> Vec<u8> {
    (0..length).map(|index| (index % 251) as u8).collect()
}

/// Upload a file to the general channel and return its id.
async fn upload(office: &Running, owner: &str, query: &str, body: &[u8]) -> String {
    let saved = send(office, "POST", &format!("{FILES}?{query}"), owner, body).await;
    assert_eq!(saved.status, 200, "{}", json_of(&saved));
    assert_eq!(header(&saved, "connection"), "close");
    let file = json_of(&saved)["data"]["file"].clone();
    assert_eq!(file["size"], body.len());
    assert!(file.get("linked").is_none(), "{file}");
    file["id"].as_str().unwrap().to_owned()
}

/// Store a message in the general channel that names the files, deleted or not.
fn name_in_a_message(root: &Path, message: &str, files: &[&str], deleted: bool) {
    let attachments = files.iter().map(|id| json!({"id": id})).collect::<Vec<_>>();
    let mut data = json!({
        "id": message, "roomId": "general", "at": 150, "text": "With files",
        "from": {"kind":"user","name":"Owner","humanId":"owner","mark":"owner_typed"},
    });
    if deleted {
        data["deleted"] = json!({"at": 160, "attachments": attachments});
    } else {
        data["attachments"] = json!(attachments);
    }
    rusqlite::Connection::open(root.join("chat.db"))
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO messages VALUES ('general', ?1, 150, ?2)",
            [message, &data.to_string()],
        )
        .unwrap();
}

#[tokio::test]
async fn the_owner_uploads_a_file_and_reads_it_back_whole_or_in_ranges() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let bytes = patterned(300_000);
    let id = upload(
        &office,
        &owner,
        "name=..%2Fplan%20v2%3F.txt&type=Text%2FPlain",
        &bytes,
    )
    .await;
    let folder = fixture.0.join("chatroom-files/general");
    let stored = folder.join(format!("{id}-plan v2_.txt"));
    assert_eq!(fs::read(&stored).unwrap(), bytes);
    assert_eq!(mode(&stored), 0o600);
    // The index is the console's, key for key.
    let index = fs::read_to_string(folder.join("index.json")).unwrap();
    let head =
        format!(r#"[{{"id":"{id}","name":"plan v2_.txt","size":300000,"type":"text/plain","at":"#);
    let tail = format!(r#","by":"user","stored":"{id}-plan v2_.txt"}}]"#);
    let at = index
        .strip_prefix(&head)
        .and_then(|rest| rest.strip_suffix(&tail))
        .unwrap_or_else(|| panic!("{index}"));
    assert!(at.parse::<u64>().is_ok(), "{index}");
    assert_eq!(mode(&folder.join("index.json")), 0o600);

    let path = format!("{FILES}/{id}");
    let whole = fetch(&office, &path, &owner, None).await;
    assert_eq!(whole.status, 200);
    assert_eq!(whole.body.as_ref(), bytes.as_slice());
    for (name, value) in [
        ("content-type", "application/octet-stream"),
        (
            "content-disposition",
            "attachment; filename*=UTF-8''plan%20v2_.txt",
        ),
        ("content-length", "300000"),
        ("accept-ranges", "bytes"),
        ("cache-control", "private, max-age=86400"),
        ("content-security-policy", "default-src 'none'; sandbox"),
        ("x-content-type-options", "nosniff"),
        ("content-range", ""),
    ] {
        assert_eq!(header(&whole, name), value, "{name}");
    }
    for (range, start, end) in [
        ("bytes=100-199", 100, 199),
        ("bytes=299000-", 299_000, 299_999),
        ("bytes=-70000", 230_000, 299_999),
        ("bytes=0-0", 0, 0),
        ("bytes=250000-900000", 250_000, 299_999),
    ] {
        let part = fetch(&office, &path, &owner, Some(range)).await;
        assert_eq!(part.status, 206, "{range}");
        assert_eq!(part.body.as_ref(), &bytes[start..=end], "{range}");
        assert_eq!(
            header(&part, "content-range"),
            format!("bytes {start}-{end}/300000")
        );
        assert_eq!(
            header(&part, "content-length"),
            (end - start + 1).to_string()
        );
    }
    let outside = fetch(&office, &path, &owner, Some("bytes=300000-")).await;
    assert_eq!((outside.status, outside.body.len()), (416, 0));
    assert_eq!(header(&outside, "content-range"), "bytes */300000");
    // A range this Office does not honour sends the whole file.
    let several = fetch(&office, &path, &owner, Some("bytes=0-9,20-29")).await;
    assert_eq!((several.status, several.body.len()), (200, 300_000));
    office.stop().await;

    // The file is still there for a later Office over the same data.
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let part = fetch(&office, &path, &owner, Some("bytes=5-9")).await;
    assert_eq!((part.status, part.body.as_ref()), (206, &bytes[5..=9]));
    office.stop().await;
}

#[tokio::test]
async fn only_safe_images_and_playable_video_are_shown_inline() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let mp4 = b"\0\0\0\x18ftypisom\0\0\0\0isomavc1-and-frames";
    for (query, body, kind, disposition) in [
        (
            "name=shot.png&type=image/png",
            PNG,
            "image/png",
            "inline; filename*=UTF-8''shot.png",
        ),
        (
            "name=clip.mp4&type=video/mp4",
            mp4.as_slice(),
            "video/mp4",
            "inline; filename*=UTF-8''clip.mp4",
        ),
        // A type the browser could run, and a video that is not what it says, are downloads.
        (
            "name=art.svg&type=image/svg%2Bxml",
            PNG,
            "application/octet-stream",
            "attachment; filename*=UTF-8''art.svg",
        ),
        (
            "name=fake.mp4&type=video/mp4",
            PNG,
            "application/octet-stream",
            "attachment; filename*=UTF-8''fake.mp4",
        ),
        (
            "name=page.html&type=text/html",
            b"<script>".as_slice(),
            "application/octet-stream",
            "attachment; filename*=UTF-8''page.html",
        ),
        (
            "type=image/png",
            PNG,
            "image/png",
            "inline; filename*=UTF-8''file",
        ),
        (
            "name=%C3%A9t%C3%A9.png",
            PNG,
            "application/octet-stream",
            "attachment; filename*=UTF-8''%C3%A9t%C3%A9.png",
        ),
    ] {
        let id = upload(&office, &owner, query, body).await;
        let sent = fetch(&office, &format!("{FILES}/{id}"), &owner, None).await;
        assert_eq!((sent.status, sent.body.as_ref()), (200, body), "{query}");
        assert_eq!(header(&sent, "content-type"), kind, "{query}");
        assert_eq!(header(&sent, "content-disposition"), disposition, "{query}");
    }
    office.stop().await;
}

#[tokio::test]
async fn a_file_only_a_deleted_message_names_is_kept_and_not_served() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let buried = upload(&office, &owner, "name=buried.txt", b"buried").await;
    let shared = upload(&office, &owner, "name=shared.txt", b"shared").await;
    let loose = upload(&office, &owner, "name=loose.txt", b"loose").await;
    name_in_a_message(&fixture.0, "gone", &[&buried, &shared], true);
    name_in_a_message(&fixture.0, "kept", &[&shared], false);
    let status = async |id: &str| {
        fetch(&office, &format!("{FILES}/{id}"), &owner, None)
            .await
            .status
    };
    let hidden = fetch(&office, &format!("{FILES}/{buried}"), &owner, None).await;
    assert_eq!(
        refused(&hidden),
        (404, "NOT_FOUND".into(), "No such file".into())
    );
    assert_eq!((status(&shared).await, status(&loose).await), (200, 200));

    // An upload nobody attached within the hour is swept by the next upload; a named one is kept.
    let folder = fixture.0.join("chatroom-files/general");
    let index = folder.join("index.json");
    let mut entries: Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
    for entry in entries.as_array_mut().unwrap() {
        entry["at"] = json!(1);
    }
    fs::write(&index, entries.to_string()).unwrap();
    let fresh = upload(&office, &owner, "name=fresh.txt", b"fresh").await;
    assert_eq!(status(&loose).await, 404);
    assert_eq!((status(&shared).await, status(&fresh).await), (200, 200));
    let left = fs::read_dir(&folder).unwrap().count();
    assert_eq!(left, 4, "the index, the two named files and the fresh one");
    // A restore serves the buried file again.
    name_in_a_message(&fixture.0, "gone", &[&buried, &shared], false);
    assert_eq!(status(&buried).await, 200);
    office.stop().await;
}

#[tokio::test]
async fn only_the_owner_on_this_site_attaches_or_reads_files() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let id = upload(&office, &owner, "name=notes.txt", b"notes").await;
    let path = format!("{FILES}/{id}");

    let by_guest = send(
        &office,
        "POST",
        &format!("{FILES}?name=a.txt"),
        &guest,
        b"a",
    )
    .await;
    let join_first = "Join the room before attaching files".to_owned();
    assert_eq!(refused(&by_guest), (403, "FORBIDDEN".into(), join_first));
    assert_eq!(fetch(&office, &path, &guest, None).await.status, 403);
    assert_eq!(fetch(&office, &path, "", None).await.status, 401);
    assert_eq!(from_elsewhere(&office, "POST", FILES, &owner).await, 403);

    let empty = bytes_refused(&office, FILES, &owner, b"").await;
    assert_eq!(empty, (400, "Empty file".to_owned()));
    let as_json = mutate(&office, "POST", FILES, &owner, json!({})).await;
    assert_eq!(as_json.status, 400, "{}", as_json.json);
    assert_eq!(
        as_json.json["error"],
        "Send the file as application/octet-stream"
    );
    let too_big = vec![0; 25 * 1024 * 1024 + 1];
    let too_big = bytes_refused(&office, FILES, &owner, &too_big).await;
    assert_eq!(too_big, (413, "A file can be at most 25 MB".to_owned()));
    let twice = format!("{FILES}?name=a&name=b");
    assert_eq!(bytes_refused(&office, &twice, &owner, b"a").await.0, 400);

    for room in ["missing", "archived", "agents", "personal"] {
        let files = format!("/api/chatrooms/{room}/files");
        let added = send(&office, "POST", &files, &owner, b"a").await;
        assert_eq!(added.status, 404, "{room}");
        let sent = fetch(&office, &format!("{files}/{id}"), &owner, None).await;
        assert_eq!(sent.status, 404, "{room}");
    }
    // A file belongs to its room, and only an id names it.
    let no_file = (404, "NOT_FOUND".to_owned(), "No such file".to_owned());
    for file in [
        format!("/api/chatrooms/dm/files/{id}"),
        format!("{FILES}/index.json"),
        format!("{FILES}/..%2Fgeneral%2Findex.json"),
        format!("{FILES}/00000000-0000-4000-8000-000000000000"),
    ] {
        let absent = fetch(&office, &file, &owner, None).await;
        assert_eq!(refused(&absent), no_file, "{file}");
    }
    let sent = fetch(&office, &path, &owner, None).await;
    assert_eq!(sent.body.as_ref(), b"notes");
    let stored = fs::read_dir(fixture.0.join("chatroom-files/general")).unwrap();
    assert_eq!(stored.count(), 2, "the index and the one file");
    office.stop().await;
}

/// A shared drive with a report, a hidden folder, a secret and a symlink, and an Office that knows it.
async fn office_with_a_drive(data: &Fixture) -> (Running, Fixture, String) {
    let drive = Fixture::new();
    let shared = fs::canonicalize(&drive.0).unwrap();
    fs::create_dir(shared.join("reports")).unwrap();
    fs::create_dir(shared.join(".hidden")).unwrap();
    fs::write(shared.join("reports/Q3 summary.png"), PNG).unwrap();
    fs::write(shared.join("reports/real.png"), PNG).unwrap();
    fs::write(shared.join(".hidden/notes.txt"), b"hidden").unwrap();
    fs::write(shared.join("reports/credentials.json"), b"{}").unwrap();
    std::os::unix::fs::symlink(
        shared.join("reports/real.png"),
        shared.join("reports/alias.png"),
    )
    .unwrap();
    let env = [("REVERIE_SHARED_WORKSPACE_PATH", shared.as_os_str())];
    let office = Running::with_env(&data.0, false, &env).await;
    let root = shared.to_str().unwrap().to_owned();
    (office, drive, root)
}

#[tokio::test]
async fn the_owner_links_a_shared_drive_file_and_reads_it_live() {
    let fixture = seed_with_history(false);
    let (office, _drive, root) = office_with_a_drive(&fixture).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let report = format!("{root}/reports/Q3 summary.png");
    let linked = mutate(&office, "POST", LINKS, &owner, json!({"path": report})).await;
    assert_eq!(linked.status, 200, "{}", linked.json);
    let file = &linked.json["data"]["file"];
    let id = file["id"].as_str().unwrap();
    assert_eq!(
        file,
        &json!({"id": id, "name": "Q3 summary.png", "size": PNG.len(), "type": "image/png", "linked": true})
    );
    let index = fixture.0.join("chatroom-files/general/index.json");
    let entries: Value = serde_json::from_slice(&fs::read(index).unwrap()).unwrap();
    assert_eq!(entries[0]["link"], report.as_str());
    assert_eq!(entries[0]["stored"], "");

    let path = format!("{FILES}/{id}");
    let sent = fetch(&office, &path, &owner, None).await;
    assert_eq!((sent.status, sent.body.as_ref()), (200, PNG));
    assert_eq!(header(&sent, "cache-control"), "no-store");
    assert_eq!(header(&sent, "content-type"), "image/png");
    assert_eq!(
        header(&sent, "content-disposition"),
        "inline; filename*=UTF-8''Q3%20summary.png"
    );
    // The link is read live: a later edit shows, and a file that went away is gone.
    fs::write(&report, b"\x89PNG\r\n\x1a\n-edited").unwrap();
    let edited = fetch(&office, &path, &owner, Some("bytes=-6")).await;
    assert_eq!(edited.status, 206);
    assert_eq!(edited.body.as_ref(), b"edited");
    fs::remove_file(&report).unwrap();
    assert_eq!(fetch(&office, &path, &owner, None).await.status, 404);
    fs::write(&report, PNG).unwrap();
    assert_eq!(fetch(&office, &path, &owner, None).await.status, 200);
    office.stop().await;

    // Without a shared drive nothing can be linked, and an existing link is not read.
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let unset = mutate(&office, "POST", LINKS, &owner, json!({"path": report})).await;
    assert_eq!(unset.status, 409, "{}", unset.json);
    assert_eq!(unset.json["errorCode"], "INVALID_INPUT");
    assert_eq!(fetch(&office, &path, &owner, None).await.status, 404);
    office.stop().await;
}

#[tokio::test]
async fn a_link_outside_the_rules_is_refused_in_the_consoles_words() {
    const ABSOLUTE: &str = "Link a file by its absolute path on the shared drive.";
    const SHAPE: &str = "Send { path } with the file's absolute shared-drive path";
    let fixture = seed_with_history(false);
    let (office, _drive, root) = office_with_a_drive(&fixture).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let guest = office.login("invited", PASSWORD).await.cookie();
    let at = |name: &str| json!({"path": format!("{root}/{name}")});
    let missing = "That file does not exist on the shared drive.";
    let symlink = "Symlinks cannot be linked. Link the file itself.";
    let hidden = "Hidden files and folders cannot be linked.";
    for (body, status, code, error) in [
        (at("reports/absent.txt"), 404, "NOT_FOUND", missing),
        (at(".hidden/notes.txt"), 403, "FORBIDDEN", hidden),
        (at("reports/alias.png"), 403, "FORBIDDEN", symlink),
        (
            at("reports/credentials.json"),
            403,
            "FORBIDDEN",
            "Access to this file is blocked.",
        ),
        (
            at("reports"),
            400,
            "INVALID_INPUT",
            "Only a file can be linked, not a folder.",
        ),
        (json!({"path": "reports/x"}), 400, "INVALID_INPUT", ABSOLUTE),
        (
            at("reports/../reports/real.png"),
            400,
            "INVALID_INPUT",
            ABSOLUTE,
        ),
        (
            json!({"path": format!("{root}/reports/x"), "extra": 1}),
            400,
            "INVALID_INPUT",
            SHAPE,
        ),
        (json!({"path": 7}), 400, "INVALID_INPUT", SHAPE),
        (json!({}), 400, "INVALID_INPUT", SHAPE),
    ] {
        let reply = mutate(&office, "POST", LINKS, &owner, body.clone()).await;
        let told = (
            reply.json["errorCode"].as_str(),
            reply.json["error"].as_str(),
        );
        assert_eq!(
            (reply.status, told),
            (status, (Some(code), Some(error))),
            "{body}"
        );
    }
    let outside = mutate(
        &office,
        "POST",
        LINKS,
        &owner,
        json!({"path": "/etc/hostname"}),
    )
    .await;
    assert_eq!(outside.status, 403, "{}", outside.json);
    assert_eq!(outside.json["errorCode"], "FORBIDDEN");
    let by_guest = mutate(&office, "POST", LINKS, &guest, at("reports/real.png")).await;
    assert_eq!(by_guest.status, 403, "{}", by_guest.json);
    assert_eq!(by_guest.json["error"], "Join the room before linking files");
    let nowhere = "/api/chatrooms/missing/links";
    let nowhere = mutate(&office, "POST", nowhere, &owner, at("reports/real.png")).await;
    assert_eq!(nowhere.status, 404, "{}", nowhere.json);
    assert!(!fixture.0.join("chatroom-files").exists());
    office.stop().await;
}

#[tokio::test]
async fn the_owner_posts_an_uploaded_file_and_the_message_carries_it() {
    let fixture = seed_with_history(false);
    let office = Running::start(&fixture.0).await;
    let owner = office.login("owner", PASSWORD).await.cookie();
    let id = upload(&office, &owner, "name=photo.png&type=image%2Fpng", PNG).await;
    let post = "/api/chatrooms/general/messages";
    let absent = "00000000-0000-4000-8000-000000000000";
    for (body, status) in [
        (json!({"text":"", "attachments":[absent]}), 400),
        (json!({"text":"x", "attachments":["not-a-uuid"]}), 400),
        (json!({"text":"x", "attachments":vec![absent; 11]}), 400),
        (json!({"text":"   "}), 400),
    ] {
        let refused = mutate(&office, "POST", post, &owner, body.clone()).await;
        assert_eq!(refused.status, status, "{body}: {}", refused.json);
    }
    let missing = mutate(
        &office,
        "POST",
        post,
        &owner,
        json!({"text":"x", "attachments":[absent]}),
    )
    .await;
    assert_eq!(
        missing.json["error"],
        format!("No uploaded file {absent} in this room")
    );
    let posted = mutate(
        &office,
        "POST",
        post,
        &owner,
        json!({"text":"", "attachments":[id, id]}),
    )
    .await;
    assert_eq!(posted.status, 200, "{}", posted.json);
    let attached = &posted.json["data"]["message"]["attachments"];
    assert_eq!(attached.as_array().unwrap().len(), 1, "{attached}");
    assert_eq!(attached[0]["id"], id.as_str());
    assert_eq!(attached[0]["name"], "photo.png");
    assert_eq!(attached[0]["type"], "image/png");
    assert_eq!(attached[0]["size"], PNG.len());
    let path = attached[0]["path"].as_str().unwrap();
    assert!(
        path.ends_with(&format!("/chatroom-files/general/{id}-photo.png")),
        "{path}"
    );
    assert_eq!(fs::read(path).unwrap(), PNG);
    office.stop().await;
}
