use super::*;
use crate::{
    api::{Reply, Response},
    fixture::{Office, Run, SID, data},
};

const ID: &str = "22222222-2222-4222-8222-222222222222";
const SECRET: &str = "fixture-PAT-DO-NOT-PROJECT";

/// The web as a queue of replies, keeping what each read was sent.
#[derive(Default)]
struct Replies {
    queue: Vec<Result<WebReply, ()>>,
    seen: Vec<(String, Vec<(&'static str, String)>)>,
}

impl Replies {
    fn of(mut queue: Vec<Result<WebReply, ()>>) -> Self {
        queue.reverse();
        Self {
            queue,
            seen: Vec::new(),
        }
    }
}

impl Web for Replies {
    fn get(
        &mut self,
        url: &str,
        headers: &[(&'static str, Zeroizing<String>)],
    ) -> Result<WebReply, ()> {
        let sent = headers
            .iter()
            .map(|(name, value)| (*name, value.to_string()))
            .collect();
        self.seen.push((url.to_owned(), sent));
        self.queue.pop().unwrap_or(Err(()))
    }
}

fn ok(body: &str) -> Result<WebReply, ()> {
    Ok(WebReply {
        status: 200,
        body: body.as_bytes().to_vec(),
        ..WebReply::default()
    })
}

fn redirect(location: &str) -> Result<WebReply, ()> {
    Ok(WebReply {
        status: 302,
        location: Some(location.to_owned()),
        ..WebReply::default()
    })
}

fn office<'a>() -> Office<'a> {
    Office::new(|request| -> Reply {
        match request.path.as_str() {
            "/api/board/identity" => data(&format!(
                r#"{{"identity":{{"kind":"agent","employeeId":"employee-1","sessionId":"{SID}"}}}}"#
            )),
            "/api/publication/credentials" => data(&format!(
                r#"{{"employeeId":"employee-1","sessionId":"{SID}","credentials":[{{"id":"{ID}","name":"repo-code","repositories":["owner/repo"],"createdAt":1,"updatedAt":2}}]}}"#
            )),
            _ => Ok(Response {
                status: 200,
                bytes: Some(Zeroizing::new(SECRET.as_bytes().to_vec())),
                headers: [
                    ("content-type", "application/octet-stream"),
                    ("cache-control", "no-store"),
                    ("x-reverie-employee-id", "employee-1"),
                    ("x-reverie-session-id", SID),
                    ("x-reverie-credential-id", ID),
                ]
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
                ..Response::default()
            }),
        }
    })
}

struct Outcome {
    code: u8,
    run: Run,
    asked_office: usize,
}

fn read_with(web: &mut Replies, query: [&str; 3], grant: Option<&str>) -> Outcome {
    let mut office = office();
    let mut run = Run::new();
    let code = github(&mut run.deps(&mut office), web, query, grant);
    Outcome {
        code,
        run,
        asked_office: office.calls.len(),
    }
}

fn unavailable(outcome: &Outcome) -> bool {
    outcome.code == 4 && outcome.run.io.out.is_empty() && outcome.run.io.err == [UNAVAILABLE]
}

#[test]
fn requires_a_matching_repository_for_a_named_grant_before_any_read() {
    let mut web = Replies::default();
    for (query, grant) in [
        (["issue", "owner/other", "1"], "repo-code"),
        (["issue", "owner/repo", "1"], "other-grant"),
    ] {
        let outcome = read_with(&mut web, query, Some(grant));
        assert!(unavailable(&outcome), "{query:?}");
        assert_eq!(outcome.asked_office, 2, "the list, never the material");
    }
    let outcome = read_with(&mut web, ["push", "owner/repo", "1"], Some("repo-code"));
    assert!(unavailable(&outcome));
    assert_eq!(outcome.asked_office, 0);
    assert!(web.seen.is_empty());
}

#[test]
fn never_forwards_the_token_on_a_log_redirect() {
    let mut web = Replies::of(vec![
        redirect("https://logs.blob.core.windows.net/log?private=1"),
        ok("job output"),
    ]);
    let outcome = read_with(&mut web, ["job-log", "owner/repo", "1"], Some("repo-code"));
    assert_eq!(outcome.code, 0);
    assert_eq!(
        outcome.run.io.out,
        [r#"{"repo":"owner/repo","kind":"job-log","number":"1","data":"job output","more":false}"#]
    );
    assert_eq!(
        web.seen[0].0,
        "https://api.github.com/repos/owner/repo/actions/jobs/1/logs"
    );
    assert_eq!(
        web.seen[0].1,
        [
            ("Accept", "application/vnd.github+json".to_owned()),
            ("User-Agent", "reverie-agent".to_owned()),
            ("Authorization", format!("Bearer {SECRET}")),
        ]
    );
    assert_eq!(
        web.seen[1],
        (
            "https://logs.blob.core.windows.net/log?private=1".to_owned(),
            vec![]
        )
    );
    assert!(!outcome.run.io.all().contains(SECRET));
}

#[test]
fn reads_anonymously_by_default_and_reports_a_further_page() {
    let mut web = Replies::of(vec![Ok(WebReply {
        status: 200,
        link: Some(r#"<https://api.github.com/x?page=2>; rel="next""#.into()),
        body: "[ {\"id\": 1, \"body\": \"h\u{e9}llo\"} ]"
            .as_bytes()
            .to_vec(),
        ..WebReply::default()
    })]);
    let outcome = read_with(&mut web, ["comments", "Owner-1/repo.name", "42"], None);
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.asked_office, 0);
    assert_eq!(
        outcome.run.io.out,
        [
            "{\"repo\":\"Owner-1/repo.name\",\"kind\":\"comments\",\"number\":\"42\",\"data\":[{\"id\":1,\"body\":\"h\u{e9}llo\"}],\"more\":true}"
        ]
    );
    assert_eq!(
        web.seen[0].0,
        "https://api.github.com/repos/Owner-1/repo.name/issues/42/comments?per_page=100"
    );
    assert_eq!(web.seen[0].1.len(), 2, "no Authorization header");
    let mut web = Replies::of(vec![ok(r#"{"number":7}"#)]);
    let outcome = read_with(&mut web, ["issue", "owner/repo", "7"], Some(""));
    assert_eq!((outcome.code, outcome.asked_office), (0, 0));
    assert_eq!(
        web.seen[0].0,
        "https://api.github.com/repos/owner/repo/issues/7"
    );
}

#[test]
fn refuses_a_malformed_repository_or_number_before_any_read() {
    let mut web = Replies::default();
    for (repository, number) in [
        ("owner", "1"),
        ("owner/repo/extra", "1"),
        ("-owner/repo", "1"),
        ("owner/..", "1"),
        ("owner/.", "1"),
        ("owner/repo name", "1"),
        ("owner/repo", "0"),
        ("owner/repo", "01"),
        ("owner/repo", "1x"),
        ("owner/repo", ""),
        ("owner/repo", "1234567890123456789"),
        ("owner/repo\n", "1"),
    ] {
        assert!(
            unavailable(&read_with(&mut web, ["issue", repository, number], None)),
            "{repository} {number}"
        );
    }
    assert!(web.seen.is_empty());
    assert!(valid_repository(&format!(
        "{}/{}",
        "a".repeat(39),
        "b".repeat(100)
    )));
    assert!(!valid_repository(&format!("{}/x", "a".repeat(40))));
    assert!(!valid_repository(&format!("a/{}", "b".repeat(101))));
}

#[test]
fn follows_a_log_redirect_only_to_storage_that_takes_no_credential() {
    for (location, followed) in [
        ("https://logs.blob.core.windows.net/log", true),
        ("https://pipelines.actions.githubusercontent.com/log", true),
        ("https://objects.githubusercontent.com/log", true),
        ("https://LOGS.BLOB.CORE.WINDOWS.NET/log", true),
        ("http://logs.blob.core.windows.net/log", false),
        ("https://user:pass@logs.blob.core.windows.net/log", false),
        ("https://logs.blob.core.windows.net:8443/log", false),
        ("https://blob.core.windows.net.example.org/log", false),
        ("https://githubusercontent.com/log", false),
        ("https://example.org/log", false),
        ("/relative/log", false),
        ("", false),
    ] {
        let mut web = Replies::of(vec![redirect(location), ok("job output")]);
        let outcome = read_with(&mut web, ["job-log", "owner/repo", "1"], None);
        assert_eq!(outcome.code == 0, followed, "{location}");
        assert_eq!(web.seen.len(), if followed { 2 } else { 1 }, "{location}");
    }
    // Only a job log is redirected, once.
    let mut web = Replies::of(vec![
        redirect("https://logs.blob.core.windows.net/log"),
        ok("{}"),
    ]);
    assert!(unavailable(&read_with(
        &mut web,
        ["issue", "owner/repo", "1"],
        None
    )));
    assert_eq!(web.seen.len(), 1);
    let again = "https://logs.blob.core.windows.net/again";
    let mut web = Replies::of(vec![redirect(again), redirect(again), ok("late")]);
    assert!(unavailable(&read_with(
        &mut web,
        ["job-log", "owner/repo", "1"],
        None
    )));
    assert_eq!(web.seen.len(), 2);
}

#[test]
fn gives_one_static_line_for_every_failure() {
    let status = |status| {
        Ok(WebReply {
            status,
            body: b"SECRET /private".to_vec(),
            ..WebReply::default()
        })
    };
    for reply in [
        Err(()),
        status(404),
        status(403),
        status(301),
        status(500),
        ok("not json"),
        Ok(WebReply {
            status: 200,
            body: vec![b' '; MAX_BYTES + 1],
            ..WebReply::default()
        }),
    ] {
        let mut web = Replies::of(vec![reply]);
        let outcome = read_with(&mut web, ["issue", "owner/repo", "1"], None);
        assert!(unavailable(&outcome));
        assert!(!outcome.run.io.all().contains("SECRET"));
    }
}

#[test]
fn never_prints_a_reply_that_carries_the_token() {
    for (kind, body) in [
        ("job-log", format!("echo {SECRET}")),
        ("issue", format!(r#"{{"body":"{SECRET}"}}"#)),
    ] {
        let mut web = Replies::of(vec![ok(&body)]);
        let outcome = read_with(&mut web, [kind, "owner/repo", "1"], Some("repo-code"));
        assert!(unavailable(&outcome), "{kind}");
        assert!(!outcome.run.io.all().contains(SECRET));
    }
}
