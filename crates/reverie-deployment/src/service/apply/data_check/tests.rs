use super::*;
use std::cell::RefCell;

const IMAGE: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const CHECK: &str = "2222222222222222222222222222222222222222222222222222222222222222";

/// An Engine that records each call and answers as told.
struct Fake {
    offered: bool,
    exit: i64,
    output: String,
    wait_fails: bool,
    calls: RefCell<Vec<String>>,
    created: RefCell<Option<Value>>,
}
impl Fake {
    fn new(offered: bool, exit: i64, output: &str) -> Self {
        Self {
            offered,
            exit,
            output: output.into(),
            wait_fails: false,
            calls: RefCell::default(),
            created: RefCell::default(),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}
impl CheckEngine for Fake {
    fn image(&self, id: &str) -> Result<Value> {
        self.calls.borrow_mut().push(format!("image {id}"));
        let labels = if self.offered {
            json!({ OFFERED: "1" })
        } else {
            json!({})
        };
        Ok(json!({"Config": {"Labels": labels}}))
    }
    fn create_named(&self, name: &str, body: &Value) -> Result<String> {
        self.calls.borrow_mut().push(format!("create {name}"));
        *self.created.borrow_mut() = Some(body.clone());
        Ok(CHECK.into())
    }
    fn start(&self, id: &str) -> Result<()> {
        self.calls.borrow_mut().push(format!("start {id}"));
        Ok(())
    }
    fn wait(&self, id: &str, _timeout: Duration) -> Result<i64> {
        self.calls.borrow_mut().push(format!("wait {id}"));
        if self.wait_fails {
            return Err(DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"));
        }
        Ok(self.exit)
    }
    fn output(&self, id: &str) -> Result<String> {
        self.calls.borrow_mut().push(format!("output {id}"));
        Ok(self.output.clone())
    }
    fn remove(&self, id: &str) -> Result<()> {
        self.calls.borrow_mut().push(format!("remove {id}"));
        Ok(())
    }
}

fn candidate() -> Value {
    json!({
        "Image": IMAGE,
        "User": "1000:100",
        "Env": ["REVERIE_VERSION=v2", "REVERIE_NATIVE_FRONT=1"],
        "Entrypoint": ["/bin/tini", "-g", "-s", "--", "/nix/store/x-runtime/bin/reverie-container-runtime", ENTRY],
        "Cmd": ["reverie", "web"],
        "HostConfig": {"Binds": ["/srv/data:/instances/default"], "PortBindings": {"3000/tcp": [{"HostPort": "3000"}]}},
    })
}

fn run_with(fake: &Fake) -> Result<Value> {
    run(fake, &candidate(), || {
        Ok((PathBuf::from("/srv/data"), "abc".into()))
    })
}

const PASSED: &str = "{\"ok\":true,\"checked\":[\"/instances/default/console/company.json\"],\"problems\":[],\"kept\":[\"company.json employees[id=e1].permissions.manageFuture\"]}\n";

#[test]
fn a_passing_check_runs_the_new_image_read_only_and_removes_its_container() {
    let fake = Fake::new(true, 0, PASSED);
    let outcome = run_with(&fake).unwrap();
    assert_eq!(outcome, json!({"dataCheck":"passed","kept":1}));
    assert_eq!(
        fake.calls(),
        [
            format!("image {IMAGE}"),
            "create reverie-data-check-abc".into(),
            format!("start {CHECK}"),
            format!("wait {CHECK}"),
            format!("output {CHECK}"),
            format!("remove {CHECK}"),
        ]
    );
    let body = fake.created.borrow().clone().unwrap();
    assert_eq!(body["Image"], IMAGE);
    assert_eq!(body["User"], "1000:100");
    assert_eq!(body["Entrypoint"], json!([ENTRY]));
    assert_eq!(body["Cmd"], json!(["--check-data"]));
    assert_eq!(body["NetworkDisabled"], true);
    let host = &body["HostConfig"];
    assert_eq!(
        host["Mounts"],
        json!([{"Type":"bind","Source":"/srv/data","Target":"/instances/default","ReadOnly":true}])
    );
    assert_eq!(host["ReadonlyRootfs"], true);
    assert_eq!(host["NetworkMode"], "none");
    assert_eq!(host["CapDrop"], json!(["ALL"]));
    // Nothing else of the office's configuration: no writable binds, ports or restart.
    assert!(host["Binds"].is_null() && host["PortBindings"].is_null());
    assert_eq!(host["RestartPolicy"], json!({"Name":"no"}));
}

#[test]
fn data_the_new_image_cannot_start_on_refuses_the_update_with_its_reason() {
    let output = "{\"ok\":false,\"checked\":[],\"problems\":[{\"file\":\"/instances/default/console/company.json\",\"reason\":\"employees.0.name: expected string\"}],\"kept\":[]}\n";
    let fake = Fake::new(true, 3, output);
    let error = run_with(&fake).err().unwrap();
    assert_eq!(error.code(), REFUSED);
    assert_eq!(
        error.detail().unwrap(),
        &json!({"exitCode":3,"problems":[{"file":"company.json","reason":"employees.0.name: expected string"}]})
    );
    assert_eq!(fake.calls().last().unwrap(), &format!("remove {CHECK}"));
}

#[test]
fn a_check_that_says_nothing_or_cannot_be_waited_for_refuses_and_still_removes_its_container() {
    let silent = Fake::new(true, 1, "Error: Cannot find module\n");
    assert_eq!(run_with(&silent).err().unwrap().code(), FAILED);
    assert_eq!(silent.calls().last().unwrap(), &format!("remove {CHECK}"));
    let mut lost = Fake::new(true, 0, PASSED);
    lost.wait_fails = true;
    assert_eq!(
        run_with(&lost).err().unwrap().code(),
        "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"
    );
    assert_eq!(lost.calls().last().unwrap(), &format!("remove {CHECK}"));
    // A zero exit without the report is not a pass.
    assert_eq!(decide(0, "").err().unwrap().code(), FAILED);
}

#[test]
fn an_image_without_the_check_is_updated_as_before() {
    let fake = Fake::new(false, 0, "");
    assert_eq!(
        run_with(&fake).unwrap(),
        json!({"dataCheck":"not-offered-by-image"})
    );
    assert_eq!(fake.calls(), [format!("image {IMAGE}")]);
}

#[test]
fn apply_runs_the_check_of_an_image_that_offers_it_before_any_stop() {
    crate::test_namespace::run(
        "service::apply::data_check::tests::apply_runs_the_check_of_an_image_that_offers_it_before_any_stop",
        || {
            use crate::service::rollback::network_tests::fixture::{self, Fixture};
            let f = Fixture::live_accounts();
            let mut offered = fixture::image('f');
            offered["Config"]["Labels"] = json!({ OFFERED: "1" });
            f.port.set(
                format!(
                    "/images/{}/json",
                    f.operation.plan.body["Image"].as_str().unwrap()
                ),
                offered,
            );
            f.ready_source();
            // The controlled Engine refuses the check's create: the update is refused and nothing is stopped.
            let error = f
                .service
                .apply_live_without_backup(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_REFUSED");
            let posts = f.port.posts();
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert!(posts[0].starts_with("POST /containers/create?name=reverie-data-check-"));
            assert!(!f.operation.exists("stop-attempt"));
            assert!(!f.operation.exists("unverified-backup-accepted"));
            f.close();
        },
    );
}

#[test]
fn a_check_that_could_not_run_to_its_end_says_so_and_names_no_data_problem() {
    for (exit, cause) in [
        (137, "the check was killed"),
        (127, "the new image cannot run its check"),
        (1, "the check ended without its report"),
    ] {
        let error = decide(exit, "Error: something\n").err().unwrap();
        assert_eq!(error.code(), FAILED);
        let detail = error.detail().unwrap();
        assert_eq!(detail["exitCode"], exit);
        assert!(
            detail["cause"].as_str().unwrap().starts_with(cause),
            "{detail}"
        );
        assert!(detail.get("problems").is_none());
    }
}
