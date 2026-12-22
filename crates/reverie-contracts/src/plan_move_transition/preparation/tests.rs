use super::*;
use serde_json::{Value, json};

fn image(digit: &str) -> String {
    format!("sha256:{}", digit.repeat(64))
}

fn cursor() -> Value {
    json!({
        "seed": { "target": { "workerImage": {
            "imageId": image("a"),
            "sourceImageId": image("b"),
            "clientManifestDigest": "c".repeat(64),
        } } },
    })
}

fn verify(
    preparation: &ImagePreparation,
    observed: &Value,
    manifest: &str,
) -> Result<ImageQualification> {
    let active = json!({
        "imageId": observed["imageId"],
        "clientManifestDigest": observed["clientManifestDigest"],
    });
    preparation.require_image(&observed.to_string(), &active.to_string(), manifest)
}

#[test]
fn an_unissued_or_installed_original_keeps_its_reserved_target() {
    let mut row = cursor();
    let manifest = "d".repeat(64);
    let mut current = row["seed"]["target"]["workerImage"].clone();
    current["imageId"] = json!(image("e"));
    current["clientManifestDigest"] = json!(manifest);
    let reservation = ImagePreparation::parse(&row.to_string()).unwrap();
    assert_eq!(reservation.protocol_digest(&manifest), manifest);
    assert_eq!(
        verify(&reservation, &current, &manifest),
        Ok(ImageQualification::QualifyReservation)
    );

    row["sourceStop"] = json!({"phase": "closed"});
    row["sourceReader"] = json!({"phase": "closed"});
    row["work"] = json!({"phase": "identity-ready", "destination": {}});
    let installed = ImagePreparation::parse(&row.to_string()).unwrap();
    assert_eq!(installed.protocol_digest(&manifest), manifest);
    assert_eq!(
        verify(&installed, &current, &manifest),
        Ok(ImageQualification::InspectInstalled)
    );
    current["sourceImageId"] = json!(image("f"));
    assert_eq!(
        verify(&installed, &current, &manifest),
        Err(CURRENT_PAIR_CHANGED)
    );
}

#[test]
fn paid_recovery_requires_the_exact_original_image_and_changed_capsules_fail_before_stop() {
    let mut row = cursor();
    row["paidDispatch"] = json!({});
    let selected = ImagePreparation::parse(&row.to_string()).unwrap();
    let mut observed = row["seed"]["target"]["workerImage"].clone();
    let manifest = "c".repeat(64);
    assert_eq!(selected.protocol_digest(&"d".repeat(64)), manifest);
    assert_eq!(
        verify(&selected, &observed, &manifest),
        Ok(ImageQualification::ConfirmSelection)
    );
    observed["imageId"] = json!(image("d"));
    assert_eq!(verify(&selected, &observed, &manifest), Err(TARGET_CHANGED));
    assert_eq!(
        verify(&selected, &observed, &"e".repeat(64)),
        Err(EARLIER_IMAGE)
    );
}
