use super::Problem;
use hyper::{HeaderMap, Method, header, http::uri::Authority};
use std::net::{IpAddr, SocketAddr};

pub(super) struct Site {
    address: SocketAddr,
    tls: bool,
    /// Set when the paired front answers the console's own listener: the hosts the console
    /// accepts, not only this listener's address.
    paired: Option<HostPolicy>,
}

/// The console's anti-rebinding host rule (`network-auth-policy.ts`): `localhost`, any IP
/// literal, the bound name, the container gateway aliases, the trusted tunnel suffixes and
/// `REVERIE_ALLOWED_HOSTS`. A name is compared without its port, as the console compares it.
pub(super) struct HostPolicy {
    bind_host: String,
    allowed: Vec<String>,
}

const TRUSTED_SUFFIXES: [&str; 3] = [".ts.net", ".trycloudflare.com", ".cfargotunnel.com"];
const GATEWAY_ALIASES: [&str; 2] = ["host.docker.internal", "host.containers.internal"];

impl HostPolicy {
    pub(super) fn new(bind_host: &str, allowed: &str) -> Self {
        Self {
            bind_host: bind_host.trim_matches(['[', ']']).to_ascii_lowercase(),
            allowed: allowed
                .split(',')
                .map(|entry| entry.trim().to_ascii_lowercase())
                .filter(|entry| !entry.is_empty())
                .collect(),
        }
    }

    pub(super) fn from_environment(bind_host: &str) -> Self {
        let allowed = std::env::var("REVERIE_ALLOWED_HOSTS").unwrap_or_default();
        Self::new(bind_host, &allowed)
    }

    pub(super) fn matches(&self, host: &str) -> bool {
        let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
        host == "localhost"
            || host.parse::<IpAddr>().is_ok()
            || host == self.bind_host
            || GATEWAY_ALIASES.contains(&host.as_str())
            || TRUSTED_SUFFIXES
                .iter()
                .any(|suffix| host == suffix[1..] || host.ends_with(suffix))
            || self
                .allowed
                .iter()
                .any(|entry| match entry.strip_prefix('.') {
                    Some(name) => host == name || host.ends_with(entry.as_str()),
                    None => host == *entry,
                })
    }
}

impl Site {
    pub(super) fn new(address: SocketAddr, tls: bool) -> Self {
        Self {
            address,
            tls,
            paired: None,
        }
    }

    pub(super) fn paired(address: SocketAddr, tls: bool, policy: HostPolicy) -> Self {
        Self {
            address,
            tls,
            paired: Some(policy),
        }
    }

    pub(super) fn scheme(&self) -> &'static str {
        if self.tls { "https" } else { "http" }
    }

    pub(super) fn admit<'a>(&self, headers: &'a HeaderMap) -> Result<BrowserHeaders<'a>, Problem> {
        let same_origin = self.own_site(headers)?;
        if headers.keys().any(mixed_identity) || headers.contains_key(header::UPGRADE) {
            return Err(Problem::new(403, "Use your human login"));
        }
        browser_cookies(headers, same_origin)
    }

    /// The browser credentials of a request to an allowed host that no other site sent. Any
    /// agent, worker or service header is left for the caller to judge.
    pub(super) fn observe<'a>(
        &self,
        headers: &'a HeaderMap,
    ) -> Result<BrowserHeaders<'a>, Problem> {
        let same_origin = self.own_site(headers)?;
        browser_cookies(headers, same_origin)
    }

    /// An allowed host, and no other site as the sender. True when an allowed `Origin` came.
    fn own_site(&self, headers: &HeaderMap) -> Result<bool, Problem> {
        let host = self.checked_host(headers)?;
        let origin = single(headers, "origin")?;
        let same_origin = origin.is_some_and(|origin| self.same_origin(origin, &host));
        let fetch_site = single(headers, "sec-fetch-site")?;
        if origin.is_some() && !same_origin || fetch_site == Some("cross-site") {
            return Err(Problem::ORIGIN);
        }
        Ok(same_origin)
    }

    pub(super) fn hook_credential<'a>(
        &self,
        headers: &'a HeaderMap,
    ) -> Result<HookHeaders<'a>, Problem> {
        const SECRET: &str = "x-reverie-hook-secret";
        const GENERATION: &str = "x-reverie-hook-generation";
        self.checked_host(headers)?;
        if headers.contains_key(header::COOKIE)
            || headers.contains_key(header::ORIGIN)
            || headers.contains_key(header::UPGRADE)
            || headers.keys().any(|name| {
                name.as_str().starts_with("sec-fetch-")
                    || (mixed_identity(name) && !matches!(name.as_str(), SECRET | GENERATION))
            })
        {
            return Err(Problem::new(403, "Use the provider hook credential"));
        }
        let missing = Problem::new(401, "Provider hook credential required");
        let secret = single(headers, SECRET)?
            .filter(|secret| (1..=4096).contains(&secret.len()))
            .ok_or(missing)?;
        let generation = single(headers, GENERATION)?
            .filter(|generation| (1..=256).contains(&generation.len()))
            .ok_or(missing)?;
        Ok(HookHeaders { secret, generation })
    }

    fn checked_host(&self, headers: &HeaderMap) -> Result<Authority, Problem> {
        single(headers, "host")?
            .and_then(|host| host.parse::<Authority>().ok())
            .filter(|host| self.local_host(host))
            .ok_or(Problem::new(421, "Use the Office listener address"))
    }

    fn local_host(&self, authority: &Authority) -> bool {
        let host = authority.host();
        if let Some(policy) = &self.paired {
            return policy.matches(host) && !authority.as_str().contains('@');
        }
        let address = host.trim_matches(['[', ']']).parse::<IpAddr>();
        self.port(authority) == self.address.port()
            && (host.eq_ignore_ascii_case("localhost") || address == Ok(self.address.ip()))
            && !authority.as_str().contains('@')
    }

    fn port(&self, host: &Authority) -> u16 {
        host.port_u16().unwrap_or(if self.tls { 443 } else { 80 })
    }

    fn same_origin(&self, origin: &str, host: &Authority) -> bool {
        let Some((scheme, origin)) = origin.split_once("://") else {
            return false;
        };
        if let Some(policy) = &self.paired {
            // The console accepts any allowed origin name; a proxy in front of it (a tunnel)
            // may present another scheme or port than this listener.
            return matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
                && origin.parse::<Authority>().is_ok_and(|origin| {
                    policy.matches(origin.host()) && !origin.as_str().contains('@')
                });
        }
        scheme.eq_ignore_ascii_case(self.scheme())
            && origin.parse::<Authority>().is_ok_and(|origin| {
                self.local_host(&origin)
                    && origin.host().eq_ignore_ascii_case(host.host())
                    && self.port(&origin) == self.port(host)
            })
    }

    /// How this request's account cookies are scoped. The paired site may sit behind an HTTPS
    /// tunnel while this listener speaks plain HTTP, so it marks a cookie `Secure` as the
    /// console did: always, except for a loopback `Host`, where browsers accept one over HTTP.
    pub(super) fn cookies(&self, headers: &HeaderMap) -> Cookies {
        let loopback = || {
            single(headers, "host")
                .ok()
                .flatten()
                .and_then(|host| host.parse::<Authority>().ok())
                .is_some_and(|host| loopback_name(host.host()))
        };
        Cookies {
            secure: self.tls || (self.paired.is_some() && !loopback()),
        }
    }

    /// What the console observed of a request before its own policy and handlers ran.
    pub(super) fn console_facts<'a>(
        &self,
        method: &Method,
        headers: &'a HeaderMap,
    ) -> Result<ConsoleFacts<'a>, Problem> {
        let host = self.checked_host(headers)?;
        let origin = single(headers, "origin")?.filter(|origin| !origin.is_empty());
        let safe = matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
        // The console's host guard: a state change may name only an origin the site allows.
        if !safe && origin.is_some_and(|origin| !self.same_origin(origin, &host)) {
            return Err(Problem::ORIGIN);
        }
        let same_origin = origin.is_some_and(|origin| names_host(origin, &host));
        let fetched_cross_site = single(headers, "sec-fetch-site")? == Some("cross-site");
        let cross_site = fetched_cross_site || (origin.is_some() && !same_origin);
        let cookie = single(headers, "cookie")?.unwrap_or_default();
        let websocket = single(headers, "upgrade")?
            .is_some_and(|protocol| protocol.eq_ignore_ascii_case("websocket"));
        Ok(ConsoleFacts {
            token: cookie_value(cookie, "reverie_owner")?,
            device: cookie_value(cookie, "reverie_owner_device")?,
            same_origin,
            cross_site,
            fetched_cross_site,
            authorization: headers.contains_key(header::AUTHORIZATION),
            parent: headers.contains_key("x-reverie-parent-session"),
            service: headers.contains_key("x-reverie-service-token"),
            worker: headers.contains_key("x-reverie-worker-identity"),
            upgrade: headers.contains_key(header::UPGRADE),
            websocket,
        })
    }
}

/// The request facts the console's policy hook and account handlers decided on.
pub(super) struct ConsoleFacts<'a> {
    pub(super) token: Option<&'a str>,
    pub(super) device: Option<&'a str>,
    /// The `Origin` names the `Host` the request was sent to, port included.
    pub(super) same_origin: bool,
    /// Another origin sent the request, or its browser reports a cross-site fetch.
    pub(super) cross_site: bool,
    /// The browser itself reports a cross-site fetch.
    pub(super) fetched_cross_site: bool,
    pub(super) authorization: bool,
    pub(super) parent: bool,
    pub(super) service: bool,
    pub(super) worker: bool,
    pub(super) upgrade: bool,
    pub(super) websocket: bool,
}

/// Whether account cookies carry `Secure`.
#[derive(Clone, Copy)]
pub(super) struct Cookies {
    secure: bool,
}

impl Cookies {
    pub(super) fn session(self, token: &str, ttl: u64) -> String {
        self.cookie("reverie_owner", token, "/", ttl)
    }

    pub(super) fn device(self, token: &str, ttl: u64) -> String {
        self.cookie("reverie_owner_device", token, "/api/owner", ttl)
    }

    fn cookie(self, name: &str, token: &str, path: &str, ttl: u64) -> String {
        let secure = if self.secure { "; Secure" } else { "" };
        format!("{name}={token}; Max-Age={ttl}; Path={path}; HttpOnly; SameSite=Strict{secure}")
    }
}

/// A `Host` naming this machine's loopback, as the console's cookie rule reads it.
fn loopback_name(host: &str) -> bool {
    let name = host.trim_matches(['[', ']']).to_ascii_lowercase();
    name == "localhost" || name == "::1" || name.starts_with("127.")
}

/// The console's same-origin rule: the `Origin` host and port equal the `Host` header's, with
/// the origin scheme's default port standing for an absent one. A same-site page on another
/// port or name is a different origin.
fn names_host(origin: &str, host: &Authority) -> bool {
    let Some((scheme, origin)) = origin.split_once("://") else {
        return false;
    };
    let default = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return false,
    };
    origin.parse::<Authority>().is_ok_and(|origin| {
        !origin.as_str().contains('@')
            && origin.host().eq_ignore_ascii_case(host.host())
            && origin.port_u16().unwrap_or(default) == host.port_u16().unwrap_or(default)
    })
}

pub(super) struct HookHeaders<'a> {
    pub(super) secret: &'a str,
    pub(super) generation: &'a str,
}

pub(super) struct BrowserHeaders<'a> {
    pub(super) token: Option<&'a str>,
    pub(super) device: Option<&'a str>,
    pub(super) same_origin: bool,
}

fn browser_cookies(headers: &HeaderMap, same_origin: bool) -> Result<BrowserHeaders<'_>, Problem> {
    let cookie = single(headers, "cookie")?.unwrap_or_default();
    Ok(BrowserHeaders {
        token: cookie_value(cookie, "reverie_owner")?,
        device: cookie_value(cookie, "reverie_owner_device")?,
        same_origin,
    })
}

pub(super) fn single<'a>(
    headers: &'a HeaderMap,
    name: &'static str,
) -> Result<Option<&'a str>, Problem> {
    let mut values = headers.get_all(name).iter();
    let value = values
        .next()
        .map(|value| value.to_str())
        .transpose()
        .map_err(|_| Problem::new(400, "Invalid Office request header"))?;
    if values.next().is_some() {
        return Err(Problem::new(400, "Repeated Office request header"));
    }
    Ok(value)
}

pub(super) fn mixed_identity(name: &header::HeaderName) -> bool {
    matches!(
        name.as_str(),
        "authorization"
            | "x-reverie-service-token"
            | "x-reverie-parent-session"
            | "x-reverie-worker-identity"
            | "x-reverie-hook-secret"
            | "x-reverie-hook-generation"
    ) || ["x-reverie-goal-", "x-reverie-recovery-"]
        .iter()
        .any(|prefix| name.as_str().starts_with(prefix))
}

fn cookie_value<'a>(cookies: &'a str, name: &str) -> Result<Option<&'a str>, Problem> {
    let mut matches = cookies
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .filter_map(|(key, value)| (key == name).then_some(value));
    let cookie = matches.next();
    if matches.next().is_some() {
        return Err(Problem::new(400, "Repeated Office cookie"));
    }
    Ok(cookie)
}

pub(super) fn path_component(raw: &str, max_bytes: usize) -> Option<String> {
    if raw.len() > max_bytes {
        return None;
    }
    let mut bytes = raw.bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            u8::try_from(high * 16 + low).ok()?
        } else {
            byte
        };
        decoded.push(byte);
    }
    String::from_utf8(decoded).ok()
}

pub(super) fn form_arguments(
    raw: Option<&str>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    use serde_json::{Map, Value, map::Entry};
    let mut query = Map::new();
    for pair in raw
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
    {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = form_component(key)?;
        let value = Value::String(form_component(value)?);
        match query.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
            Entry::Occupied(mut entry) => {
                let slot = entry.get_mut();
                if let Value::Array(repeated) = slot {
                    repeated.push(value);
                } else {
                    let first = std::mem::replace(slot, Value::Null);
                    *slot = Value::Array(vec![first, value]);
                }
            }
        }
    }
    Some(query)
}

fn form_component(raw: &str) -> Option<String> {
    path_component(&raw.replace('+', " "), raw.len())
}

/// A query value as the console reads a count or a time: a finite number that is not negative.
pub(super) fn query_number(value: Option<&serde_json::Value>) -> Option<f64> {
    let text = value?.as_str()?;
    if text.is_empty() {
        return None;
    }
    let text = text.trim();
    let value: f64 = if text.is_empty() {
        0.
    } else {
        text.parse().ok()?
    };
    (value.is_finite() && value >= 0.).then_some(value)
}

/// The console's own-origin rule for a cookie: the `Origin` names the very host and port of the
/// `Host` header, with the origin's scheme deciding the default port on both sides.
pub(super) fn origin_is_host(headers: &HeaderMap) -> bool {
    let (Ok(Some(origin)), Ok(Some(host))) = (single(headers, "origin"), single(headers, "host"))
    else {
        return false;
    };
    let Some((scheme, origin)) = origin.split_once("://") else {
        return false;
    };
    let default = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return false,
    };
    let (Ok(origin), Ok(host)) = (origin.parse::<Authority>(), host.parse::<Authority>()) else {
        return false;
    };
    origin.host().eq_ignore_ascii_case(host.host())
        && origin.port_u16().unwrap_or(default) == host.port_u16().unwrap_or(default)
        && !origin.as_str().contains('@')
        && !host.as_str().contains('@')
}
