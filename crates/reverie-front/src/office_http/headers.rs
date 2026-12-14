use super::Problem;
use hyper::{HeaderMap, header, http::uri::Authority};
use std::net::{IpAddr, SocketAddr};

pub(super) struct Site {
    address: SocketAddr,
    tls: bool,
}

impl Site {
    pub(super) fn new(address: SocketAddr, tls: bool) -> Self {
        Self { address, tls }
    }

    pub(super) fn scheme(&self) -> &'static str {
        if self.tls { "https" } else { "http" }
    }

    pub(super) fn admit<'a>(&self, headers: &'a HeaderMap) -> Result<BrowserHeaders<'a>, Problem> {
        let host = single(headers, "host")?
            .and_then(|host| host.parse::<Authority>().ok())
            .filter(|host| self.local_host(host))
            .ok_or(Problem::new(421, "Use the Office listener address"))?;
        let origin = single(headers, "origin")?;
        let same_origin = origin.is_some_and(|origin| self.same_origin(origin, &host));
        let fetch_site = single(headers, "sec-fetch-site")?;
        if origin.is_some() && !same_origin || fetch_site == Some("cross-site") {
            return Err(Problem::ORIGIN);
        }
        if headers.keys().any(mixed_identity) || headers.contains_key(header::UPGRADE) {
            return Err(Problem::new(403, "Use your human login"));
        }
        let cookie = single(headers, "cookie")?.unwrap_or_default();
        Ok(BrowserHeaders {
            token: cookie_value(cookie, "reverie_owner")?,
            device: cookie_value(cookie, "reverie_owner_device")?,
            same_origin,
        })
    }

    fn local_host(&self, authority: &Authority) -> bool {
        let host = authority.host();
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
        scheme.eq_ignore_ascii_case(self.scheme())
            && origin.parse::<Authority>().is_ok_and(|origin| {
                self.local_host(&origin)
                    && origin.host().eq_ignore_ascii_case(host.host())
                    && self.port(&origin) == self.port(host)
            })
    }

    pub(super) fn session_cookie(&self, token: &str, ttl: u64) -> String {
        self.cookie("reverie_owner", token, "/", ttl)
    }

    pub(super) fn device_cookie(&self, token: &str, ttl: u64) -> String {
        self.cookie("reverie_owner_device", token, "/api/owner", ttl)
    }

    fn cookie(&self, name: &str, token: &str, path: &str, ttl: u64) -> String {
        let secure = if self.tls { "; Secure" } else { "" };
        format!("{name}={token}; Max-Age={ttl}; Path={path}; HttpOnly; SameSite=Strict{secure}")
    }
}

pub(super) struct BrowserHeaders<'a> {
    pub(super) token: Option<&'a str>,
    pub(super) device: Option<&'a str>,
    pub(super) same_origin: bool,
}

fn single<'a>(headers: &'a HeaderMap, name: &'static str) -> Result<Option<&'a str>, Problem> {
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

fn mixed_identity(name: &header::HeaderName) -> bool {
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
