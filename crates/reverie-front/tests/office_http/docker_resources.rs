//! The owner's Docker resource decisions over a real socket, on an Office that runs no laptops.
use super::{Fixture, PASSWORD, Running, account};
use serde_json::json;

const CEILING: &str = "/api/company/docker-resources/cpu-ceiling";
const APPLY: &str = "/api/company/docker-resources/cpu-ceiling/apply";
const RESERVATION: &str = "/api/company/docker-resources/cpu-reservation";
const ROUTES: [(&str, &str, &str); 5] = [
    ("GET", CEILING, "DOCKER_POOL_CPU_CEILING"),
    ("PUT", CEILING, "DOCKER_POOL_CPU_CEILING"),
    ("POST", APPLY, "DOCKER_POOL_CPU_CEILING"),
    ("GET", RESERVATION, "DOCKER_CPU_RESERVATION"),
    ("PUT", RESERVATION, "DOCKER_CPU_RESERVATION"),
];

fn body(method: &str, path: &str) -> String {
    let revision = "11111111-1111-4111-8111-111111111111";
    let mut decision = json!({
        "revision": revision, "expectedRevision": null, "scope": "all-employees"
    });
    match (method, path) {
        ("GET", _) => return String::new(),
        ("POST", _) => return "{}".to_owned(),
        (_, CEILING) => decision["cpuCores"] = json!(2),
        _ => decision["reservedCpus"] = json!([0]),
    }
    decision.to_string()
}

#[tokio::test]
async fn only_a_signed_in_human_reaches_the_decisions_and_an_office_without_laptops_has_none() {
    let data = Fixture::new();
    data.write("owner-auth.json", account("owner", 1));
    let running = Running::start(&data.0).await;
    let owner = running.login("owner", PASSWORD).await.cookie();
    let origin = format!("http://{}", running.authority);
    for (method, path, prefix) in ROUTES {
        let body = body(method, path);
        let json = ("content-type", "application/json");
        let signed = [
            json,
            ("cookie", owner.as_str()),
            ("origin", origin.as_str()),
        ];
        let anonymous = running.call(method, path, &body, &[json, signed[2]]).await;
        assert_eq!(anonymous.status, 401, "{method} {path}");
        // A worker, an agent's parent session and a service token are refused as the console
        // refuses them, whatever sign-in they carry.
        for machine in [
            "x-reverie-parent-session",
            "x-reverie-worker-identity",
            "x-reverie-service-token",
        ] {
            let mut headers = signed.to_vec();
            headers.push((machine, "11111111-1111-4111-8111-111111111111"));
            let reply = running.call(method, path, &body, &headers).await;
            assert_eq!(reply.status, 403, "{method} {path} {machine}");
            assert_eq!(
                reply.json,
                json!({"success": false, "error": {"code": format!("{prefix}_REFUSED")}})
            );
        }
        // This Office runs no laptops, so it has no box to decide for.
        let reply = running.call(method, path, &body, &signed).await;
        assert_eq!(reply.status, 404, "{method} {path}");
        assert_eq!(reply.json["error"], "Office route is unavailable");
    }
    for journal in [
        "docker-pool-cpu-ceiling.jsonl",
        "docker-cpu-reservation.jsonl",
    ] {
        assert!(!data.0.join(journal).exists(), "{journal}");
    }
    running.stop().await;
}
