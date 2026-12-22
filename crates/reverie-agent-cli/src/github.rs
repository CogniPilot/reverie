//! `reverie agent github`: a read-only GitHub client. It never falls back to the user's `gh`, git
//! credentials or environment.
use crate::{
    credentials::{fetch_granted, granted_material},
    json::{Value, compact, object, parse, string},
    ui::{Deps, exit},
};
use zeroize::Zeroizing;

/// The most one read returns.
pub(crate) const MAX_BYTES: usize = 4 * 1024 * 1024;
const UNAVAILABLE: &str = "GitHub read unavailable. Check the repository, issue or job number, grant, network and 4 MiB limit.";
const LOG_HOSTS: [&str; 3] = [
    ".blob.core.windows.net",
    ".actions.githubusercontent.com",
    ".githubusercontent.com",
];

/// One reply from the web. The body is whole, or the read failed.
#[derive(Debug, Default)]
pub(crate) struct WebReply {
    pub(crate) status: u16,
    pub(crate) location: Option<String>,
    pub(crate) link: Option<String>,
    pub(crate) body: Vec<u8>,
}

/// A GET that follows no redirect. `Err` is any failure, a body over the limit included.
pub(crate) trait Web {
    fn get(
        &mut self,
        url: &str,
        headers: &[(&'static str, Zeroizing<String>)],
    ) -> Result<WebReply, ()>;
}

struct Failed;

/// `^[A-Za-z0-9][A-Za-z0-9-]{0,38}/[A-Za-z0-9_.-]{1,100}$`, and never a dot segment.
fn valid_repository(repository: &str) -> bool {
    let Some((owner, name)) = repository.split_once('/') else {
        return false;
    };
    let owner_bytes = owner.as_bytes();
    (1..=39).contains(&owner_bytes.len())
        && owner_bytes[0].is_ascii_alphanumeric()
        && owner_bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        && (1..=100).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        && name != "."
        && name != ".."
}

/// `^[1-9]\d{0,17}$`
fn valid_number(number: &str) -> bool {
    let bytes = number.as_bytes();
    (1..=18).contains(&bytes.len()) && bytes[0] != b'0' && bytes.iter().all(u8::is_ascii_digit)
}

fn resource(kind: &str, number: &str) -> Option<String> {
    match kind {
        "issue" => Some(format!("issues/{number}")),
        "comments" => Some(format!("issues/{number}/comments?per_page=100")),
        "job-log" => Some(format!("actions/jobs/{number}/logs")),
        _ => None,
    }
}

/// A log is served from storage that takes no credential: HTTPS, a known host, the default port.
fn log_location(location: Option<&str>) -> Option<&str> {
    let location = location?;
    let uri: http::Uri = location.parse().ok()?;
    let authority = uri.authority()?;
    let host = authority.host().to_ascii_lowercase();
    (uri.scheme_str() == Some("https")
        && !authority.as_str().contains('@')
        && authority.port().is_none()
        && LOG_HOSTS.iter().any(|suffix| host.ends_with(suffix)))
    .then_some(location)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

struct Query<'a> {
    kind: &'a str,
    repository: &'a str,
    number: &'a str,
    grant: Option<&'a str>,
}

fn token(deps: &mut Deps<'_>, query: &Query<'_>) -> Result<Option<Zeroizing<Vec<u8>>>, Failed> {
    let Some(grant) = query.grant.filter(|grant| !grant.is_empty()) else {
        return Ok(None);
    };
    let list = fetch_granted(deps, None).map_err(|_| Failed)?;
    let selected = list
        .credentials
        .iter()
        .find(|credential| {
            credential.name == grant
                && credential
                    .repositories
                    .iter()
                    .any(|repository| repository == query.repository)
        })
        .ok_or(Failed)?;
    granted_material(deps, &list, selected)
        .map(Some)
        .map_err(|_| Failed)
}

fn read(deps: &mut Deps<'_>, web: &mut dyn Web, query: &Query<'_>) -> Result<String, Failed> {
    if !valid_repository(query.repository) || !valid_number(query.number) {
        return Err(Failed);
    }
    let path = resource(query.kind, query.number).ok_or(Failed)?;
    let token = token(deps, query)?;
    let mut headers = vec![
        (
            "Accept",
            Zeroizing::new("application/vnd.github+json".to_owned()),
        ),
        ("User-Agent", Zeroizing::new("reverie-agent".to_owned())),
    ];
    if let Some(token) = &token {
        let bearer = format!("Bearer {}", String::from_utf8_lossy(token));
        headers.push(("Authorization", Zeroizing::new(bearer)));
    }
    let url = format!("https://api.github.com/repos/{}/{path}", query.repository);
    let mut response = web.get(&url, &headers).map_err(|_| Failed)?;
    if query.kind == "job-log" && response.status == 302 {
        // The log's own address is fetched without the token and without a further redirect.
        let link = log_location(response.location.as_deref()).ok_or(Failed)?;
        response = web.get(link, &[]).map_err(|_| Failed)?;
    }
    if !(200..300).contains(&response.status) || response.body.len() > MAX_BYTES {
        return Err(Failed);
    }
    let leaked = |bytes: &[u8]| token.as_ref().is_some_and(|token| contains(bytes, token));
    if leaked(&response.body) {
        return Err(Failed);
    }
    let text = String::from_utf8_lossy(&response.body);
    let data = if query.kind == "job-log" {
        string(&text)
    } else {
        parse(&text).ok_or(Failed)?
    };
    let more = response
        .link
        .is_some_and(|link| link.contains("rel=\"next\""));
    let output = compact(&object([
        ("repo", string(query.repository)),
        ("kind", string(query.kind)),
        ("number", string(query.number)),
        ("data", data),
        ("more", Value::Bool(more)),
    ]));
    if leaked(output.as_bytes()) {
        return Err(Failed);
    }
    Ok(output)
}

/// `reverie agent github <kind> <repo> <number> [--credential <name>]`
pub(crate) fn github(
    deps: &mut Deps<'_>,
    web: &mut dyn Web,
    [kind, repository, number]: [&str; 3],
    grant: Option<&str>,
) -> u8 {
    let query = Query {
        kind,
        repository,
        number,
        grant,
    };
    match read(deps, web, &query) {
        Ok(output) => {
            deps.io.out(&output);
            exit::OK
        }
        Err(Failed) => {
            deps.io.err(UNAVAILABLE);
            exit::REFUSED
        }
    }
}

#[cfg(test)]
mod tests;
