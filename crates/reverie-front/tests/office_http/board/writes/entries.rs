use super::{Fixture, Running, Writer, audit, json, seed};
use reverie_contracts::board_state::entries::Collection;

#[tokio::test]
async fn standalone_board_entries_publish_once_and_survive_restart() {
    let data = Fixture::new();
    seed(&data);
    let office = Running::start(&data.0).await;
    let writer = Writer::login(&office, "owner").await;
    let milestone = writer
        .save(
            "POST",
            Collection::Milestones.path(),
            json!({
                "title":"  Finalize the release ", "due":"2026-12-18", "ifRev":7,
            }),
            8,
        )
        .await;
    let milestone_path = format!(
        "{}/{}",
        Collection::Milestones.path(),
        milestone["id"].as_str().unwrap()
    );
    let updated = writer
        .save(
            "PATCH",
            &milestone_path,
            json!({"due":"2026-12-19","ifRev":8}),
            9,
        )
        .await;
    assert_eq!(updated["title"], "Finalize the release");
    assert_eq!(updated["createdAt"], milestone["createdAt"]);

    let win = writer
        .save(
            "POST",
            Collection::Wins.path(),
            json!({"text":"Fix verified","ifRev":9}),
            10,
        )
        .await;
    assert_eq!(win["who"], "owner");
    let blocker = writer
        .save(
            "POST",
            Collection::Blockers.path(),
            json!({
                "who":"Reporter","owner":"Reviewer","text":"Awaiting test evidence","ifRev":10,
            }),
            11,
        )
        .await;
    assert_eq!(blocker["sev"], "med");
    let clear = format!(
        "{}/{}/clear",
        Collection::Blockers.path(),
        blocker["id"].as_str().unwrap()
    );
    let cleared = writer.save("POST", &clear, json!({"ifRev":11}), 12).await;
    assert_eq!(cleared["clearedBy"], "owner");
    let retry = writer.send("POST", &clear, json!({"ifRev":12})).await;
    assert_eq!(retry.status, 409);

    let marks = json!([{"t":1797598800000_u64,"label":"Packaging"}]);
    assert_eq!(
        writer
            .save(
                "PUT",
                Collection::Marks.path(),
                json!({
                    "marks":marks,"ifRev":12,
                }),
                13
            )
            .await,
        marks
    );
    let audited = audit(&data);
    assert_eq!(audited.len(), 6);
    assert_eq!(audited[2]["action"], "board-win-add");
    assert_eq!(audited[2]["who"], "owner");
    assert_eq!(audited[5]["count"], 1);
    office.stop().await;

    let restarted = Running::start(&data.0).await;
    let writer = Writer::login(&restarted, "owner").await;
    for (collection, expected) in [
        (Collection::Milestones, json!([updated])),
        (Collection::Wins, json!([win])),
        (Collection::Blockers, json!([cleared])),
        (Collection::Marks, marks),
    ] {
        let reply = restarted
            .call("GET", collection.path(), "", &writer.headers())
            .await;
        assert_eq!(reply.status, 200, "{}", reply.json);
        assert_eq!(reply.json["data"], json!({"rev":13,"entries":expected}));
    }
    assert_eq!(audit(&data), audited);
}

#[tokio::test]
async fn standalone_board_entries_enforce_owner_and_leave_stale_or_invalid_requests_unwritten() {
    let data = Fixture::new();
    seed(&data);
    let before = std::fs::read(data.0.join("board.json")).unwrap();
    data.write(
        &format!("people/{}/owner-auth.json", super::INVITED),
        super::account("invited", 1),
    );
    data.roster(false);
    let office = Running::start(&data.0).await;
    let owner = Writer::login(&office, "owner").await;
    let observer = Writer::login(&office, "invited").await;
    let path = Collection::Wins.path();
    let valid = || json!({"text":"A win","ifRev":6});
    assert_eq!(observer.send("POST", path, valid()).await.status, 403);
    assert_eq!(owner.send("POST", path, valid()).await.status, 409);
    assert_eq!(
        owner.send("POST", path, json!({"text":"  "})).await.status,
        400
    );
    assert_eq!(
        office
            .call("GET", path, "", &observer.headers())
            .await
            .status,
        403
    );
    assert_eq!(std::fs::read(data.0.join("board.json")).unwrap(), before);
    assert!(!data.0.join(super::AUDIT).exists());
}
