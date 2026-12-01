use super::*;
use crate::model::DeploymentProfile;

const GPU: &str = "nvidia.com/gpu=GPU-35850527-2c54-02a5-1563-59b3042f27b0";

fn image(env: Value) -> Value {
    json!({"Id":"sha256:fixture", "Config":{"Env":env,"Entrypoint":["/entry"],"Cmd":["web"],"Volumes":null}})
}
fn request(device: &str) -> Value {
    json!([{"Driver":"cdi","Count":0,"DeviceIDs":[device],"Capabilities":null,"Options":null}])
}
/// An office like the live one: a local model, its one CDI device, and its real binds.
fn office(devices: Value) -> Value {
    json!({"Config":image(json!(["REVERIE_LOCAL_MODEL=/models/m.gguf","REVERIE_LOCAL_MODEL_KEY_FILE=/run/reverie-control/models/api-key"]))["Config"],
        "HostConfig":{"Binds":null,"Mounts":[
            {"Type":"bind","Source":"/host/models","Target":"/models","ReadOnly":true},
            {"Type":"bind","Source":"/host/control","Target":"/run/reverie-control"}],
            "DeviceRequests":devices,"Memory":0,"Init":true,"RestartPolicy":{"Name":"unless-stopped"}},
        "Mounts":[
            {"Type":"bind","Source":"/host/models","Destination":"/models","RW":false,"Propagation":"rprivate"},
            {"Type":"bind","Source":"/host/control","Destination":"/run/reverie-control","RW":true,"Propagation":"rprivate"}]})
}
fn body(source: &Value) -> Value {
    create_body(
        source,
        &image(json!([])),
        &image(json!(["REVERIE_NATIVE_FRONT=1"])),
    )
    .unwrap()
    .0
}
/// What the candidate is the source without its GPU request.
fn without(mut host: Value) -> Value {
    host["DeviceRequests"] = Value::Null;
    host
}

#[test]
fn the_next_update_moves_the_office_gpu_to_its_model_container_and_keeps_everything_else() {
    let source = office(request(GPU));
    let body = body(&source);
    let env = environment(&body).unwrap();
    assert_eq!(env[GPU_ENV], GPU);
    assert_eq!(env["REVERIE_LOCAL_MODEL"], "/models/m.gguf");
    assert_eq!(
        env["REVERIE_LOCAL_MODEL_KEY_FILE"],
        "/run/reverie-control/models/api-key"
    );
    assert!(body["HostConfig"]["DeviceRequests"].is_null());
    // Every grant, folder and setting of the office other than its GPU request is the same.
    assert_eq!(
        body["HostConfig"],
        without(crate::binds::project(&source).unwrap())
    );
    assert!(moved(&source, &body).unwrap());
    assert_eq!(
        preview(&source, &body, "reverie").unwrap(),
        Some(ModelContainerPreview {
            name: "reverie-model".into(),
            gpu: GPU.into(),
            moved_from_office: true,
        })
    );
}

#[test]
fn an_office_already_without_its_gpu_keeps_its_model_container_gpu() {
    let first = office(request(GPU));
    let mut running = first.clone();
    running["Config"] = body(&first);
    running["Config"]
        .as_object_mut()
        .unwrap()
        .remove("HostConfig");
    running["HostConfig"]["DeviceRequests"] = Value::Null;
    let second = body(&running);
    assert_eq!(environment(&second).unwrap()[GPU_ENV], GPU);
    assert!(second["HostConfig"]["DeviceRequests"].is_null());
    assert!(!moved(&running, &second).unwrap());
    assert_eq!(
        preview(&running, &second, "reverie").unwrap().unwrap(),
        ModelContainerPreview {
            name: "reverie-model".into(),
            gpu: GPU.into(),
            moved_from_office: false,
        }
    );
}

#[test]
fn any_other_gpu_request_and_an_office_without_a_local_model_keep_their_requests() {
    let mut two = request(GPU);
    two[0]["DeviceIDs"] = json!([GPU, GPU]);
    let mut options = request(GPU);
    options[0]["Options"] = json!({"x":"y"});
    let mut driver = request(GPU);
    driver[0]["Driver"] = json!("nvidia");
    for devices in [
        two,
        options,
        driver,
        request("nvidia.com/gpu=all"),
        json!([request(GPU)[0], request(GPU)[0]]),
    ] {
        let source = office(devices.clone());
        let body = body(&source);
        assert_eq!(body["HostConfig"]["DeviceRequests"], devices);
        assert!(!environment(&body).unwrap().contains_key(GPU_ENV));
        assert_eq!(preview(&source, &body, "reverie").unwrap(), None);
    }
    let mut no_model = office(request(GPU));
    no_model["Config"]["Env"] = json!([]);
    let body = body(&no_model);
    assert_eq!(body["HostConfig"]["DeviceRequests"], request(GPU));
    assert_eq!(office_gpu(&no_model).unwrap(), None);
}

#[test]
fn a_request_recorded_before_the_move_stays_valid_and_a_changed_one_does_not() {
    let source = office(request(GPU));
    // Recorded by an earlier tool: the request kept the GPU and names no model container.
    let mut historical = body(&source);
    historical["HostConfig"]["DeviceRequests"] = request(GPU);
    historical["Env"] = json!(
        environment(&historical)
            .unwrap()
            .into_iter()
            .filter(|(key, _)| key != GPU_ENV)
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
    );
    assert!(!moved(&source, &historical).unwrap());
    assert_eq!(preview(&source, &historical, "reverie").unwrap(), None);
    // Another device, or a request that kept the GPU while naming the model container's, refuses.
    let mut other = body(&source);
    other["Env"] = json!([
        "REVERIE_MODEL_CONTAINER_GPU=nvidia.com/gpu=GPU-00000000-0000-0000-0000-000000000000"
    ]);
    assert_eq!(moved(&source, &other).unwrap_err().code(), INVALID);
    let mut both = body(&source);
    both["HostConfig"]["DeviceRequests"] = request(GPU);
    assert_eq!(moved(&source, &both).unwrap_err().code(), INVALID);
    assert_eq!(
        preview(&source, &both, "reverie").unwrap_err().code(),
        INVALID
    );
}

#[test]
fn the_protected_website_profile_moves_the_gpu_the_same_way() {
    let mut source = office(request(GPU));
    source["Config"]["User"] = json!("1000:100");
    let host = &mut source["HostConfig"];
    host["ReadonlyRootfs"] = json!(true);
    host["Privileged"] = json!(false);
    host["CapDrop"] = json!(["ALL"]);
    host["CapAdd"] = Value::Null;
    host["SecurityOpt"] = json!(["no-new-privileges:true"]);
    host["PidMode"] = json!("");
    host["IpcMode"] = json!("private");
    host["Tmpfs"] = json!({"/tmp":"rw,nosuid,nodev,size=256m,mode=1777",
        "/run":"rw,nosuid,nodev,noexec,size=16m,mode=0755,uid=1000,gid=100"});
    let (body, _) = create_body_profile(
        &source,
        &image(json!([])),
        &image(json!(["REVERIE_NATIVE_FRONT=1"])),
        DeploymentProfile::ProtectedWebsite,
    )
    .unwrap();
    assert!(body["HostConfig"]["DeviceRequests"].is_null());
    assert_eq!(environment(&body).unwrap()[GPU_ENV], GPU);
    validate_profile_body(&source, &body, DeploymentProfile::ProtectedWebsite).unwrap();
    // The same request with the GPU still in it is what an earlier tool recorded: still valid.
    let mut historical = body.clone();
    historical["HostConfig"]["DeviceRequests"] = request(GPU);
    historical["Env"] = json!(["REVERIE_NATIVE_FRONT=1"]);
    validate_profile_body(&source, &historical, DeploymentProfile::ProtectedWebsite).unwrap();
}

#[test]
fn a_candidate_the_engine_shows_with_an_empty_request_list_matches() {
    let source = office(request(GPU));
    let body = body(&source);
    let mut actual = body["HostConfig"].clone();
    actual["DeviceRequests"] = json!([]);
    crate::binds::equivalent(&actual, &body["HostConfig"]).unwrap();
    actual["DeviceRequests"] = request(GPU);
    assert!(crate::binds::equivalent(&actual, &body["HostConfig"]).is_err());
}

#[test]
fn only_the_office_model_container_is_its_own() {
    let labelled = json!({"Name":"/reverie-model","Config":{"Labels":{
        "org.reverie.purpose":"office-model-v1","reverie.office.model.office":"reverie"}}});
    assert!(made_by(&labelled, "reverie"));
    assert!(!made_by(&labelled, "other"));
    let mut renamed = labelled.clone();
    renamed["Name"] = json!("/reverie-model-old");
    assert!(!made_by(&renamed, "reverie"));
    let mut foreign = labelled;
    foreign["Config"]["Labels"]["org.reverie.purpose"] = json!("boxed-nix-prepare-v1");
    assert!(!made_by(&foreign, "reverie"));
}

#[test]
fn a_plan_from_before_the_preview_field_that_carried_the_model_container_gpu_stays_valid() {
    // An office whose GPU was already in its model container, as an earlier update left it.
    let mut source = office(Value::Null);
    source["Config"]["Env"]
        .as_array_mut()
        .unwrap()
        .push(json!(format!("{GPU_ENV}={GPU}")));
    let carried = json!({"Env":[format!("{GPU_ENV}={GPU}")],"HostConfig":{"DeviceRequests":null}});
    assert!(recorded_before_preview(&source, &carried).unwrap());
    // Naming another device is not a carried-over request.
    let other = json!({"Env":[format!("{GPU_ENV}=nvidia.com/gpu=GPU-00000000-0000-0000-0000-000000000000")],
        "HostConfig":{"DeviceRequests":null}});
    assert!(!recorded_before_preview(&source, &other).unwrap());
    // A request that moves the office's own GPU always needs its preview.
    let office_gpu = office(request(GPU));
    assert!(!recorded_before_preview(&office_gpu, &body(&office_gpu)).unwrap());
    // An office with no model container GPU has nothing to carry.
    let plain = office(Value::Null);
    assert!(!recorded_before_preview(&plain, &carried).unwrap());
}
