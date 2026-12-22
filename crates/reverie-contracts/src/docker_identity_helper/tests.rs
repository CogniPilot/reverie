use super::*;
use crate::docker_worker_selection::digest;
use serde_json::json;

const OPERATION: &str = "12345678-1234-4123-8123-123456789abc";

fn selection() -> Value {
    json!({
        "version": 3,
        "employeeId": "12345678-1234-4123-8123-123456789abe",
        "operationId": OPERATION,
        "sessionId": "12345678-1234-4123-8123-123456789abd",
        "imageId": format!("sha256:{}", "a".repeat(64)),
        "clientManifestDigest": "e".repeat(64),
        "boxId": "d".repeat(64),
        "containerId": "f".repeat(64),
        "accountProjection": "b".repeat(64),
        "home": { "source": "/synthetic/home", "user": "1000:1000", "dev": "11", "ino": "12" },
        "plan": {
            "attempt": OPERATION,
            "projectionDigest": "b".repeat(64),
            "payloadDigest": "c".repeat(64),
            "contextSource": "/synthetic/context",
        },
    })
}

fn image() -> Value {
    json!([{
        "Id": format!("sha256:{}", "a".repeat(64)),
        "Config": { "Env": ["PATH=/bin", "HOME=/old", "SYNTHETIC=🛠"], "Volumes": null },
    }])
}

#[test]
fn the_plan_and_credential_configurations_preserve_existing_fingerprints() {
    let expected = [
        "f953ea361d3faed5fb8373fc36d70d9d8a0125afc35dd93bfd25c194c4d7f6fc",
        "05170e8c8ace562b2f075ea4b7631e7d7917821d35e053a275ad05f9b5fe1852",
        "25d9e08307ca0a6e6363d319aca7f6a78b0194391452f8d9a3473cea25f81326",
    ];
    let mut minimal = selection();
    minimal["plan"]
        .as_object_mut()
        .unwrap()
        .remove("contextSource");
    let mut credential = minimal.clone();
    credential["version"] = json!(2);
    credential["plan"] = Value::Null;
    for (input, fingerprint) in [selection(), minimal, credential].into_iter().zip(expected) {
        let data = configuration(&input.to_string(), &image().to_string()).unwrap();
        assert_eq!(digest(&data.to_string()).unwrap(), fingerprint);
    }
}

#[test]
fn foreign_images_implicit_volumes_and_ambiguous_environment_never_create_a_config() {
    let input = selection().to_string();
    let mut invalid = image();
    invalid[0]["Id"] = json!(format!("sha256:{}", "0".repeat(64)));
    assert_eq!(
        configuration(&input, &invalid.to_string()),
        Err("DOCKER_IDENTITY_IMAGE_UNCONFIRMED")
    );
    let mut invalid = image();
    invalid[0]["Config"]["Volumes"] = json!({ "/data": {} });
    assert_eq!(
        configuration(&input, &invalid.to_string()),
        Err("DOCKER_IDENTITY_IMAGE_IMPLICIT_STORAGE_UNSUPPORTED")
    );
    for entries in [
        json!(["PATH=/bin", "PATH=/tmp"]),
        json!(["=value"]),
        json!([null]),
    ] {
        invalid = image();
        invalid[0]["Config"]["Env"] = entries;
        assert_eq!(
            configuration(&input, &invalid.to_string()),
            Err("DOCKER_IDENTITY_IMAGE_ENV_UNKNOWN")
        );
    }
}

#[test]
fn cannot_change_plan_scope_or_inherit_a_context_from_an_unrelated_path() {
    let mut input = selection();
    input["plan"]["contextSource"] = json!("/synthetic/../elsewhere");
    assert_eq!(
        configuration(&input.to_string(), &image().to_string()),
        Err("DOCKER_PLAN_INSTALL_SCOPE_CHANGED")
    );
    let mut input = selection();
    input["accountProjection"] = json!("0".repeat(64));
    assert_eq!(
        configuration(&input.to_string(), &image().to_string()),
        Err("DOCKER_PLAN_INSTALL_SCOPE_CHANGED")
    );
    let mut input = selection();
    input["plan"] = Value::Null;
    assert_eq!(
        configuration(&input.to_string(), &image().to_string()),
        Err("DOCKER_PLAN_INSTALL_PROTOCOL_REQUIRED")
    );
}

fn inspected(wanted: &Value) -> Value {
    let mut host = wanted["HostConfig"].clone();
    host["RestartPolicy"]["MaximumRetryCount"] = json!(0);
    let binds: Vec<_> = host["Mounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mount| {
            json!({
                "Type": mount["Type"], "Source": mount["Source"], "Destination": mount["Target"],
                "RW": !mount["ReadOnly"].as_bool().unwrap(),
            })
        })
        .collect();
    let home = host["Mounts"].as_array_mut().unwrap().last_mut().unwrap();
    home.as_object_mut().unwrap().remove("ReadOnly");
    let mut config = wanted.clone();
    config["Labels"]["unrelated.label"] = json!("extra");
    json!([{
        "Id": "1".repeat(64), "Image": wanted["Image"], "Config": config,
        "HostConfig": host, "Mounts": binds,
    }])
}

#[test]
fn exact_plan_inspection_accepts_docker_defaults_and_recovers_only_bound_inputs() {
    let wanted = configuration(&selection().to_string(), &image().to_string()).unwrap();
    let observed = inspected(&wanted);
    let id = "1".repeat(64);
    assert_eq!(
        inspect(&id, &wanted.to_string(), &observed.to_string()),
        Ok(observed[0].clone())
    );
    let material =
        serde_json::to_value(recorded_plan_material(&id, &observed.to_string()).unwrap()).unwrap();
    assert_eq!(
        material,
        json!({"payloadDigest":"c".repeat(64),"contextSource":"/synthetic/context"})
    );

    let wrong = "2".repeat(64);
    assert!(recorded_plan_material(&wrong, &observed.to_string()).is_err());
    let mut moved = observed.clone();
    moved[0]["HostConfig"]["Mounts"][0]["BindOptions"]["NonRecursive"] = json!(false);
    assert!(recorded_plan_material(&id, &moved.to_string()).is_err());
    assert_eq!(
        inspect(&id, &wanted.to_string(), &moved.to_string()),
        Err("DOCKER_PLAN_INSTALL_HELPER_SECURITY_CHANGED")
    );

    let mut moved = observed;
    moved[0]["Mounts"][0]["RW"] = json!(true);
    assert_eq!(
        inspect(&id, &wanted.to_string(), &moved.to_string()),
        Err("DOCKER_IDENTITY_HELPER_HOME_CHANGED")
    );
}

#[test]
fn helper_discovery_does_not_accept_device_access_or_changed_process_settings() {
    let wanted = configuration(&selection().to_string(), &image().to_string()).unwrap();
    let id = "1".repeat(64);
    for (key, changed) in [
        ("Privileged", json!(true)),
        ("Devices", json!([{}])),
        ("CapAdd", json!(["SYS_ADMIN"])),
        ("NetworkMode", json!("host")),
        ("PidMode", json!("host")),
        (
            "RestartPolicy",
            json!({ "Name": "on-failure", "MaximumRetryCount": 3 }),
        ),
    ] {
        let mut observed = inspected(&wanted);
        observed[0]["HostConfig"][key] = changed;
        assert_eq!(
            inspect(&id, &wanted.to_string(), &observed.to_string()),
            Err(SECURITY),
            "{key}"
        );
    }
    let mut observed = inspected(&wanted);
    observed[0]["Config"]["Healthcheck"]["Test"] = json!(["CMD", "unrelated"]);
    assert_eq!(
        inspect(&id, &wanted.to_string(), &observed.to_string()),
        Err("DOCKER_PLAN_INSTALL_HELPER_SECURITY_CHANGED")
    );
}

#[test]
fn only_a_created_helper_can_start_and_only_a_clean_exit_can_be_acknowledged() {
    let mut observed = json!({
        "State": {
            "Running": false, "Status": "created", "Pid": 0, "Restarting": false, "Dead": false,
        },
    });
    assert_eq!(RequiredState::Created.confirm(&observed), Ok(()));
    assert!(RequiredState::SuccessfulExit.confirm(&observed).is_err());

    observed["State"]["Status"] = json!("exited");
    observed["State"]["ExitCode"] = json!(0);
    observed["State"]["OOMKilled"] = json!(false);
    observed["State"]["Paused"] = json!(false);
    assert_eq!(RequiredState::SuccessfulExit.confirm(&observed), Ok(()));
    assert!(RequiredState::Created.confirm(&observed).is_err());

    for (key, invalid) in [
        ("ExitCode", json!(1)),
        ("Pid", json!(401)),
        ("OOMKilled", json!(true)),
        ("Paused", json!(true)),
        ("Restarting", json!(true)),
        ("Dead", json!(true)),
        ("Running", json!(true)),
    ] {
        let mut stale = observed.clone();
        stale["State"][key] = invalid;
        assert!(
            RequiredState::SuccessfulExit.confirm(&stale).is_err(),
            "{key}"
        );
    }
}
