use super::*;
use std::cell::RefCell;

const OFFICE: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const LAPTOP: &str = "sha256:4444444444444444444444444444444444444444444444444444444444444444";
const MANIFEST: &str = "253a0de8ea35e6559fd7124c2e69abbdbe656a5b56ae9a970cc57863de4bbbe6";
const READ: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const CHECK: &str = "3333333333333333333333333333333333333333333333333333333333333333";

/// An Engine that records each call and answers as told.
struct Fake {
    /// The office image's runtime configuration, when it has one.
    configuration: Option<String>,
    /// The laptop image's labels, when the Engine has that image.
    labels: Option<Value>,
    /// What starting tmux answers: an exit code and its output, or the Engine's refusal to start it.
    tmux: Option<(i64, String)>,
    wait_fails: bool,
    calls: RefCell<Vec<String>>,
    created: RefCell<Vec<Value>>,
}
impl Fake {
    /// An office whose laptop image carries the capsule and answers.
    fn good() -> Self {
        Self {
            configuration: Some(json!({"version":1,"workerImageId":LAPTOP}).to_string()),
            labels: Some(json!({ TOOLS_LABEL: MANIFEST, "org.reverie.worker.uid": "1000" })),
            tmux: Some((0, "tmux 3.5a\n".into())),
            wait_fails: false,
            calls: RefCell::default(),
            created: RefCell::default(),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}
impl ToolsEngine for Fake {
    fn image_or_absent(&self, id: &str) -> Result<Option<Value>> {
        self.calls.borrow_mut().push(format!("image {id}"));
        Ok(self
            .labels
            .clone()
            .map(|labels| json!({"Id": id, "Config": {"Labels": labels}})))
    }
    fn create_named(&self, name: &str, body: &Value) -> Result<String> {
        self.calls.borrow_mut().push(format!("create {name}"));
        self.created.borrow_mut().push(body.clone());
        Ok(if name.starts_with("reverie-worker-tools-read-") {
            READ.into()
        } else {
            CHECK.into()
        })
    }
    fn text_file(&self, id: &str, path: &'static str) -> Result<Option<String>> {
        self.calls.borrow_mut().push(format!("read {id} {path}"));
        Ok(self.configuration.clone())
    }
    fn start(&self, id: &str) -> Result<()> {
        self.calls.borrow_mut().push(format!("start {id}"));
        if self.tmux.is_none() {
            return Err(DeploymentError::new("DEPLOYMENT_ENGINE_REFUSED"));
        }
        Ok(())
    }
    fn wait(&self, id: &str, _timeout: Duration) -> Result<i64> {
        self.calls.borrow_mut().push(format!("wait {id}"));
        if self.wait_fails {
            return Err(DeploymentError::new("DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"));
        }
        Ok(self.tmux.as_ref().map_or(127, |(code, _)| *code))
    }
    fn output(&self, id: &str) -> Result<String> {
        self.calls.borrow_mut().push(format!("output {id}"));
        Ok(self
            .tmux
            .as_ref()
            .map(|(_, output)| output.clone())
            .unwrap_or_default())
    }
    fn remove(&self, id: &str) -> Result<()> {
        self.calls.borrow_mut().push(format!("remove {id}"));
        Ok(())
    }
}

fn candidate() -> Value {
    json!({
        "Image": OFFICE,
        "User": "1000:100",
        "Env": ["REVERIE_NATIVE_FRONT=1", BOXED],
        "Entrypoint": ["/bin/tini", "--", "/usr/local/bin/reverie-start"],
        "HostConfig": {"Binds": ["/srv/data:/instances/default"]},
    })
}
fn run_with(fake: &Fake) -> Result<Value> {
    run(fake, &candidate(), || Ok("abc".into()))
}

#[test]
fn a_laptop_image_with_the_capsule_and_an_answering_tmux_passes_and_leaves_no_container() {
    let fake = Fake::good();
    assert_eq!(
        run_with(&fake).unwrap(),
        json!({"workerTools":"verified","workerImageId":LAPTOP,"toolsManifest":MANIFEST})
    );
    assert_eq!(
        fake.calls(),
        [
            "create reverie-worker-tools-read-abc".to_owned(),
            format!("read {READ} {CONFIGURATION}"),
            format!("remove {READ}"),
            format!("image {LAPTOP}"),
            "create reverie-worker-tools-check-abc".to_owned(),
            format!("start {CHECK}"),
            format!("wait {CHECK}"),
            format!("output {CHECK}"),
            format!("remove {CHECK}"),
        ]
    );
    let created = fake.created.borrow().clone();
    // The office image is only read from: its container is never started and carries nothing of the office.
    assert_eq!(created[0]["Image"], OFFICE);
    assert!(!fake.calls().contains(&format!("start {READ}")));
    assert_eq!(created[1]["Image"], LAPTOP);
    assert_eq!(created[1]["Entrypoint"], json!([TMUX]));
    assert_eq!(created[1]["Cmd"], json!(["-V"]));
    // tmux refuses to answer without a UTF-8 locale; the capsule's own archive supplies it.
    assert_eq!(
        created[1]["Env"],
        json!([
            "LANG=C.UTF-8",
            "LC_ALL=C.UTF-8",
            "LOCALE_ARCHIVE=/opt/reverie-worker-tools/share/locale/locale-archive"
        ])
    );
    for body in &created {
        let host = &body["HostConfig"];
        assert_eq!(body["NetworkDisabled"], true);
        assert_eq!(host["NetworkMode"], "none");
        assert_eq!(host["ReadonlyRootfs"], true);
        assert_eq!(host["CapDrop"], json!(["ALL"]));
        assert_eq!(host["RestartPolicy"], json!({"Name":"no"}));
        assert!(host["Binds"].is_null() && host["Mounts"].is_null() && body["User"].is_null());
    }
}

#[test]
fn a_laptop_image_built_without_the_worker_tools_is_refused_before_anything_runs_in_it() {
    // The image of 2026-12-10: every other label of a laptop image, and no worker-tools manifest.
    let mut fake = Fake::good();
    fake.labels = Some(json!({"org.reverie.worker-client.manifest": MANIFEST}));
    let error = run_with(&fake).err().unwrap();
    assert_eq!(error.code(), MISSING);
    let detail = error.detail().unwrap();
    assert_eq!(detail["workerImageId"], LAPTOP);
    assert!(
        detail["cause"]
            .as_str()
            .unwrap()
            .contains("built without the worker tools")
    );
    assert_eq!(fake.calls().last().unwrap(), &format!("image {LAPTOP}"));
    // A label that is not a manifest digest is no label.
    fake.labels = Some(json!({ TOOLS_LABEL: "yes" }));
    assert_eq!(run_with(&fake).err().unwrap().code(), MISSING);
}

#[test]
fn a_laptop_image_that_is_not_on_this_host_is_refused() {
    let mut fake = Fake::good();
    fake.labels = None;
    let error = run_with(&fake).err().unwrap();
    assert_eq!(error.code(), MISSING);
    assert!(
        error.detail().unwrap()["cause"]
            .as_str()
            .unwrap()
            .contains("not on this host")
    );
}

#[test]
fn a_label_alone_is_not_enough_when_tmux_does_not_answer() {
    for tmux in [
        None,
        Some((127, String::new())),
        Some((0, String::new())),
        Some((0, "something else\n".to_owned())),
    ] {
        let mut fake = Fake::good();
        fake.tmux = tmux;
        let error = run_with(&fake).err().unwrap();
        assert_eq!(error.code(), MISSING);
        assert_eq!(error.detail().unwrap()["workerImageId"], LAPTOP);
        assert_eq!(fake.calls().last().unwrap(), &format!("remove {CHECK}"));
    }
}

#[test]
fn a_check_that_cannot_be_waited_for_says_nothing_about_the_image_and_still_removes_its_container()
{
    let mut fake = Fake::good();
    fake.wait_fails = true;
    assert_eq!(
        run_with(&fake).err().unwrap().code(),
        "DEPLOYMENT_ENGINE_RESPONSE_UNKNOWN"
    );
    assert_eq!(fake.calls().last().unwrap(), &format!("remove {CHECK}"));
}

#[test]
fn a_runtime_configuration_that_names_no_laptop_image_is_not_taken_for_a_pass() {
    for text in [
        "not json",
        "{}",
        "{\"workerImageId\":\"latest\"}",
        "{\"workerImageId\":7}",
    ] {
        let mut fake = Fake::good();
        fake.configuration = Some(text.into());
        let error = run_with(&fake).err().unwrap();
        assert_eq!(error.code(), UNCONFIRMED, "{text}");
        assert_eq!(fake.calls().last().unwrap(), &format!("remove {READ}"));
    }
}

#[test]
fn an_office_that_makes_no_laptops_is_not_checked() {
    let fake = Fake::good();
    let mut plain = candidate();
    plain["Env"] = json!(["REVERIE_NATIVE_FRONT=1"]);
    assert_eq!(
        run(&fake, &plain, || panic!("no name is needed")).unwrap(),
        json!({"workerTools":"not-a-boxed-office"})
    );
    assert!(fake.calls().is_empty());
    // A boxed office image without the file: the office itself refuses to start on it, and the data check says so.
    let mut bare = Fake::good();
    bare.configuration = None;
    assert_eq!(
        run_with(&bare).unwrap(),
        json!({"workerTools":"no-runtime-configuration"})
    );
    assert_eq!(bare.calls().last().unwrap(), &format!("remove {READ}"));
}

/// The plan of `f`, recorded again for a boxed office.
fn boxed_plan(f: &mut crate::service::rollback::network_tests::fixture::Fixture) {
    let env = f.operation.plan.body["Env"].as_array_mut().unwrap();
    env.push(json!(BOXED));
    std::fs::write(
        f.operation.directory.join("plan.json"),
        serde_json::to_vec(&f.operation.plan).unwrap(),
    )
    .unwrap();
}

#[test]
fn preview_reads_the_laptop_image_of_a_boxed_office_before_it_records_an_operation() {
    crate::test_namespace::run(
        "service::worker_tools::tests::preview_reads_the_laptop_image_of_a_boxed_office_before_it_records_an_operation",
        || {
            use crate::service::rollback::network_tests::fixture::Fixture;
            // The running office of an update whose claim went stale: a boxed office.
            let f = Fixture::adopting();
            let mut source = f.source.clone();
            source["Config"]["Env"]
                .as_array_mut()
                .unwrap()
                .push(json!(BOXED));
            f.port
                .set("/containers/fixture/json".into(), source.clone());
            f.port
                .set(format!("/containers/{}/json", "e".repeat(64)), source);
            let recorded = || {
                std::fs::read_dir(&f.service.installation.state)
                    .unwrap()
                    .count()
            };
            let before = recorded();
            let error = f
                .service
                .preview_adopting_stale_claim(
                    &format!("sha256:{}", "f".repeat(64)),
                    model::DeploymentProfile::Ordinary,
                    crate::DeploymentPreviewMode::PreserveNetworks,
                    &f.operation.plan.operation,
                    &"e".repeat(64),
                )
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_REFUSED");
            let posts = f.port.posts();
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert!(
                posts[0].starts_with("POST /containers/create?name=reverie-worker-tools-read-")
            );
            assert_eq!(recorded(), before);
            f.close_adoption();
        },
    );
}

#[test]
fn prepare_reads_the_laptop_image_of_a_boxed_office_before_it_claims_or_creates_anything() {
    crate::test_namespace::run(
        "service::worker_tools::tests::prepare_reads_the_laptop_image_of_a_boxed_office_before_it_claims_or_creates_anything",
        || {
            use crate::service::rollback::network_tests::fixture::Fixture;
            let mut f = Fixture::live_accounts();
            let claim = f
                .service
                .installation
                .state
                .join("console-deployment-active.json");
            std::fs::remove_file(&claim).unwrap();
            boxed_plan(&mut f);
            // The controlled Engine refuses the read's create: prepare is refused with nothing claimed or created.
            let error = f
                .service
                .prepare(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_REFUSED");
            let posts = f.port.posts();
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert!(
                posts[0].starts_with("POST /containers/create?name=reverie-worker-tools-read-")
            );
            assert!(!f.operation.exists("create-attempt"));
            assert!(!claim.exists());
            f.close();
        },
    );
}

#[test]
fn apply_reads_the_laptop_image_of_a_boxed_office_before_any_stop() {
    crate::test_namespace::run(
        "service::worker_tools::tests::apply_reads_the_laptop_image_of_a_boxed_office_before_any_stop",
        || {
            use crate::service::rollback::network_tests::fixture::Fixture;
            let mut f = Fixture::live_accounts();
            boxed_plan(&mut f);
            // `candidate_matches` compares the sleeping candidate with the plan, so it is served again.
            f.port.set(
                format!("/containers/{}/json", "b".repeat(64)),
                crate::service::rollback::network_tests::fixture::candidate(&f.operation),
            );
            f.ready_source();
            let error = f
                .service
                .apply_live_without_backup(&f.operation.plan.operation)
                .err()
                .unwrap();
            assert_eq!(error.code(), "DEPLOYMENT_ENGINE_REFUSED");
            let posts = f.port.posts();
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert!(
                posts[0].starts_with("POST /containers/create?name=reverie-worker-tools-read-")
            );
            assert!(!f.operation.exists("stop-attempt"));
            f.close();
        },
    );
}
