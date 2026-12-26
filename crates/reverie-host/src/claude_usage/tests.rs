use super::*;
use http::Response;
use http_body_util::Full;
use hyper::{server::conn::http1, service::service_fn};
use serde_json::json;
use std::convert::Infallible;
use tokio::io::duplex;

fn fixture_login() -> Value {
    json!({
        "accessToken": "synthetic-private-token",
        "expiresAt": 5_000,
        "scopes": ["user:profile"],
    })
}

#[test]
fn invalid_credentials_never_produce_an_authorization_header() {
    let mut login = fixture_login();
    assert_eq!(login_header(&login, 5_000.0).unwrap_err(), EXPIRED);
    login["scopes"] = json!(["user:inference"]);
    assert_eq!(login_header(&login, 1_000.0).unwrap_err(), SCOPE);
    login["accessToken"] = json!("token\r\nother-header");
    assert_eq!(login_header(&login, 1_000.0).unwrap_err(), MISSING);
    assert!(
        login_header(&fixture_login(), 1_000.0)
            .unwrap()
            .is_sensitive()
    );
}

async fn get(status: StatusCode, body: String) -> Result<Usage> {
    let (client, server) = duplex(4096);
    let witness = login_header(&fixture_login(), 1_000.0).unwrap();
    let serve = tokio::spawn(async move {
        let service = service_fn(move |request: Request<Incoming>| {
            assert_eq!(request.method(), http::Method::GET);
            assert_eq!(request.uri(), PATH);
            assert_eq!(request.headers()[header::HOST], HOST);
            assert_eq!(
                request.headers()[header::AUTHORIZATION],
                "Bearer synthetic-private-token"
            );
            assert_eq!(request.headers()["anthropic-beta"], "oauth-2025-04-20");
            let body = Full::new(Bytes::from(body.clone()));
            async move { Ok::<_, Infallible>(Response::builder().status(status).body(body).unwrap()) }
        });
        let _ = http1::Builder::new()
            .serve_connection(TokioIo::new(server), service)
            .await;
    });
    let result = timeout(Duration::from_secs(2), request(client, witness))
        .await
        .unwrap();
    serve.await.unwrap();
    result
}

#[tokio::test]
async fn projects_only_usage_fields_and_refuses_errors_without_returning_private_body() {
    let body = json!({
        "five_hour": { "utilization": 5, "resets_at": "2026-12-17T18:00:00Z" },
        "email": "private@example.invalid",
        "accessToken": "private-provider-value",
    });
    let usage = get(StatusCode::OK, body.to_string()).await.unwrap();
    let wire = serde_json::to_value(usage).unwrap();
    assert_eq!(wire["fiveHour"]["usedPercentage"], 5.0);
    assert!(wire.get("email").is_none());
    assert!(wire.get("accessToken").is_none());
    for (status, reason) in [
        (StatusCode::UNAUTHORIZED, REFUSED),
        (StatusCode::FORBIDDEN, REFUSED),
        (StatusCode::TOO_MANY_REQUESTS, RATE_LIMITED),
        (StatusCode::INTERNAL_SERVER_ERROR, TEMPORARY),
        (StatusCode::FOUND, TEMPORARY),
    ] {
        assert_eq!(
            get(status, "secret-account-body".into()).await.err(),
            Some(reason)
        );
    }
}

#[tokio::test]
async fn caps_response_bytes_and_reports_missing_windows() {
    for (body, reason) in [
        ("{}".into(), NO_WINDOWS),
        ("not-json".into(), FAILED),
        ("x".repeat(BODY_LIMIT + 1), FAILED),
    ] {
        assert_eq!(get(StatusCode::OK, body).await.err(), Some(reason));
    }
}
