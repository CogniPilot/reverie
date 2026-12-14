use super::{Fixture, INVITED, PASSWORD, Running, account};
use reverie_store::employee_journal::{Journal, SaveReply, SaveRequest, VisibleMessage};
use serde_json::{json, value::RawValue};

const TARGET: &str = "/api/company/employees/expert-casey/journal";

#[tokio::test]
async fn standalone_serves_the_owner_journal_and_denies_other_principals() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    data.write(
        &format!("people/{INVITED}/owner-auth.json"),
        account("invited", 1),
    );
    data.roster(false);
    seed_journal(&data);
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let guest = running.login("invited", PASSWORD).await.cookie();

    assert_eq!(running.call("GET", TARGET, "", &[]).await.status, 401);
    let guest_read = running.call("GET", TARGET, "", &[("cookie", &guest)]).await;
    assert_eq!(guest_read.status, 403);
    assert_eq!(guest_read.json["errorCode"], "JOURNAL_UNAVAILABLE");
    let mixed = running
        .call(
            "GET",
            TARGET,
            "",
            &[("cookie", &owner), ("x-reverie-parent-session", "foreign")],
        )
        .await;
    assert_eq!(mixed.status, 403);

    let first = running
        .call(
            "GET",
            "/api/company/employees/%65xpert-casey/journal",
            "",
            &[("cookie", &owner)],
        )
        .await;
    assert_eq!(first.status, 200, "{}", first.json);
    assert_eq!(first.headers["cache-control"], "no-store");
    assert_eq!(first.json["data"]["more"], true);
    let entries = first.json["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 20);
    assert_eq!(entries[0]["entryId"], 21);
    assert_eq!(
        entries[0]["sources"][0]["detail"],
        "not re-checked in this view"
    );
    assert_eq!(entries[19]["entryId"], 2);
    let last = running
        .call(
            "GET",
            &format!("{TARGET}?before=2"),
            "",
            &[("cookie", &owner)],
        )
        .await;
    assert_eq!(last.status, 200);
    assert_eq!(last.json["data"]["more"], false);
    assert_eq!(last.json["data"]["entries"][0]["entryId"], 1);

    for id in ["expert-other", "expert-ambiguous", "missing", "%2fcasey"] {
        let path = format!("/api/company/employees/{id}/journal");
        let refused = running.call("GET", &path, "", &[("cookie", &owner)]).await;
        assert_eq!(refused.status, 404, "{path}");
        assert_eq!(refused.json["errorCode"], "JOURNAL_NOT_FOUND");
    }
    for query in [
        "before=0",
        "before=2&before=3",
        "before=1.5",
        "page=2",
        "before=9007199254740992",
    ] {
        let refused = running
            .call(
                "GET",
                &format!("{TARGET}?{query}"),
                "",
                &[("cookie", &owner)],
            )
            .await;
        assert_eq!(refused.status, 400, "{query}");
        assert_eq!(refused.json["errorCode"], "JOURNAL_INVALID");
    }

    running.stop().await;
}

fn seed_journal(data: &Fixture) {
    data.write(
        "company.json",
        json!({
            "employees":[
                {"id":"expert-casey","name":"Casey Lee"},
                {"id":"expert-other","name":"Other","owner":"foreign"},
                {"id":"expert-ambiguous","name":"Same ID one"},
                {"id":"expert-ambiguous","name":"Same ID two"}
            ]
        }),
    );
    let store = Journal::open(&data.0.join("employee-journal.db")).unwrap();
    for index in 1..=21 {
        let turn = format!("t-{index}");
        let request = SaveRequest {
            owner: String::new(), employee_id: "expert-casey".into(), now: 4_000 + index,
            room_id: "room".into(), turn_id: turn.clone(), project: None,
            draft: RawValue::from_string(json!({
                "text":format!("Keystone {index}"), "tags":["decision"], "sources":[{"ref":"fixture report"}]
            }).to_string()).unwrap(),
        };
        let saved = store
            .save(request, |room, id| {
                assert_eq!(id, turn);
                Ok(Some(VisibleMessage {
                    room_id: room.into(),
                    id: id.into(),
                    at: 3_000.0,
                    from_self: false,
                    text: "Remember this".encode_utf16().collect(),
                }))
            })
            .unwrap();
        assert!(matches!(saved, SaveReply::Committed(_)));
    }
}
