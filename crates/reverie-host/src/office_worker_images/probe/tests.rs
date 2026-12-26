use super::*;
use std::{cell::RefCell, collections::VecDeque, future::ready};

const ID: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const FOREIGN: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

fn probe() -> Probe {
    Probe::new(&format!("sha256:{}", "a".repeat(64)), None).unwrap()
}

fn inspected(probe: &Probe, id: &str, purpose: &str, status: &str, running: bool) -> Reply {
    reply(json!([{
        "Id":id, "Name":format!("/{}",probe.name()), "Image":probe.image.as_str(),
        "Config":{"Labels":{(PURPOSE_LABEL):purpose}}, "State":{"Status":status,"Running":running}
    }]).to_string())
}

fn report(presence: &str, version: &str, status: Option<i32>, failed: bool) -> String {
    json!({
        "version":1, "purpose":"reverie-worker-tools-probe-v1",
        "presence":{"status":0,"output":presence,"failed":false},
        "tmux":{"status":status,"output":version,"failed":failed,"missing":false}
    })
    .to_string()
}

fn reply(text: impl Into<String>) -> Reply {
    Reply::Text { text: text.into() }
}

async fn script(probe: &Probe, replies: Vec<Reply>) -> (Result<Outcome, Failure<()>>, Vec<Value>) {
    let replies = RefCell::new(VecDeque::from(replies));
    let seen = RefCell::new(Vec::new());
    let result = probe
        .run(|effect| {
            seen.borrow_mut()
                .push(serde_json::to_value(effect).unwrap());
            ready(Ok(replies
                .borrow_mut()
                .pop_front()
                .expect("extra probe effect")))
        })
        .await;
    assert!(replies.into_inner().is_empty());
    (result, seen.into_inner())
}

#[tokio::test]
async fn runs_the_fixed_native_probe_and_removes_only_its_created_id() {
    let probe = probe();
    let (result, effects) = script(
        &probe,
        vec![
            reply(""),
            reply(ID),
            reply(""),
            Reply::Time { ms: 0 },
            inspected(&probe, ID, PURPOSE, "exited", false),
            reply(report("ABSENT\n", "tmux 3.6a\n", Some(0), false)),
            reply(""),
        ],
    )
    .await;
    assert_eq!(
        result.unwrap(),
        Outcome::Usable {
            tmux: "tmux 3.6a".to_owned()
        }
    );
    assert_eq!(effects[1]["kind"], "create");
    assert_eq!(effects[1]["name"], probe.name());
    let configuration = &effects[1]["configuration"];
    assert_eq!(configuration["Entrypoint"], json!([PROGRAM]));
    assert_eq!(configuration["Cmd"], json!(["probe-provider-tools"]));
    assert_eq!(configuration["NetworkDisabled"], true);
    assert_eq!(configuration["HostConfig"]["ReadonlyRootfs"], true);
    assert_eq!(configuration["HostConfig"]["CapDrop"], json!(["ALL"]));
    assert_eq!(
        configuration["HostConfig"]["SecurityOpt"],
        json!(["no-new-privileges"])
    );
    for prohibited in ["Mounts", "Binds", "CgroupParent", "DeviceRequests"] {
        assert!(configuration["HostConfig"].get(prohibited).is_none());
    }
    assert_eq!(effects[2]["arguments"], json!(["container", "start", ID]));
    assert_eq!(effects[5]["arguments"], json!(["container", "logs", ID]));
    assert_eq!(
        effects[6],
        json!({"kind":"docker","arguments":["container","rm",ID],"cleanup":true})
    );
}

#[tokio::test]
async fn verifies_retained_identity_and_refuses_an_unconfirmed_create_id() {
    let probe = probe();
    for earlier in [
        inspected(&probe, FOREIGN, PURPOSE, "exited", false),
        inspected(&probe, ID, "foreign", "exited", false),
        inspected(&probe, ID, PURPOSE, "running", true),
    ] {
        let (result, effects) = script(&probe, vec![reply(ID), earlier]).await;
        assert!(matches!(result, Ok(Outcome::Unknown { .. })));
        assert_eq!(effects.len(), 2);
        assert_eq!(effects[1]["arguments"], json!(["container", "inspect", ID]));
    }
    let (result, effects) = script(
        &probe,
        vec![
            reply(ID),
            inspected(&probe, ID, PURPOSE, "exited", false),
            reply(""),
            reply("not a complete Docker ID"),
        ],
    )
    .await;
    assert!(matches!(result, Ok(Outcome::Unknown { .. })));
    assert_eq!(
        effects[2],
        json!({"kind":"docker","arguments":["container","rm",ID],"cleanup":false})
    );
    assert_eq!(effects[3]["kind"], "create");
}

#[tokio::test]
async fn cleans_the_created_helper_if_runtime_scope_changes() {
    let probe = probe();
    let (result, effects) = script(
        &probe,
        vec![
            reply(""),
            reply(ID),
            Reply::Revoked,
            Reply::Unavailable,
            reply(""),
            reply(""),
        ],
    )
    .await;
    assert!(matches!(result, Err(Failure::Revoked)));
    assert_eq!(
        effects[2],
        json!({"kind":"docker","arguments":["container","start",ID],"cleanup":false})
    );
    assert_eq!(
        effects[4],
        json!({"kind":"docker","arguments":["container","stop","--time","2",ID],"cleanup":true})
    );
    assert_eq!(effects[5]["arguments"], json!(["container", "rm", ID]));
}

#[tokio::test]
async fn a_running_probe_has_a_fixed_poll_interval_and_deadline() {
    let probe = probe();
    let (result, effects) = script(
        &probe,
        vec![
            reply(""),
            reply(ID),
            reply(""),
            Reply::Time { ms: 0 },
            inspected(&probe, ID, PURPOSE, "running", true),
            Reply::Time { ms: 0 },
            Reply::Done,
            inspected(&probe, ID, PURPOSE, "running", true),
            Reply::Time { ms: TIMEOUT_MS },
            reply(""),
        ],
    )
    .await;
    assert_eq!(
        result.unwrap(),
        Outcome::Unknown {
            why: "the check did not finish in time"
        }
    );
    assert_eq!(effects[6], json!({"kind":"delay","ms":500}));
    assert_eq!(effects[9]["arguments"], json!(["container", "rm", ID]));
}

#[test]
fn accepts_only_genuine_reports_and_never_refutes_an_unconfirmed_exec() {
    let known = report("ABSENT\n", "tmux 3.6a\n", Some(0), false);
    assert_eq!(
        classify(&format!("ignored text\n{known}\n")),
        Outcome::Usable {
            tmux: "tmux 3.6a".to_owned()
        }
    );
    assert!(matches!(
        classify(&report("NO-TOOLS\n", "", None, true)),
        Outcome::NoTools { .. }
    ));
    for malformed in [
        format!("{known}\n{{"),
        report("ABSENT\n", "tmux 3.6a\n", Some(0), true),
        report("ABSENT\n", "tmux extra words", Some(0), false),
        report("ABSENT\n", "", None, false),
        report("NO-TOOLS\n", &"t".repeat(257), None, false),
    ] {
        assert!(matches!(classify(&malformed), Outcome::Unknown { .. }));
    }
}
