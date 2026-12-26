use super::*;
use http_body_util::BodyExt;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};

const BOX: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const SECOND: &str = "22222222-2222-4222-8222-222222222222";
const CEILING_JOURNAL: &str = "docker-pool-cpu-ceiling.jsonl";
const RESERVATION_JOURNAL: &str = "docker-cpu-reservation.jsonl";

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A private data directory with one employee of a four-CPU pool, and a two-thread first core.
struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let name = format!(
            "reverie-docker-resources-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let root = std::env::temp_dir().join(name);
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let tree = Self(root);
        let pool = json!({
            "memoryMaxBytes": 8_589_934_592u64, "swapMaxBytes": 0, "pidsMax": 4096,
            "cpuWeight": 100, "allowedCpus": [0, 1, 2, 3]
        });
        let policy = json!({
            "memoryMaxBytes": 4_294_967_296u64, "memoryHighBytes": 3_221_225_472u64,
            "swapMaxBytes": 0, "pidsMax": 512, "cpuWeight": 100, "allowedCpus": [0, 1, 2, 3],
            "pool": pool
        });
        let company = json!({ "employees": [{
            "id": "44444444-4444-4444-8444-444444444444", "name": "Sam",
            "dockerResourcePolicy": policy
        }] });
        tree.write("company.json", &company.to_string());
        fs::create_dir_all(tree.0.join("cpu/cpu0/topology")).unwrap();
        tree.write("cpu/online", "0-3\n");
        tree.write("cpu/cpu0/topology/thread_siblings_list", "0,2\n");
        tree
    }

    fn write(&self, leaf: &str, text: &str) {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o600);
        std::io::Write::write_all(
            &mut options.open(self.0.join(leaf)).unwrap(),
            text.as_bytes(),
        )
        .unwrap();
    }

    fn text(&self, leaf: &str) -> Option<String> {
        fs::read_to_string(self.0.join(leaf)).ok()
    }

    /// Work whose runtime and sign-in hold for the given number of questions each.
    fn work(&self, runtime: u32, authority: u32) -> Work {
        Work {
            root: self.0.clone(),
            box_id: BOX.to_owned(),
            cpus: self.0.join("cpu"),
            runtime: holding(runtime),
            authority: holding(authority),
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn holding(times: u32) -> Box<dyn Fn() -> bool + Send> {
    let asked = AtomicU32::new(0);
    Box::new(move || asked.fetch_add(1, Ordering::Relaxed) < times)
}

fn parsed(text: &str) -> Value {
    js_json::parse(text, 16).unwrap()
}

fn decision(route: Route, body: &str) -> Decision {
    route.request(Some(&parsed(body))).unwrap()
}

fn ceiling(revision: &str, expected: Option<&str>, cores: Option<u32>) -> Decision {
    let body = json!({
        "revision": revision, "expectedRevision": expected, "scope": "all-employees",
        "cpuCores": cores
    });
    decision(Route::CeilingDecide, &body.to_string())
}

fn reservation(revision: &str, reserved: &[u16]) -> Decision {
    let body = json!({
        "revision": revision, "expectedRevision": null, "scope": "all-employees",
        "reservedCpus": reserved
    });
    decision(Route::ReservationDecide, &body.to_string())
}

async fn sent(reply: Reply) -> (u16, String) {
    let status = reply.status().as_u16();
    let bytes = reply.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn answered(route: Route, outcome: Result<Value, Failure>) -> (u16, String) {
    sent(envelope(route, outcome)).await
}

fn coded(status: u16, code: &str) -> (u16, String) {
    let body = format!(r#"{{"success":false,"error":{{"code":"{code}"}}}}"#);
    (status, body)
}

#[test]
fn only_the_five_console_routes_are_taken() {
    let at = |method: Method, path: &str| Route::at(&method, path);
    assert_eq!(at(Method::GET, CEILING), Some(Route::CeilingStatus));
    assert_eq!(at(Method::PUT, CEILING), Some(Route::CeilingDecide));
    assert_eq!(at(Method::POST, CEILING_APPLY), Some(Route::CeilingApply));
    assert_eq!(at(Method::GET, RESERVATION), Some(Route::ReservationStatus));
    assert_eq!(at(Method::PUT, RESERVATION), Some(Route::ReservationDecide));
    for (method, path) in [
        (Method::POST, CEILING),
        (Method::DELETE, CEILING),
        (Method::GET, CEILING_APPLY),
        (Method::PUT, CEILING_APPLY),
        (Method::POST, RESERVATION),
        (
            Method::POST,
            "/api/company/docker-resources/cpu-reservation/apply",
        ),
        (Method::GET, "/api/company/docker-resources/cpu-ceiling/"),
        (Method::GET, "/api/company/docker-resources"),
        (Method::GET, "/api/company/docker-resources/memory"),
    ] {
        assert_eq!(Route::at(&method, path), None, "{method} {path}");
    }
    assert!(!Route::CeilingStatus.writes() && !Route::ReservationStatus.writes());
    assert!(Route::CeilingDecide.writes() && Route::CeilingApply.writes());
    assert!(Route::ReservationDecide.writes());
}

#[test]
fn a_machine_header_is_never_the_owner() {
    for name in MACHINE_HEADERS {
        let mut headers = HeaderMap::new();
        headers.insert(name, "anything".parse().unwrap());
        assert!(machine_call(&headers), "{name}");
    }
    let mut headers = HeaderMap::new();
    headers.insert("cookie", "reverie_session=x".parse().unwrap());
    assert!(!machine_call(&headers));
}

#[test]
fn a_body_is_the_console_strict_schema_or_no_request() {
    let apply = |body: Option<&str>| {
        Route::CeilingApply
            .request(body.map(parsed).as_ref())
            .is_some()
    };
    assert!(apply(None) && apply(Some("{}")));
    assert!(!apply(Some(r#"{"cpuCores":24}"#)) && !apply(Some("[]")) && !apply(Some("null")));
    let valid = format!(
        r#"{{"revision":"{FIRST}","expectedRevision":null,"scope":"all-employees","cpuCores":2}}"#
    );
    assert!(
        Route::CeilingDecide
            .request(Some(&parsed(&valid)))
            .is_some()
    );
    assert!(Route::CeilingDecide.request(None).is_none());
    // A ceiling is no reservation, and the caller never names the kernel value itself.
    assert!(
        Route::ReservationDecide
            .request(Some(&parsed(&valid)))
            .is_none()
    );
    let named = valid.replace(r#""cpuCores":2"#, r#""cpuCores":2,"cpuMax":"max 100000""#);
    assert!(
        Route::CeilingDecide
            .request(Some(&parsed(&named)))
            .is_none()
    );
    assert!(Route::ReservationDecide.request(None).is_none());
    assert!(Route::CeilingStatus.request(None).is_some());
    assert!(Route::ReservationStatus.request(None).is_some());
}

#[tokio::test]
async fn answers_in_the_console_envelopes_and_codes() {
    let data = parsed(r#"{"state":"approval-saved","approved":{"cpuCores":24}}"#);
    assert_eq!(
        answered(Route::CeilingDecide, Ok(data)).await,
        (
            200,
            r#"{"success":true,"data":{"state":"approval-saved","approved":{"cpuCores":24}}}"#
                .to_owned()
        )
    );
    let helper = Failure::Refused("DOCKER_POOL_CPU_HELPER_REQUIRED".to_owned());
    assert_eq!(
        answered(Route::CeilingApply, Err(helper)).await,
        coded(409, "DOCKER_POOL_CPU_HELPER_REQUIRED")
    );
    for (route, prefix) in [
        (Route::CeilingStatus, "DOCKER_POOL_CPU_CEILING"),
        (Route::CeilingDecide, "DOCKER_POOL_CPU_CEILING"),
        (Route::CeilingApply, "DOCKER_POOL_CPU_CEILING"),
        (Route::ReservationStatus, "DOCKER_CPU_RESERVATION"),
        (Route::ReservationDecide, "DOCKER_CPU_RESERVATION"),
    ] {
        assert_eq!(
            answered(route, Err(Failure::Invalid)).await,
            coded(400, &format!("{prefix}_INVALID_INPUT"))
        );
        assert_eq!(
            answered(route, Err(Failure::Forbidden)).await,
            coded(403, &format!("{prefix}_REFUSED"))
        );
        assert_eq!(
            answered(route, Err(Failure::Unconfirmed)).await,
            coded(409, &format!("{prefix}_UNCONFIRMED"))
        );
    }
}

#[tokio::test]
async fn a_request_is_refused_for_its_runtime_before_its_caller() {
    let seen = |box_id: Option<&str>, permitted| Admitted {
        box_id: box_id.map(str::to_owned),
        permitted,
    };
    assert!(
        seen(Some(BOX), true)
            .refusal(Route::CeilingDecide)
            .is_none()
    );
    let stranger = seen(Some(BOX), false).refusal(Route::ReservationDecide);
    assert_eq!(
        sent(stranger.unwrap()).await,
        coded(403, "DOCKER_CPU_RESERVATION_REFUSED")
    );
    for permitted in [false, true] {
        let stale = seen(None, permitted).refusal(Route::CeilingStatus);
        assert_eq!(
            sent(stale.unwrap()).await,
            coded(409, "DOCKER_POOL_CPU_CEILING_UNCONFIRMED")
        );
    }
}

#[test]
fn records_a_ceiling_this_office_cannot_apply_and_leaves_it_pending() {
    let tree = Tree::new();
    let work = tree.work(u32::MAX, u32::MAX);
    let mut before = String::new();
    js_json::stringify(&work.run(&Decision::CeilingStatus).unwrap(), &mut before);
    assert_eq!(
        before,
        format!(
            r#"{{"boxId":"{BOX}","scope":"all-employees","approved":null,"proposed":{{"cpuCores":1,"poolCpus":4}},"effective":null,"state":"unobserved","code":"DOCKER_POOL_CPU_OBSERVATION_UNCONFIRMED","enforcement":"not-observed","writable":false,"allowedActions":["approve"]}}"#
        )
    );
    assert_eq!(tree.text(CEILING_JOURNAL), None);
    let mut saved = String::new();
    js_json::stringify(
        &work.run(&ceiling(FIRST, None, Some(2))).unwrap(),
        &mut saved,
    );
    assert_eq!(
        saved,
        format!(
            r#"{{"approved":{{"revision":"{FIRST}","cpuCores":2,"cpuMax":"200000 100000"}},"state":"approval-saved","enforcement":"not-observed"}}"#
        )
    );
    assert_eq!(
        tree.text(CEILING_JOURNAL).unwrap(),
        format!(
            r#"{{"version":1,"purpose":"reverie-boxed-pool-cpu-ceiling-v1","revision":"{FIRST}","owner":null,"boxId":"{BOX}","scope":"all-employees","cpuCores":2,"poolCpus":4}}"#
        ) + "\n"
    );
    let mode = fs::metadata(tree.0.join(CEILING_JOURNAL))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        work.run(&Decision::CeilingApply),
        Err(Failure::Refused(
            "DOCKER_POOL_CPU_HELPER_REQUIRED".to_owned()
        ))
    );
    assert_eq!(
        work.run(&ceiling(SECOND, None, Some(3))),
        Err(Failure::Refused(
            "DOCKER_POOL_CPU_CEILING_CHANGED".to_owned()
        ))
    );
    assert_eq!(
        work.run(&ceiling(SECOND, Some(FIRST), Some(5))),
        Err(Failure::Refused(
            "DOCKER_POOL_CPU_CEILING_EXCEEDS_POOL".to_owned()
        ))
    );
    assert_eq!(tree.text(CEILING_JOURNAL).unwrap().lines().count(), 1);
}

#[test]
fn reads_the_host_topology_and_records_the_reserved_cpus() {
    let tree = Tree::new();
    let work = tree.work(u32::MAX, u32::MAX);
    let mut before = String::new();
    js_json::stringify(
        &work.run(&Decision::ReservationStatus).unwrap(),
        &mut before,
    );
    assert_eq!(
        before,
        format!(
            r#"{{"boxId":"{BOX}","scope":"all-employees","topology":{{"onlineCpus":[0,1,2,3],"firstCoreCpus":[0,2]}},"defaultReservedCpus":[0,2],"approved":null,"reservedCpus":[0,2],"source":"default","poolCpus":[0,1,2,3],"employees":[{{"employeeId":"44444444-4444-4444-8444-444444444444","name":"Sam","operationCpus":null,"nextCpus":[1,3],"state":"next-start"}}],"allowedActions":["approve"]}}"#
        )
    );
    let mut saved = String::new();
    js_json::stringify(&work.run(&reservation(FIRST, &[0])).unwrap(), &mut saved);
    assert_eq!(
        saved,
        format!(
            r#"{{"approved":{{"revision":"{FIRST}","reservedCpus":[0]}},"state":"approval-saved","appliesTo":"new-laptop-operations"}}"#
        )
    );
    assert_eq!(
        tree.text(RESERVATION_JOURNAL).unwrap(),
        format!(
            r#"{{"version":1,"purpose":"reverie-boxed-cpu-reservation-v1","revision":"{FIRST}","owner":null,"boxId":"{BOX}","scope":"all-employees","reservedCpus":[0],"onlineCpus":[0,1,2,3]}}"#
        ) + "\n"
    );
    assert_eq!(
        work.run(&reservation(SECOND, &[1])),
        Err(Failure::Refused(
            "DOCKER_CPU_RESERVATION_CHANGED".to_owned()
        ))
    );
    // No kernel topology: nothing is guessed and nothing may be decided.
    fs::remove_file(tree.0.join("cpu/online")).unwrap();
    let blind = work.run(&Decision::ReservationStatus).unwrap();
    let mut text = String::new();
    js_json::stringify(&blind, &mut text);
    assert!(text.contains(r#""topology":null"#) && text.contains("DOCKER_CPU_TOPOLOGY_UNKNOWN"));
}

#[test]
fn a_runtime_or_sign_in_that_ended_reads_and_writes_nothing() {
    let tree = Tree::new();
    let changed = Err(Failure::Refused(RUNTIME_CHANGED.to_owned()));
    for decision in [
        Decision::CeilingStatus,
        ceiling(FIRST, None, Some(2)),
        Decision::CeilingApply,
        Decision::ReservationStatus,
        reservation(FIRST, &[0]),
    ] {
        assert_eq!(tree.work(0, u32::MAX).run(&decision), changed);
        assert_eq!(
            tree.work(u32::MAX, 0).run(&decision),
            Err(Failure::Forbidden)
        );
    }
    // A sign-in that ends once the request is admitted still appends nothing.
    assert_eq!(
        tree.work(u32::MAX, 1).run(&ceiling(FIRST, None, Some(2))),
        Err(Failure::Forbidden)
    );
    assert_eq!(
        tree.work(u32::MAX, 1).run(&reservation(FIRST, &[0])),
        Err(Failure::Forbidden)
    );
    assert_eq!(tree.text(CEILING_JOURNAL), None);
    assert_eq!(tree.text(RESERVATION_JOURNAL), None);
    let mut nowhere = tree.work(u32::MAX, u32::MAX);
    nowhere.box_id = "not-a-box".to_owned();
    assert_eq!(
        nowhere.run(&Decision::CeilingStatus),
        Err(Failure::Unconfirmed)
    );
}
