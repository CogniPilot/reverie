use super::{Command, keys};
use serde_json::{Value, json};

const CARDS: &str = r#"[{"at":1,"summary":" ","id":"edge","options":[" Approve ","Hold"],"text":" Question? ","recommendation":{"by":"Agent","option":"Hold"}}]"#;
const KEY: &str = "878c64201c4adc45df96e5e88284e9d6ed665840b16b7379c5a9baf960541654";

fn actor(verified_owner: bool) -> String {
    json!({"id":"edge", "at":2, "by":"member-id", "name":"Current Agent", "verifiedOwner":verified_owner}).to_string()
}

#[test]
fn previously_issued_key_accepts_one_exact_choice() {
    let known: Value = serde_json::from_str(&keys(CARDS).unwrap()).unwrap();
    assert_eq!(known, json!({"edge":KEY}));
    let choose = Command::parse(
        "choose",
        &json!({"option":"Hold", "ifDecision":KEY}).to_string(),
    )
    .unwrap();
    assert_eq!(choose.apply(CARDS, &actor(false)).unwrap_err().status, 403);
    let changed: Value = serde_json::from_str(&choose.apply(CARDS, &actor(true)).unwrap()).unwrap();
    assert_eq!(changed["index"], 0);
    assert_eq!(changed["item"]["chosen"], "Hold");
    assert_eq!(changed["item"]["clearedBy"], "member-id");
    let closed = json!([changed["item"]]).to_string();
    assert_eq!(keys(&closed).unwrap(), "{}");
    assert_eq!(choose.apply(&closed, &actor(true)).unwrap_err().status, 409);
    let different = CARDS.replace("Question?", "Different question?");
    assert_eq!(
        choose.apply(&different, &actor(true)).unwrap_err().status,
        409
    );
}

#[test]
fn normalizes_recommendation_and_credits_the_authenticated_caller() {
    let add = Command::parse("add", r#"{"text":" New question ","options":["Yes","No"],"recommendation":{"option":" yES ","by":"Someone Else"}}"#).unwrap();
    let change =
        |owner| serde_json::from_str::<Value>(&add.apply("[]", &actor(owner)).unwrap()).unwrap();
    let agent = change(false);
    assert_eq!(agent["index"], Value::Null);
    assert_eq!(
        agent["item"]["recommendation"],
        json!({"option":"Yes","by":"Current Agent","reason":""})
    );
    assert_eq!(change(true)["item"]["recommendation"]["by"], "Someone Else");
    let note = Command::parse(
        "note",
        r#"{"options":["Continue","Pause"],"recommendation":null,"summary":null}"#,
    )
    .unwrap();
    let edited: Value = serde_json::from_str(&note.apply(CARDS, &actor(false)).unwrap()).unwrap();
    assert_eq!(edited["item"]["options"], json!(["Continue", "Pause"]));
    assert!(edited["item"].get("recommendation").is_none());
    assert!(edited["item"].get("summary").is_none());
}
