use super::*;
use icu_locale_core::locale;
use serde_json::{Value as Json, json};

const EMPLOYEE: &str = "11111111-1111-4111-8111-111111111111";
const SESSION: &str = "22222222-2222-4222-8222-222222222222";

fn subject() -> Subject<'static> {
    Subject {
        employee: EMPLOYEE,
        session: SESSION,
        deployment: "synthetic",
        boxed: true,
    }
}

fn fixture() -> Json {
    json!({
        "Id": "a".repeat(64), "Image": format!("sha256:{}", "b".repeat(64)),
        "Config": { "User": "1000:100", "Entrypoint": ["/bin/reverie"], "Cmd": null,
            "Env": ["PATH=/bin", "HOME=/home/agent"], "Labels": {
                "reverie.boxed.employee": EMPLOYEE, "reverie.boxed.session": SESSION,
                "reverie.boxed.instance": "synthetic", "reverie.boxed.gpu": "c".repeat(64),
            }
        },
        "HostConfig": {"Privileged": false, "OomKillDisable": false, "Dns": null},
        "Mounts": [
            {"Source": "/local/a", "Destination": "/scratch/a-z", "Type": "bind", "RW": false},
            {"Source": "/local/home", "Destination": "/home/agent", "Type": "bind", "RW": true},
            {"Source": "/local/b", "Destination": "/scratch/a_z", "Type": "bind", "RW": true},
            {"Source": "", "Destination": "/workspace/attachments", "Type": "tmpfs", "RW": false},
        ],
    })
}

fn read(row: &Json) -> Inspection {
    let english = collation::collator(locale!("en-US")).unwrap();
    Inspection::read_with(&row.to_string(), &english).unwrap()
}

fn parsed(value: Json) -> Value {
    js_json::parse_unique(&value.to_string(), 128).unwrap()
}

#[test]
fn engine_defaults_and_the_known_dns_spelling_preserve_the_retained_digest() {
    let mut raw = fixture();
    raw["Config"]["__proto__"] = json!({"discarded": true});
    raw["Mounts"][3]["__proto__"] = json!({"discarded": true});
    raw["HostConfig"]["DnsOptions"] = Json::Null;
    raw["HostConfig"]["DnsSearch"] = Json::Null;
    let expected = read(&raw).original(&subject()).unwrap();
    raw["Config"].as_object_mut().unwrap().remove("Cmd");
    raw["Mounts"][3].as_object_mut().unwrap().remove("Source");
    raw["HostConfig"]["OomKillDisable"] = Json::Null;
    assert_eq!(
        read(&raw).matching(&subject(), &expected),
        Ok(Some(Spelling::Observed))
    );
    raw["HostConfig"]["Dns"] = json!([]);
    assert_eq!(
        read(&raw).matching(&subject(), &expected),
        Ok(Some(Spelling::HistoricalDns([true, false, false])))
    );
    // A Docker daemon restart re-encodes all three unset DNS keys.
    raw["HostConfig"]["DnsOptions"] = json!([]);
    raw["HostConfig"]["DnsSearch"] = json!([]);
    let spelling = read(&raw).matching(&subject(), &expected).unwrap().unwrap();
    assert_eq!(spelling, Spelling::HistoricalDns([true, true, true]));
    assert!(spelling.nulled().eq(["Dns", "DnsOptions", "DnsSearch"]));
    raw["HostConfig"]["DnsSearch"] = json!(["example.invalid"]);
    assert_eq!(read(&raw).matching(&subject(), &expected), Ok(None));
    raw["HostConfig"]["DnsSearch"] = json!([]);
    raw["HostConfig"]["Memory"] = json!(400);
    assert_eq!(read(&raw).matching(&subject(), &expected), Ok(None));
}

#[test]
fn native_order_matches_saved_digests_and_refuses_changed_engine_mounts() {
    let mut raw = fixture();
    let expected = read(&raw).original(&subject()).unwrap();
    // Produced by the previous Office's locale sort and digest writer.
    let Value::Object(golden) = &expected else {
        panic!("object projection");
    };
    for (key, digest) in [
        (
            "mountDigest",
            "fe525301d7067fc9c6386ba157fa5976732cafabe646d78a751e2fc24f22752e",
        ),
        (
            "storageDigest",
            "334db42412e95d30bf7887357a9c32cc71e60ec9c3ed00f232b38917cf673d9b",
        ),
        (
            "configurationDigest",
            "dbd2140dc06ea8bcacd3181c2296d86438c1b7600c559ba3fe9416f6662582da",
        ),
    ] {
        assert_eq!(golden.get(key), Some(&string(digest)), "{key}");
    }
    raw["Mounts"].as_array_mut().unwrap().swap(0, 2);
    assert_eq!(
        read(&raw).matching(&subject(), &expected),
        Ok(Some(Spelling::Observed))
    );
    raw["Mounts"][0]["Source"] = json!("/other/drive");
    assert_eq!(read(&raw).matching(&subject(), &expected), Ok(None));
    raw["Mounts"][0]["Destination"] = json!("/home/agent");
    assert!(matches!(
        Inspection::read(&raw.to_string()),
        Err(Invalid::DuplicateMount)
    ));
}

#[test]
fn excludes_only_declared_gpu_and_fixed_transient_mounts_from_storage() {
    let driver = format!("/nix/store/{}-nvidia-driver", "a".repeat(32));
    let mut raw = fixture();
    let expected = read(&raw).original(&subject()).unwrap();
    raw["Mounts"].as_array_mut().unwrap().extend([
        json!({"Source": driver, "Destination": driver, "Type": "bind", "RW": false}),
        json!({"Source": "/temporary/office", "Destination": "/run/reverie-office", "Type": "bind", "RW": false}),
    ]);
    let current = read(&raw).original(&subject()).unwrap();
    let (Value::Object(expected), Value::Object(current)) = (expected, current) else {
        panic!("object projections");
    };
    assert_ne!(
        expected.get("configurationDigest"),
        current.get("configurationDigest")
    );
    assert_eq!(expected.get("storageDigest"), current.get("storageDigest"));
    let storage = parsed(json!([
        {"type":"bind","source":"/local/home","destination":"/home/agent","readWrite":true,"name":null,"mode":"","propagation":""},
        {"type":"bind","source":"/local/b","destination":"/scratch/a_z","readWrite":true,"name":null,"mode":"","propagation":""},
        {"type":"bind","source":"/local/a","destination":"/scratch/a-z","readWrite":false,"name":null,"mode":"","propagation":""},
    ]));
    let expected = digest_value(&storage);
    assert_eq!(digest_value(&read(&raw).storage()), expected);
    raw["Config"]["Labels"]
        .as_object_mut()
        .unwrap()
        .remove("reverie.boxed.gpu");
    assert_ne!(digest_value(&read(&raw).storage()), expected);
}

fn attachment_overlay() -> Json {
    json!({
        "Type": "tmpfs", "Target": "/workspace/attachments", "ReadOnly": true,
        "TmpfsOptions": {"SizeBytes": 1048576, "Mode": 365},
    })
}

#[test]
fn placement_uses_named_volumes_and_preserves_read_only_mounts_and_overlays() {
    let mut raw = fixture();
    raw["Mounts"][0]["Propagation"] = json!("rshared");
    raw["Mounts"][2]["Type"] = json!("volume");
    raw["Mounts"][2]["Name"] = json!("saved-workspace");
    raw["HostConfig"]["Mounts"] = json!([
        {"Type": "bind", "Source": "/old", "Target": "/scratch/a_z"},
        attachment_overlay(),
    ]);
    let actual = read(&raw).placement().unwrap();
    let expected = parsed(json!([
        {"Type": "bind", "Source": "/local/home", "Target": "/home/agent"},
        {"Type": "volume", "Source": "saved-workspace", "Target": "/scratch/a_z"},
        {"Type": "bind", "Source": "/local/a", "Target": "/scratch/a-z", "ReadOnly": true,
            "BindOptions": {"Propagation": "rshared"}},
        attachment_overlay(),
    ]));
    assert_eq!(digest_value(&actual), digest_value(&expected));

    raw["Mounts"][2].as_object_mut().unwrap().remove("Name");
    assert_eq!(read(&raw).placement(), Err(Invalid::VolumeIdentity));
}

#[test]
fn placement_refuses_writable_unbounded_or_unrecognized_attachment_overlays() {
    for (field, value) in [
        ("/Target", json!("/home/agent")),
        ("/ReadOnly", json!(false)),
        ("/TmpfsOptions/SizeBytes", json!(16_777_217)),
        ("/TmpfsOptions/Mode", json!(512)),
        ("/TmpfsOptions/Mode", json!(0.5)),
    ] {
        let mut raw = fixture();
        let mut overlay = attachment_overlay();
        *overlay.pointer_mut(field).unwrap() = value;
        raw["HostConfig"]["Mounts"] = json!([overlay]);
        assert_eq!(
            read(&raw).placement(),
            Err(Invalid::AttachmentOverlay),
            "{field}"
        );
    }
    let mut raw = fixture();
    raw["HostConfig"]["Mounts"] = json!([
        attachment_overlay(),
        attachment_overlay(),
        attachment_overlay()
    ]);
    assert_eq!(read(&raw).placement(), Err(Invalid::AttachmentOverlay));
}

#[test]
fn unsafe_home_engine_and_oom_settings_do_not_project_an_original() {
    for (field, value, refusal) in [
        (
            "/Config/Labels/reverie.boxed.employee",
            json!("foreign"),
            Invalid::Binding,
        ),
        ("/Mounts/1/RW", json!(false), Invalid::Home),
        ("/Config/Env/1", json!("HOME=/elsewhere"), Invalid::Home),
        (
            "/Mounts/0/Destination",
            json!("/var/run/docker.sock"),
            Invalid::Engine,
        ),
        ("/HostConfig/Privileged", json!(true), Invalid::Engine),
        (
            "/HostConfig/OomKillDisable",
            json!(true),
            Invalid::OomDisabled,
        ),
        ("/HostConfig/OomKillDisable", json!(0), Invalid::OomUnknown),
    ] {
        let mut raw = fixture();
        *raw.pointer_mut(field).unwrap() = value;
        assert_eq!(read(&raw).original(&subject()), Err(refusal), "{field}");
    }
}
