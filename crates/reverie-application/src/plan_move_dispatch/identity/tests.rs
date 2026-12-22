use super::*;
use reverie_contracts::{
    docker_worker_selection::digest,
    plan_install_receipt::{Mode, Receipt},
    plan_move_transition::validate,
};
use serde_json::{Value, json};
use std::future::ready;

struct Installed {
    state: Value,
    receipt: Value,
    calls: Vec<&'static str>,
    fault: Option<&'static str>,
}

impl Installed {
    fn new() -> Self {
        let mut state = super::super::tests::cursor();
        state["work"]["phase"] = json!("resources-ready");
        state["work"]["pool"] = json!({"containerId":"f".repeat(64)});
        state["sourceReader"] = json!({"phase":"running","name":"original-reader"});
        let material = json!({"context":{"kind":"new"}, "authDigest":"c".repeat(64)});
        let context = digest(&material["context"].to_string()).unwrap();
        state["work"]["planReplacement"]["account"]["contextDigest"] = json!(context);
        state["work"]["planReplacement"]["account"]["projectionDigest"] = json!("a".repeat(64));
        state["material"] = material;
        let work = &state["work"];
        let account = &work["planReplacement"]["account"];
        let receipt = json!({
            "version":1, "purpose":"reverie-plan-installed-v1", "readMode":"initial",
            "operationId":work["request"]["operationId"], "sessionId":work["request"]["sessionId"],
            "containerId":work["destination"]["containerId"], "projectionDigest":account["projectionDigest"],
            "accountId":account["id"], "provider":account["provider"],
            "contextInputDigest":context, "installedAuthDigest":"c".repeat(64),
            "observedAuthDigest":"c".repeat(64), "tokenDigest":"d".repeat(64),
            "contextDigest":"a".repeat(64), "observedContextDigest":"a".repeat(64),
            "homeDev":"1", "homeIno":"2", "configDev":"1", "configIno":"3",
        });
        Self {
            state,
            receipt,
            calls: Vec::new(),
            fault: None,
        }
    }

    fn retain_completed_helper(&mut self) {
        let receipt = Receipt::read(&self.receipt.to_string(), Mode::Initial).unwrap();
        self.state["work"]["tasks"] = json!([{
            "role":"identity-helper", "phase":"completed", "name":"original-identity-helper",
            "imageId":self.state["work"]["workerImage"]["imageId"], "configurationDigest":"a".repeat(64),
            "containerId":"e".repeat(64), "resultDigest":receipt.digest().unwrap(),
        }]);
    }

    fn effect(&mut self, step: Step) -> Result<Reply, &'static str> {
        match step {
            Step::WriteCursor { before, after } => self.write(&before, &after),
            Step::InstallIdentity { effect } => self.identity(effect),
            _ => panic!("identity installation attempted an unrelated effect"),
        }
    }

    fn write(&mut self, before: &str, after: &str) -> Result<Reply, &'static str> {
        assert_eq!(self.state, serde_json::from_str::<Value>(before).unwrap());
        validate(before, after).unwrap();
        self.state = serde_json::from_str(after).unwrap();
        let code = if self.state["work"]["phase"] == "identity-issued" {
            "issue"
        } else {
            "ready"
        };
        self.reply(
            code,
            Reply::Committed {
                wire: self.state.to_string(),
            },
        )
    }

    fn identity(&mut self, effect: IdentityEffect) -> Result<Reply, &'static str> {
        match effect {
            IdentityEffect::Install => self.install(),
            IdentityEffect::ReadPrepared => {
                self.report("read-prepared", Some(self.receipt.to_string()))
            }
            IdentityEffect::ReadRetained => {
                self.report("read-retained", Some(self.receipt.to_string()))
            }
            IdentityEffect::CloseReader => {
                self.state["sourceReader"]["phase"] = json!("closed");
                self.report("close-reader", None)
            }
            IdentityEffect::CheckAccount => self.report("check-account", None),
        }
    }

    fn install(&mut self) -> Result<Reply, &'static str> {
        assert_eq!(self.state["work"]["phase"], "identity-issued");
        if self.fault == Some("wrong-auth") {
            self.receipt["installedAuthDigest"] = json!("1".repeat(64));
            self.receipt["observedAuthDigest"] = self.receipt["installedAuthDigest"].clone();
        }
        self.retain_completed_helper();
        self.report("install", Some(self.receipt.to_string()))
    }

    fn report(
        &mut self,
        code: &'static str,
        observed: Option<String>,
    ) -> Result<Reply, &'static str> {
        self.reply(
            code,
            Reply::Provisioned {
                cursor: self.state.to_string(),
                observed,
            },
        )
    }

    fn reply(&mut self, code: &'static str, reply: Reply) -> Result<Reply, &'static str> {
        self.calls.push(code);
        if self.fault == Some(code) {
            Err(code)
        } else {
            Ok(reply)
        }
    }

    async fn run(&mut self) -> Result<(), Refusal<&'static str>> {
        install(&self.state.to_string(), |step| ready(self.effect(step))).await
    }
}

#[tokio::test]
async fn writes_the_exact_install_receipt_before_closing_the_reader_and_checking_the_account() {
    let mut installed = Installed::new();
    assert_eq!(installed.run().await, Ok(()));
    assert_eq!(
        installed.calls,
        [
            "issue",
            "install",
            "ready",
            "close-reader",
            "check-account",
            "read-prepared"
        ]
    );
    assert_eq!(installed.state["work"]["phase"], "identity-ready");
    assert_eq!(installed.state["sourceReader"]["phase"], "closed");

    installed.calls.clear();
    assert_eq!(installed.run().await, Ok(()));
    assert_eq!(
        installed.calls,
        ["read-retained", "check-account", "read-retained"]
    );
}

#[tokio::test]
async fn a_mismatched_install_never_publishes_identity_ready() {
    let mut installed = Installed::new();
    installed.fault = Some("wrong-auth");
    assert_eq!(
        installed.run().await,
        Err(Refusal::Evidence("The installed original material changed"))
    );
    assert_eq!(installed.calls, ["issue", "install"]);
    assert_eq!(installed.state["work"]["phase"], "identity-issued");
    assert_eq!(installed.state["sourceReader"]["phase"], "running");
}

#[tokio::test]
async fn a_lost_ready_ack_allows_readback_without_reinvoking_the_installer() {
    let mut installed = Installed::new();
    installed.fault = Some("ready");
    assert_eq!(installed.run().await, Err(Refusal::Effect("ready")));
    assert_eq!(installed.calls, ["issue", "install", "ready"]);
    installed.fault = None;
    installed.calls.clear();
    assert_eq!(installed.run().await, Ok(()));
    assert_eq!(
        installed.calls,
        [
            "read-prepared",
            "close-reader",
            "check-account",
            "read-prepared"
        ]
    );
}

#[tokio::test]
async fn retained_readback_requires_the_completed_helpers_exact_receipt() {
    let mut installed = Installed::new();
    installed.retain_completed_helper();
    installed.state["work"]["phase"] = json!("identity-ready");
    installed.state["sourceReader"]["phase"] = json!("closed");
    installed.receipt["tokenDigest"] = json!("2".repeat(64));
    assert_eq!(
        installed.run().await,
        Err(Refusal::Evidence(
            "The original target install is unconfirmed"
        ))
    );
    assert_eq!(installed.calls, ["read-retained"]);
}
