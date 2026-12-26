use super::*;
use reverie_contracts::{
    js_json::{self, Value as WireValue},
    plan_move_transition::{company_target_projection, validate},
};
use serde_json::{Value, json};
use std::future::ready;

const OPERATION: &str = "22222222-2222-4222-8222-222222222222";
const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const EPOCH: &str = "33333333-3333-4333-8333-333333333333";
const CREDENTIAL: &str = "44444444-4444-4444-8444-444444444444";
const ORDER: [&str; 9] = [
    "observe",
    "issue",
    "validate",
    "company-intent",
    "session",
    "rooms",
    "company",
    "published",
    "launch",
];

pub(super) fn cursor() -> Value {
    let image = format!("sha256:{}", "a".repeat(64));
    let source = json!({"containerId": "c".repeat(64), "imageId": image});
    let destination = json!({"containerId": "b".repeat(64), "imageId": image});
    json!({
        "version": 1,
        "purpose": "docker-plan-replacement-v1",
        "epoch": EPOCH,
        "seed": {
            "source": {"record": {"employeeId":"casey", "destination":source}, "binding":source},
            "target": {
                "operationId": OPERATION, "sessionId": SESSION, "sessionGeneration": 2,
                "credentialId": CREDENTIAL, "workerImage": {"imageId": image},
                "accountId": "second", "provider": "anthropic", "templateDigest": "e".repeat(64)
            }
        },
        "sourceStop": {"phase": "closed"},
        "sourceReader": {"phase": "closed"},
        "material": {},
        "work": {
            "version": 3,
            "purpose": "docker-employee-plan-replacement-v3",
            "phase": "identity-ready",
            "employeeId": "casey",
            "request": {
                "operationId": OPERATION, "sessionId": SESSION, "sessionGeneration": 2,
                "containerId": source["containerId"], "imageId": image
            },
            "original": source,
            "workerImage": {"imageId": image},
            "destination": destination,
            "policy": {},
            "credentialId": CREDENTIAL,
            "planReplacement": {"account": {"id": "second", "provider": "anthropic"}},
            "sourceDigest": "d".repeat(64)
        }
    })
}

#[derive(Clone, Copy)]
enum Fault {
    None,
    TargetRunning,
    DifferentTarget,
    DurableWriteLost,
    ChangedIssue,
    CompanyWriteLost,
    ChangedCompany,
    RoomWriteLost,
    LaunchAckLost,
}

struct Installed {
    cursor: Value,
    fault: Fault,
    calls: Vec<&'static str>,
}

impl Installed {
    fn new(fault: Fault) -> Self {
        Self {
            cursor: cursor(),
            fault,
            calls: Vec::new(),
        }
    }

    fn effect(&mut self, step: Step) -> Result<Reply, &'static str> {
        match step {
            Step::Observe => Ok(self.observe()),
            Step::WriteCursor { before, after } => self.write(&before, &after),
            Step::ValidateCompany => self.record("validate"),
            Step::CommitSession => self.record("session"),
            Step::ReplaceRooms => self.record("rooms"),
            Step::CommitCompany => self.record("company"),
            Step::Launch { work } => self.launch(&work),
            _ => panic!("an initial dispatch entered target completion"),
        }
    }

    fn observe(&mut self) -> Reply {
        self.calls.push("observe");
        let mut original = self.cursor["work"]["destination"].clone();
        if matches!(self.fault, Fault::DifferentTarget) {
            original["installedFingerprint"] = json!("changed");
        }
        let kind = if matches!(self.fault, Fault::TargetRunning) {
            "observed"
        } else {
            "absent"
        };
        Reply::Observation {
            wire: json!({"state":"running", "provider":{"kind":kind}, "original":original})
                .to_string(),
        }
    }

    fn write(&mut self, before: &str, after: &str) -> Result<Reply, &'static str> {
        assert_eq!(self.cursor, serde_json::from_str::<Value>(before).unwrap());
        validate(before, after).unwrap();
        self.cursor = serde_json::from_str(after).unwrap();
        match self.cursor["companyPublication"]["phase"].as_str() {
            Some("issued") => {
                self.calls.push("company-intent");
                Ok(self.ack())
            }
            Some("published") => self.publish(),
            _ => self.issue(),
        }
    }

    fn issue(&mut self) -> Result<Reply, &'static str> {
        self.calls.push("issue");
        assert_eq!(self.cursor["work"]["phase"], "provider-issued");
        assert_eq!(
            self.cursor["paidDispatch"],
            json!({
                "phase":"issued", "epoch":EPOCH, "operationId":OPERATION, "sessionId":SESSION,
                "containerId":"b".repeat(64), "recipeDigest":"d".repeat(64)
            })
        );
        match self.fault {
            Fault::DurableWriteLost => Err("lost journal acknowledgment"),
            Fault::ChangedIssue => {
                self.cursor["paidDispatch"]["recipeDigest"] = json!("f".repeat(64));
                Ok(self.ack())
            }
            _ => Ok(self.ack()),
        }
    }

    fn publish(&mut self) -> Result<Reply, &'static str> {
        self.calls.push("published");
        assert_eq!(self.cursor["paidDispatch"]["phase"], "issued");
        let WireValue::Object(work) = decode(&self.cursor["work"]) else {
            panic!("work is an object")
        };
        let template = decode(&self.cursor["seed"]["target"]["templateDigest"]);
        let (_, digest) = company_target_projection(&work, &template).unwrap();
        assert_eq!(self.cursor["companyPublication"]["digest"], digest);
        if matches!(self.fault, Fault::ChangedCompany) {
            self.cursor["companyPublication"]["digest"] = json!("f".repeat(64));
        }
        if matches!(self.fault, Fault::CompanyWriteLost) {
            return Err("lost company acknowledgment");
        }
        Ok(self.ack())
    }

    fn record(&mut self, effect: &'static str) -> Result<Reply, &'static str> {
        self.calls.push(effect);
        if effect == "rooms" && matches!(self.fault, Fault::RoomWriteLost) {
            return Err("lost room migration acknowledgment");
        }
        Ok(Reply::Acknowledged)
    }

    fn launch(&mut self, work: &str) -> Result<Reply, &'static str> {
        self.calls.push("launch");
        assert_eq!(
            self.cursor["work"],
            serde_json::from_str::<Value>(work).unwrap()
        );
        assert_eq!(self.cursor["companyPublication"]["phase"], "published");
        if matches!(self.fault, Fault::LaunchAckLost) {
            return Err("lost provider acknowledgment");
        }
        Ok(Reply::Acknowledged)
    }

    fn ack(&self) -> Reply {
        Reply::Committed {
            wire: self.cursor.to_string(),
        }
    }

    async fn run(&mut self) -> Result<(), Refusal<&'static str>> {
        dispatch(&self.cursor.to_string(), |step| ready(self.effect(step))).await
    }
}

fn decode(value: &Value) -> WireValue {
    js_json::parse_unique(&value.to_string(), 128).unwrap()
}

#[tokio::test]
async fn launches_only_after_checking_the_exact_target_and_both_publications() {
    let mut installed = Installed::new(Fault::None);
    assert_eq!(installed.run().await, Ok(()));
    assert_eq!(installed.calls, ORDER);
}

#[tokio::test]
async fn refuses_an_occupied_or_changed_target_before_writing() {
    for fault in [Fault::TargetRunning, Fault::DifferentTarget] {
        let mut installed = Installed::new(fault);
        assert!(matches!(installed.run().await, Err(Refusal::Evidence(_))));
        assert_eq!(installed.calls, ["observe"]);
        assert_eq!(installed.cursor, cursor());
    }
}

#[tokio::test]
async fn refuses_mutated_or_unacknowledged_durable_writes() {
    for fault in [Fault::DurableWriteLost, Fault::ChangedIssue] {
        let mut installed = Installed::new(fault);
        assert!(installed.run().await.is_err());
        assert_eq!(installed.calls, ["observe", "issue"]);
    }
    for fault in [Fault::CompanyWriteLost, Fault::ChangedCompany] {
        let mut installed = Installed::new(fault);
        assert!(installed.run().await.is_err());
        assert_eq!(installed.calls, &ORDER[..8]);
    }
    let mut installed = Installed::new(Fault::RoomWriteLost);
    assert_eq!(
        installed.run().await,
        Err(Refusal::Effect("lost room migration acknowledgment"))
    );
    assert_eq!(installed.calls, &ORDER[..6]);
    assert_eq!(installed.cursor["companyPublication"]["phase"], "issued");
}

#[tokio::test]
async fn an_issued_launch_is_never_replayed_after_losing_its_acknowledgment() {
    let mut installed = Installed::new(Fault::LaunchAckLost);
    assert_eq!(
        installed.run().await,
        Err(Refusal::Effect("lost provider acknowledgment"))
    );
    assert!(matches!(installed.run().await, Err(Refusal::Evidence(_))));
    assert_eq!(installed.calls, ORDER);
}

#[tokio::test]
async fn rejects_unready_source_and_wrong_plan_before_any_effect() {
    let mut installed = Installed::new(Fault::None);
    installed.cursor["sourceReader"]["phase"] = json!("running");
    assert!(matches!(installed.run().await, Err(Refusal::Evidence(_))));
    installed.cursor = cursor();
    installed.cursor["work"]["planReplacement"]["account"]["id"] = json!("other");
    assert!(matches!(installed.run().await, Err(Refusal::Evidence(_))));
    assert!(installed.calls.is_empty());
}
