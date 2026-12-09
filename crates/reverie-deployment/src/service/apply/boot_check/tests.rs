use super::*;

const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const IMAGE: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NAME: &str = "reverie-boot-check-fixture";

fn definition() -> Value {
    body(
        &json!({"Image":IMAGE,"User":"1000:100","Entrypoint":[PROBE],
        "Env":["REVERIE_DATA=/private","REVERIE_PASSWORD=owner-fixture"],
        "HostConfig":{"Binds":["/private:/instances/default"],"NetworkMode":"host",
        "PortBindings":{"3000/tcp":[{"HostPort":"3000"}]}}}),
        &json!({}),
    )
    .unwrap()
}

fn observed(body: &Value) -> Value {
    let mut result = json!({"Id":ID,"Name":format!("/{NAME}"),"Image":IMAGE,"Config":body,
        "HostConfig":body["HostConfig"],"Mounts":[],"State":{"Running":true,"Health":{"Status":"starting"}}});
    result["HostConfig"]["Privileged"] = false.into();
    result["HostConfig"]["PidMode"] = "".into();
    result
}

#[test]
fn boot_keeps_the_image_and_user_but_builds_an_isolated_runtime() {
    let selected = definition();
    let host = &selected["HostConfig"];
    assert_eq!(selected["Image"], IMAGE);
    assert_eq!(selected["User"], "1000:100");
    assert_eq!(host["NetworkMode"], "none");
    assert_eq!(host["ReadonlyRootfs"], true);
    assert_eq!(host["CapDrop"], json!(["ALL"]));
    assert!(host["Binds"].is_null() && host["PortBindings"].is_null());
    assert!(host["Tmpfs"]["/instances/default"].is_string());
    assert!(!selected.to_string().contains("owner-fixture"));
    assert!(!selected.to_string().contains("REVERIE_DATA=/private"));
}

#[test]
fn a_running_but_unready_or_exited_candidate_cannot_pass() {
    let definition = definition();
    let mut running = observed(&definition);
    assert!(!reports_ready(&running, &definition, ID, NAME).unwrap());
    running["State"]["Health"]["Status"] = "healthy".into();
    assert!(reports_ready(&running, &definition, ID, NAME).unwrap());
    running["State"]["Running"] = false.into();
    assert_eq!(
        reports_ready(&running, &definition, ID, NAME)
            .unwrap_err()
            .code(),
        UNREADY
    );
}

#[test]
fn a_healthy_status_with_an_extra_bind_or_network_is_refused() {
    let definition = definition();
    let mut changed = observed(&definition);
    changed["State"]["Health"]["Status"] = "healthy".into();
    changed["Mounts"] =
        json!([{"Type":"bind","Destination":"/secret","Source":"/host/secret","RW":true}]);
    assert_eq!(
        reports_ready(&changed, &definition, ID, NAME)
            .unwrap_err()
            .code(),
        BOUNDARY
    );
    changed["Mounts"] = json!([]);
    changed["NetworkSettings"]["Networks"] = json!({"bridge":{}});
    assert_eq!(
        reports_ready(&changed, &definition, ID, NAME)
            .unwrap_err()
            .code(),
        BOUNDARY
    );
}
