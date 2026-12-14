use super::Command;
use serde_json::{Value, json};

const A: &str = "aaaaaaa1234567";
const B: &str = "bbbbbbb1234567";
const ACTOR: &str = r#"{"at":23,"by":"Reviewer"}"#;

fn run(actions: impl IntoIterator<Item = Value>) -> Value {
    let latest = actions.into_iter().fold("null".to_owned(), |prior, value| {
        let command = Command::parse(&value.to_string()).unwrap();
        command.apply(&prior, ACTOR).unwrap()
    });
    serde_json::from_str(&latest).unwrap()
}

#[test]
fn fences_approval_and_gate_results_by_current_head() {
    let digest = "1".repeat(64);
    let track = run([
        json!({"op":"head","sha":A}),
        json!({"op":"gate","head":"aaaaaaa","name":"Parity","state":"covered"}),
        json!({"op":"review","head":A,"kind":"text","verdict":"GO","bodySha256":digest}),
        json!({"op":"applied","head":A,"bodySha256":digest}),
        json!({"op":"head","sha":B}),
        json!({"op":"applied","head":B,"bodySha256":digest}),
    ]);
    assert_eq!(track["applied"][0]["approved"], true);
    assert_eq!(track["applied"][1]["approved"], false);
    assert_eq!(track["reviews"][0]["supersededAt"], 23);
    assert_eq!(track["heads"][1]["gates"][0]["state"], "open");

    let later =
        Command::parse(r#"{"op":"ci","head":"aaaaaaa","name":"Parity","conclusion":"success"}"#)
            .unwrap();
    assert_eq!(
        later.apply(&track.to_string(), ACTOR).unwrap_err().status,
        409
    );
}

#[test]
fn checks_live_actor_and_replaces_a_gate_at_the_limit() {
    let gates = (0..super::MAX_GATES)
        .map(|i| json!({"name":format!("Gate {i}"),"state":"open","by":"Author","at":1}))
        .collect::<Vec<_>>();
    let track =
        json!({"heads":[{"sha":A,"gates":gates,"by":"Author","at":1}],"reviews":[],"applied":[]});
    let op = Command::parse(
        r#"{"op":"gate","head":"aaaaaaa","name":"Gate 0","state":"covered","ifRev":9}"#,
    )
    .unwrap();
    let author =
        r#"{"bound":true,"edit":true,"manage":false,"member":"author","assigned":"author"}"#;
    assert!(op.authorize(author).is_ok());
    assert_eq!(
        op.authorize(&author.replace(r#""assigned":"author""#, r#""assigned":"another""#))
            .unwrap_err()
            .status,
        403
    );
    let updated: Value =
        serde_json::from_str(&op.apply(&track.to_string(), ACTOR).unwrap()).unwrap();
    assert_eq!(
        updated["heads"][0]["gates"].as_array().unwrap().len(),
        super::MAX_GATES
    );
    assert_eq!(
        updated["heads"][0]["gates"][0],
        json!({"name":"Gate 0","state":"covered","at":23,"by":"Reviewer"})
    );
    let another =
        Command::parse(r#"{"op":"gate","head":"aaaaaaa","name":"New","state":"covered"}"#).unwrap();
    assert_eq!(
        another.apply(&track.to_string(), ACTOR).unwrap_err().status,
        409
    );
    assert!(Command::parse(r#"{"op":"head","sha":"aaaaaaa","by":"forged"}"#).is_err());
}
