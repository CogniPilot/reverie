use super::*;
use reverie_contracts::{
    js_json::{self, Object, Value},
    plan_move_transition::{company_target_projection, validate},
};
use reverie_store::plan_move_journal::capacity::maximum_states;
use std::future::ready;

const INSTALLED_ROW: &str =
    include_str!("../../../../reverie-store/src/plan_move_journal/capacity/tests/legacy-row.json");
const EPOCH: &str = "80000000-0000-4000-8000-000000000008";

fn target(work: &str, publication: &str) -> Object {
    let existing = decode(INSTALLED_ROW);
    let seed = object(child(object(&existing), "dockerReplacement"))
        .get("seed")
        .unwrap();
    let states = maximum_states(&encode(seed), EPOCH).unwrap();
    let Value::Array(mut states) = decode(&states) else {
        panic!("capacity cursors are an array")
    };
    let Value::Object(mut cursor) = states.pop().unwrap() else {
        panic!("target cursor is an object")
    };
    cursor.remove_named("handoff");
    let mut row = object(child(&cursor, "work")).clone();
    row.set("phase", text(work));
    let template = object(child(object(seed), "target"))
        .get("templateDigest")
        .unwrap();
    let (_, digest) = company_target_projection(&row, template).unwrap();
    cursor.set("work", Value::Object(row));
    let mut marker = Object::default();
    marker.set("phase", text(publication));
    marker.set("digest", text(&digest));
    cursor.set("companyPublication", Value::Object(marker));
    cursor
}

fn decode(wire: &str) -> Value {
    js_json::parse_unique(wire, 128).unwrap()
}

fn encode(value: &Value) -> String {
    let mut wire = String::new();
    js_json::stringify(value, &mut wire);
    wire
}

fn object(value: &Value) -> &Object {
    let Value::Object(object) = value else {
        panic!("fixture is an object")
    };
    object
}

fn child<'a>(object: &'a Object, key: &str) -> &'a Value {
    object.get(key).unwrap()
}

fn phase(value: &Value) -> &Value {
    child(object(value), "phase")
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

struct Installed {
    cursor: Object,
    actual: Value,
    fail: Option<&'static str>,
    calls: Vec<&'static str>,
}

impl Installed {
    fn new(work: &str, publication: &str) -> Self {
        let cursor = target(work, publication);
        Self {
            actual: child(&cursor, "work").clone(),
            cursor,
            fail: None,
            calls: Vec::new(),
        }
    }

    fn effect(&mut self, step: Step) -> Result<Reply, &'static str> {
        match step {
            Step::ReadCompanyTarget => self.reply(
                "read-company",
                Reply::CompanyTarget {
                    wire: Some(encode(&self.actual)),
                },
            ),
            Step::WriteCursor { before, after } => self.write(&before, &after),
            Step::CheckAccount => self.ack("account"),
            Step::ObserveOriginalViewer => self.ack("original-viewer"),
            Step::ObserveViewer => self.ack("viewer"),
            Step::RequireComposer => self.ack("composer"),
            Step::CommitReady => {
                if self.fail != Some("ready-row") {
                    self.actual = child(&self.cursor, "work").clone();
                }
                self.reply(
                    "commit-ready",
                    Reply::CompanyTarget {
                        wire: Some(encode(&self.actual)),
                    },
                )
            }
            Step::VerifyCanonicalAccount => self.ack("canonical"),
            Step::RenewViewer => self.ack("renew"),
            Step::PrepareHandoff => self.ack("prepare"),
            Step::SubmitHandoff { prompt } => {
                assert_eq!(phase(child(&self.cursor, "handoff")), &text("issued"));
                assert_eq!(
                    &decode(&prompt),
                    child(object(child(&self.cursor, "seed")), "handoff")
                );
                self.ack("submit")
            }
            _ => panic!("target verification attempted a launch or original publication"),
        }
    }

    fn write(&mut self, before: &str, after: &str) -> Result<Reply, &'static str> {
        assert_eq!(&self.cursor, object(&decode(before)));
        validate(before, after).unwrap();
        let Value::Object(next) = decode(after) else {
            panic!("cursor write is an object")
        };
        let action = if self.cursor.get("companyPublication") != next.get("companyPublication") {
            "company-ack"
        } else if self.cursor.get("work") != next.get("work") {
            "record-ready"
        } else if phase(child(&next, "handoff")) == &text("issued") {
            "handoff-intent"
        } else {
            "handoff-ack"
        };
        self.cursor = next;
        self.reply(action, Reply::Committed { wire: self.wire() })
    }

    fn ack(&mut self, action: &'static str) -> Result<Reply, &'static str> {
        self.reply(action, Reply::Acknowledged)
    }

    fn reply(&mut self, action: &'static str, reply: Reply) -> Result<Reply, &'static str> {
        self.calls.push(action);
        if self.fail == Some(action) {
            Err(action)
        } else {
            Ok(reply)
        }
    }

    async fn verify(&mut self) -> Result<(), Refusal<&'static str>> {
        verify(&self.wire(), |step| ready(self.effect(step))).await
    }

    async fn finalize(&mut self) -> Result<(), Refusal<&'static str>> {
        finalize(&self.wire(), |step| ready(self.effect(step))).await
    }

    fn wire(&self) -> String {
        encode(&Value::Object(self.cursor.clone()))
    }
}

#[tokio::test]
async fn settles_retained_company_ack_after_fresh_proof_before_publishing_readiness() {
    let mut installed = Installed::new("provider-issued", "issued");
    installed.fail = Some("original-viewer");
    assert_eq!(
        installed.verify().await,
        Err(Refusal::Effect("original-viewer"))
    );
    assert_eq!(
        phase(child(&installed.cursor, "companyPublication")),
        &text("issued")
    );
    assert_eq!(installed.calls, ["account", "original-viewer"]);

    installed.fail = None;
    installed.calls.clear();
    assert_eq!(installed.verify().await, Ok(()));
    assert_eq!(
        installed.calls,
        [
            "account",
            "original-viewer",
            "company-ack",
            "viewer",
            "composer",
            "account",
            "record-ready",
            "commit-ready",
            "canonical",
            "renew",
        ]
    );
    assert_eq!(phase(child(&installed.cursor, "work")), &text("ready"));
    assert_eq!(&installed.actual, child(&installed.cursor, "work"));
}

#[tokio::test]
async fn a_lost_ready_ack_repairs_only_the_existing_company_row() {
    let mut installed = Installed::new("provider-issued", "published");
    installed.fail = Some("record-ready");
    assert_eq!(
        installed.verify().await,
        Err(Refusal::Effect("record-ready"))
    );
    assert_eq!(phase(&installed.actual), &text("provider-issued"));
    assert_eq!(phase(child(&installed.cursor, "work")), &text("ready"));
    installed.fail = None;
    installed.calls.clear();
    assert_eq!(installed.verify().await, Ok(()));
    assert_eq!(
        installed.calls,
        [
            "read-company",
            "commit-ready",
            "viewer",
            "composer",
            "account",
            "canonical",
            "renew"
        ]
    );
}

#[tokio::test]
async fn a_ready_claim_requires_the_matching_company_record() {
    let mut installed = Installed::new("provider-issued", "published");
    installed.fail = Some("ready-row");
    assert_eq!(
        installed.verify().await,
        Err(Refusal::Evidence("The target ready publication changed"))
    );
    assert_eq!(phase(&installed.actual), &text("provider-issued"));
    assert_eq!(installed.calls.last(), Some(&"commit-ready"));
}

#[tokio::test]
async fn an_uncertain_intent_or_submission_fences_every_following_handoff_attempt() {
    for fault in ["handoff-intent", "submit", "handoff-ack"] {
        let mut installed = Installed::new("ready", "published");
        installed.fail = Some(fault);
        assert_eq!(installed.finalize().await, Err(Refusal::Effect(fault)));
        let calls = installed.calls.clone();
        installed.fail = None;
        let repeated = installed.finalize().await;
        if fault == "handoff-ack" {
            assert_eq!(repeated, Ok(()));
        } else {
            assert!(matches!(repeated, Err(Refusal::Evidence(_))));
        }
        assert_eq!(installed.calls, calls);
    }
}

#[tokio::test]
async fn a_submitted_handoff_still_verifies_the_view_without_requiring_an_empty_composer() {
    let mut installed = Installed::new("ready", "published");
    assert_eq!(installed.finalize().await, Ok(()));
    assert_eq!(
        installed.calls,
        ["prepare", "handoff-intent", "submit", "handoff-ack"]
    );
    installed.calls.clear();
    assert_eq!(installed.verify().await, Ok(()));
    assert_eq!(
        installed.calls,
        ["read-company", "viewer", "account", "canonical", "renew"]
    );
    let mut marker = object(child(&installed.cursor, "handoff")).clone();
    marker.set("digest", text(&"e".repeat(64)));
    installed.cursor.set("handoff", Value::Object(marker));
    installed.calls.clear();
    assert!(matches!(
        installed.verify().await,
        Err(Refusal::Evidence(_))
    ));
    assert!(installed.calls.is_empty());
}
