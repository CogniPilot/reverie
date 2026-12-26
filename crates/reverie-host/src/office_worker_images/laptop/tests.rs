use super::*;
use serde_json::{Value, json};
use std::{cell::RefCell, future::ready};

fn fixture(id: char) -> Image {
    Image::parse(
        &json!({
            "imageId": format!("sha256:{}", id.to_string().repeat(64)),
            "clientManifestDigest": "c".repeat(64)
        })
        .to_string(),
    )
    .unwrap()
}

fn output(decision: Decision) -> Value {
    serde_json::to_value(decision).unwrap()
}

fn usable() -> String {
    json!({"kind":"usable","toolsManifestDigest":"a".repeat(64)}).to_string()
}

fn refused(why: &str) -> String {
    json!({"kind":"refused","why":why}).to_string()
}

#[tokio::test]
async fn configured_read_is_first_and_uncertainty_does_not_trigger_fallback() {
    let configured = fixture('1');
    let choose = |read: Result<String, &'static str>| {
        let initial = configured.clone();
        select(initial, move |effect| {
            assert!(matches!(
                effect,
                Effect::Check {
                    configured: true,
                    ..
                }
            ));
            ready(read.clone())
        })
    };
    assert_eq!(
        output(choose(Ok(usable())).await.unwrap()),
        json!({
            "kind":"configured","image":configured,"toolsManifestDigest":"a".repeat(64)
        })
    );
    assert!(matches!(
        choose(Err("Engine down")).await,
        Err(SelectionError::Read("Engine down"))
    ));
    assert!(matches!(
        choose(Ok("null".to_owned())).await,
        Err(SelectionError::Evidence(DECISION))
    ));
}

#[tokio::test]
async fn deduplicates_and_reads_confirmed_images_before_history() {
    let configured = fixture('1');
    let earlier = fixture('2');
    let retained = fixture('3');
    let unused = fixture('4');
    let mut known = serde_json::to_value(&earlier).unwrap();
    known["confirmedAt"] = json!(800);
    let calls = RefCell::new(Vec::new());
    let decision = select(configured.clone(), |effect| {
        let evidence = match effect {
            Effect::Check {
                image,
                configured: true,
            } => {
                assert_eq!(image, configured);
                refused("missing tools")
            }
            Effect::Candidates => json!({
                "knownGood":[configured,known],
                "used":[{"imageId":"broken"}, retained, earlier, unused, retained]
            })
            .to_string(),
            Effect::Check { image, .. } if image == retained => {
                calls.borrow_mut().push(image);
                usable()
            }
            Effect::Check { image, .. } => {
                calls.borrow_mut().push(image);
                "null".to_owned()
            }
        };
        ready(Ok::<_, ()>(evidence))
    })
    .await
    .unwrap();
    assert_eq!(calls.into_inner(), [earlier, retained.clone()]);
    assert_eq!(
        output(decision),
        json!({
            "kind":"known-good", "configured":configured, "image":retained,
            "why":"missing tools", "toolsManifestDigest":"a".repeat(64)
        })
    );
}

#[tokio::test]
async fn accounts_for_all_refused_candidates_and_fences_effect_errors() {
    let configured = fixture('1');
    let absent = fixture('2');
    let unconfirmed = fixture('3');
    let run = |fail| {
        let initial = configured.clone();
        let absent = absent.clone();
        let candidates = json!({"knownGood":[], "used":[absent, unconfirmed]}).to_string();
        select(initial, move |effect| {
            ready(match effect {
                Effect::Check {
                    configured: true, ..
                } => Ok(refused("no tools")),
                Effect::Candidates => Ok(candidates.clone()),
                Effect::Check { image, .. } if image == absent => Ok(refused("missing")),
                Effect::Check { .. } if fail => Err("scope revoked"),
                Effect::Check { .. } => Ok("null".to_owned()),
            })
        })
    };
    assert_eq!(
        output(run(false).await.unwrap()),
        json!({
            "kind":"held", "configured":configured, "why":"no tools",
            "tried":[{"imageId":absent.image_id,"why":"missing"},
                {"imageId":unconfirmed.image_id,"why":ENGINE_UNKNOWN}]
        })
    );
    assert!(matches!(
        run(true).await,
        Err(SelectionError::Read("scope revoked"))
    ));
}

#[tokio::test]
async fn observes_fixed_metadata_without_conflating_failed_inspects_and_absent_images() {
    let image = fixture('1');
    let commands = RefCell::new(Vec::new());
    let readback = json!([{
        "Id":image.image_id, "Config":{"Labels":{
            (TOOLS_LABEL):"a".repeat(64), (CLIENT_LABEL):image.client_manifest_digest,
            (PROBE_LABEL):"v1"
        }}
    }]);
    let observed = image
        .observe(|arguments| {
            let wire = if arguments[1] == "ls" {
                image.image_id.clone()
            } else {
                readback.to_string()
            };
            commands.borrow_mut().push(arguments);
            ready(Ok::<_, ()>(wire))
        })
        .await
        .unwrap();
    assert_eq!(
        observed,
        Metadata::Labelled {
            tools_manifest_digest: "a".repeat(64),
            native_probe: true,
            plan_source: false,
        }
    );
    assert_eq!(
        commands.into_inner(),
        [
            LIST_ARGS.map(str::to_owned).to_vec(),
            vec![
                "image".to_owned(),
                "inspect".to_owned(),
                image.image_id.clone()
            ]
        ]
    );
    let missing = image
        .observe(|args| {
            assert_eq!(args[1], "ls");
            ready(Ok::<_, ()>(fixture('2').image_id))
        })
        .await
        .unwrap();
    assert_eq!(
        missing,
        Metadata::Refused {
            why: "the container engine does not have it"
        }
    );
    let uncertain = image
        .observe(|args| {
            ready(if args[1] == "ls" {
                Ok(image.image_id.clone())
            } else {
                Err("inspect failed")
            })
        })
        .await;
    assert!(matches!(
        uncertain,
        Err(QualificationError::Read("inspect failed"))
    ));
    let mut wrong = readback.clone();
    wrong[0]["Id"] = json!(fixture('2').image_id);
    assert!(image.inspect(&wrong.to_string()).is_err());
    wrong = readback;
    wrong[0]["Config"]["Labels"][TOOLS_LABEL] = json!("invalid");
    assert_eq!(
        image.inspect(&wrong.to_string()).unwrap(),
        Metadata::Refused {
            why: NO_TOOLS_LABEL
        }
    );
}
