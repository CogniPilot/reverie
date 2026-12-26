use super::*;
use serde_json::{Value, json};
use std::{cell::RefCell, future::ready};

fn id(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}

fn request(selection: Value) -> Value {
    json!({
        "sourceImageId": id('a'), "imageId": id('b'),
        "clientManifestDigest": "c".repeat(64), "selection": selection,
    })
}

fn selection(kind: &str) -> Value {
    json!({ "kind": kind, "sourceImageIds": [id('a')] })
}

fn response(digit: char, layers: &[&str]) -> Value {
    json!([{
        "Id": id(digit), "RootFS": { "Layers": layers },
        "Config": { "Entrypoint": null, "Labels": {
            (CLIENT_LABEL): "c".repeat(64), (INIT_LABEL): "v1", (PLAN_SOURCE_READ_LABEL): "v1"
        } },
    }])
}

async fn observe(
    request: Value,
    source: Value,
    target: Value,
) -> (Result<String, QualificationError<()>>, Vec<Vec<String>>) {
    let reads = RefCell::new(Vec::new());
    let qualification = ImageQualification::parse(&request.to_string()).unwrap();
    let result = qualification
        .read(|args| {
            let wire = if args[2] == id('a') { &source } else { &target };
            reads.borrow_mut().push(args);
            ready(Ok(wire.to_string()))
        })
        .await
        .map(|qualified| serde_json::to_string(&qualified).unwrap());
    (result, reads.into_inner())
}

#[tokio::test]
async fn the_same_immutable_source_and_target_use_one_qualified_inspection() {
    let mut request = request(selection("current"));
    request["imageId"] = Value::String(id('a'));
    let source = response('a', &["layer"]);
    let (result, reads) = observe(request.clone(), source.clone(), Value::Null).await;
    assert!(result.is_ok());
    assert_eq!(
        reads,
        [vec!["image".to_owned(), "inspect".to_owned(), id('a')]]
    );

    let mut mismatched = source;
    mismatched[0]["Config"]["Labels"][CLIENT_LABEL] = Value::String("d".repeat(64));
    let (result, reads) = observe(request, mismatched, Value::Null).await;
    assert!(matches!(
        result,
        Err(QualificationError::Inspection(IMAGE_CHANGED))
    ));
    assert_eq!(reads.len(), 1);
}

#[tokio::test]
async fn replacement_accepts_independent_layers_and_placement_requires_ancestry() {
    let source = response('a', &["a"]);
    let target = response('b', &["b"]);
    let (result, reads) = observe(request(selection("plan")), source.clone(), target.clone()).await;
    let pair: Value = serde_json::from_str(&result.unwrap()).unwrap();
    assert_eq!(
        pair,
        json!({ "sourceImageId": id('a'), "imageId": id('b'), "clientManifestDigest": "c".repeat(64) })
    );
    assert_eq!(
        reads,
        [
            vec!["image".to_owned(), "inspect".to_owned(), id('a')],
            vec!["image".to_owned(), "inspect".to_owned(), id('b')]
        ]
    );
    let (result, _) = observe(request(selection("current")), source.clone(), target).await;
    assert!(matches!(
        result,
        Err(QualificationError::Inspection(IMAGE_CHANGED))
    ));
    let mut placement = response('b', &["a", "b"]);
    placement[0]["Config"]["Labels"] = json!({(CLIENT_LABEL):"c".repeat(64)});
    let (result, _) = observe(request(selection("current")), source, placement).await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn new_and_retained_plan_images_require_both_rust_roles() {
    let selection = [
        selection("plan"),
        json!({"kind":"retained-plan", "sourceImageIds":[id('a'),id('b')],
            "activeImageId":id('d'), "recordedSourceImageId":id('a')}),
    ];
    for selection in selection {
        let request = request(selection);
        for role in [INIT_LABEL, PLAN_SOURCE_READ_LABEL] {
            let mut target = response('b', &["b"]);
            let labels = target[0]["Config"]["Labels"].as_object_mut().unwrap();
            labels.remove(role);
            let (result, _) = observe(request.clone(), response('a', &["a"]), target).await;
            assert!(matches!(
                result,
                Err(QualificationError::Inspection(PLAN_SOURCE_UNSUPPORTED))
            ));
        }
    }
}

#[tokio::test]
async fn rejects_missing_duplicate_and_changed_engine_evidence() {
    let mut wrong_client = response('b', &["b"]);
    wrong_client[0]["Config"]["Labels"][CLIENT_LABEL] = Value::String("d".repeat(64));
    for target in [wrong_client, response('d', &["b"])] {
        let (result, reads) =
            observe(request(selection("plan")), response('a', &["a"]), target).await;
        assert!(matches!(
            result,
            Err(QualificationError::Inspection(IMAGE_CHANGED))
        ));
        assert_eq!(reads.len(), 2);
    }
    let mut missing_config = response('a', &["a"]);
    missing_config[0]["Config"]
        .as_object_mut()
        .unwrap()
        .remove("Entrypoint");
    let duplicate = json!([response('a', &["a"])[0], response('a', &["a"])[0]]);
    for source in [missing_config, duplicate, json!([])] {
        let (result, reads) =
            observe(request(selection("plan")), source, response('b', &["b"])).await;
        assert!(matches!(
            result,
            Err(QualificationError::Inspection(INVALID))
        ));
        assert_eq!(reads.len(), 1);
    }
    let (result, reads) = observe(
        request(selection("plan")),
        response('d', &["a"]),
        response('b', &["b"]),
    )
    .await;
    assert!(matches!(
        result,
        Err(QualificationError::Inspection(IMAGE_CHANGED))
    ));
    assert_eq!(reads.len(), 1);
}

#[test]
fn selected_and_retained_require_admitted_images_and_exact_ids() {
    let fresh = request(json!({ "kind": "plan", "sourceImageIds": [] }));
    assert_eq!(
        ImageQualification::parse(&fresh.to_string()).err(),
        Some(SOURCE_UNSUPPORTED)
    );
    let retained = |bases, source| {
        request(json!({
            "kind": "retained-plan", "sourceImageIds": bases, "activeImageId": id('d'),
            "recordedSourceImageId": source,
        }))
    };
    let both = [id('a'), id('b')];
    assert!(ImageQualification::parse(&retained(both.clone(), id('a')).to_string()).is_ok());
    assert_eq!(
        ImageQualification::parse(&retained([id('a'), id('d')], id('a')).to_string()).err(),
        Some(SOURCE_UNSUPPORTED)
    );
    assert_eq!(
        ImageQualification::parse(&retained(both, id('d')).to_string()).err(),
        Some(SOURCE_UNSUPPORTED)
    );
    let mut exact = request(json!({ "kind": "recorded", "requireAncestor": false }));
    exact["imageId"] = json!("latest");
    assert_eq!(
        ImageQualification::parse(&exact.to_string()).err(),
        Some(INVALID)
    );
}
