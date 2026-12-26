use super::*;
use reverie_contracts::{docker_worker_selection::digest, plan_move_transition::validate};
use serde_json::{Value, json};
use std::future::ready;

struct Installed {
    cursor: Value,
    destination: Value,
    state: Option<&'static str>,
    policy_applied: bool,
    fail: Option<&'static str>,
    calls: Vec<&'static str>,
}

impl Installed {
    fn new() -> Self {
        let mut cursor = super::super::tests::cursor();
        let mut destination = cursor["work"]
            .as_object_mut()
            .unwrap()
            .remove("destination")
            .unwrap();
        destination["employeeId"] = cursor["work"]["employeeId"].clone();
        destination["sessionId"] = cursor["work"]["request"]["sessionId"].clone();
        cursor["work"]["phase"] = json!("staged");
        cursor["work"]["policy"] = json!({"pool":{"memoryMaxBytes":64},"memoryMaxBytes":32});
        Self {
            cursor,
            destination,
            state: None,
            policy_applied: false,
            fail: None,
            calls: Vec::new(),
        }
    }

    async fn prepare(&mut self) -> Result<(), Refusal<&'static str>> {
        prepare(&self.cursor.to_string(), |step| ready(self.effect(step))).await
    }

    fn effect(&mut self, step: Step) -> Result<Reply, &'static str> {
        match step {
            Step::WriteCursor { before, after } => self.write(&before, &after),
            Step::Provision { effect } => self.engine(effect),
            _ => panic!("provisioning attempted a launch or Company effect"),
        }
    }

    fn write(&mut self, before: &str, after: &str) -> Result<Reply, &'static str> {
        assert_eq!(serde_json::from_str::<Value>(before).unwrap(), self.cursor);
        validate(before, after).unwrap();
        self.cursor = serde_json::from_str(after).unwrap();
        self.reply(
            "write",
            Reply::Committed {
                wire: self.cursor.to_string(),
            },
        )
    }

    fn engine(&mut self, effect: ProvisionEffect) -> Result<Reply, &'static str> {
        match effect {
            ProvisionEffect::Validate => self.provisioned("validate", None),
            ProvisionEffect::PrepareStorage => {
                if self.fail == Some("changed-cursor") {
                    self.cursor["work"]["employeeId"] = json!("someone-else");
                }
                self.provisioned("storage", None)
            }
            ProvisionEffect::PreparePool => {
                assert_eq!(self.cursor["work"]["phase"], "pool-issued");
                self.provisioned("pool", None)
            }
            ProvisionEffect::ObservePool => self.provisioned("observe-pool", Some(self.pool())),
            ProvisionEffect::Create => {
                assert_eq!(self.cursor["work"]["phase"], "destination-issued");
                assert!(
                    self.state.is_none(),
                    "tracked destination cannot be created twice"
                );
                self.state = Some(if self.fail == Some("already-running") {
                    "running"
                } else {
                    "stopped"
                });
                self.provisioned("create", None)
            }
            ProvisionEffect::ObserveTarget => {
                self.provisioned("observe-target", Some(self.observed()))
            }
            ProvisionEffect::Start => {
                assert_eq!(self.cursor["work"]["phase"], "start-issued");
                assert_eq!(self.state, Some("stopped"));
                self.state = Some("running");
                self.provisioned("start", None)
            }
            ProvisionEffect::ConfigureResources => {
                assert_eq!(self.cursor["work"]["phase"], "resources-issued");
                assert_eq!(self.state, Some("running"));
                self.policy_applied = true;
                self.provisioned("configure", None)
            }
        }
    }

    fn pool(&self) -> Value {
        let mut policy = digest(&self.cursor["work"]["policy"]["pool"].to_string()).unwrap();
        if self.fail == Some("changed-pool") {
            policy = "1".repeat(64);
        }
        json!({
            "containerId": "e".repeat(64), "cgroupParent": "/reverie-box",
            "policyDigest": policy, "physicalDigest": "f".repeat(64)
        })
    }

    fn observed(&self) -> Value {
        let Some(state) = self.state else {
            return Value::Null;
        };
        let policy = if self.policy_applied {
            self.cursor["work"]["policy"].clone()
        } else {
            Value::Null
        };
        json!({"state":state, "resources":policy, "original":self.destination})
    }

    fn provisioned(
        &mut self,
        action: &'static str,
        observed: Option<Value>,
    ) -> Result<Reply, &'static str> {
        self.reply(
            action,
            Reply::Provisioned {
                cursor: self.cursor.to_string(),
                observed: observed.map(|value| value.to_string()),
            },
        )
    }

    fn reply(&mut self, action: &'static str, reply: Reply) -> Result<Reply, &'static str> {
        self.calls.push(action);
        if self.fail == Some(action)
            || (self.fail == Some("start-intent")
                && action == "write"
                && self.cursor["work"]["phase"] == "start-issued")
        {
            return Err(action);
        }
        Ok(reply)
    }
}

#[tokio::test]
async fn provisions_only_after_exact_receipts_and_rechecks_limits_on_resume() {
    let mut installed = Installed::new();
    assert_eq!(installed.prepare().await, Ok(()));
    assert_eq!(installed.cursor["work"]["phase"], "resources-ready");
    assert_eq!(
        installed.calls,
        [
            "validate",
            "storage",
            "write",
            "pool",
            "observe-pool",
            "write",
            "write",
            "create",
            "observe-target",
            "write",
            "write",
            "start",
            "observe-target",
            "write",
            "write",
            "configure",
            "observe-target",
            "write",
        ]
    );

    installed.calls.clear();
    installed.policy_applied = false;
    assert!(matches!(
        installed.prepare().await,
        Err(Refusal::Evidence(_))
    ));
    assert_eq!(
        installed.calls,
        ["validate", "storage", "observe-target", "observe-target"]
    );
    assert_eq!(installed.cursor["work"]["phase"], "resources-ready");
}

#[tokio::test]
async fn lost_create_and_start_replies_settle_from_the_original_container() {
    for effect in ["create", "start"] {
        let mut installed = Installed::new();
        installed.fail = Some(effect);
        assert_eq!(installed.prepare().await, Err(Refusal::Effect(effect)));
        installed.fail = None;
        assert_eq!(installed.prepare().await, Ok(()));
        assert_eq!(installed.cursor["work"]["phase"], "resources-ready");
        assert_eq!(
            installed
                .calls
                .iter()
                .filter(|&&call| call == effect)
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn refuses_a_pending_start_with_no_proof_of_its_effect() {
    let mut installed = Installed::new();
    installed.fail = Some("start-intent");
    assert_eq!(installed.prepare().await, Err(Refusal::Effect("write")));
    installed.fail = None;
    installed.calls.clear();
    assert_eq!(
        installed.prepare().await,
        Err(Refusal::Evidence(
            "The original target START is unconfirmed"
        ))
    );
    assert_eq!(installed.state, Some("stopped"));
    assert_eq!(
        installed.calls,
        ["validate", "storage", "observe-target", "observe-target"]
    );
}

#[tokio::test]
async fn refuses_changed_scope_wrong_pool_and_an_unissued_running_target() {
    for (fault, last, message) in [
        (
            "changed-cursor",
            "storage",
            "The original target work changed",
        ),
        (
            "changed-pool",
            "observe-pool",
            "The original shared pool is unconfirmed",
        ),
        (
            "already-running",
            "write",
            "The original target START was not issued",
        ),
    ] {
        let mut installed = Installed::new();
        installed.fail = Some(fault);
        assert_eq!(installed.prepare().await, Err(Refusal::Evidence(message)));
        assert_eq!(installed.calls.last(), Some(&last));
        assert!(!installed.calls.contains(&"start"));
        assert!(!installed.calls.contains(&"configure"));
    }
}
