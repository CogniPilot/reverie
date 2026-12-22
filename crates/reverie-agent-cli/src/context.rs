//! Who is calling: a laptop with its own credential, or a session of the console image.
use std::{collections::BTreeMap, ffi::OsString, fs, path::PathBuf};

/// The variables a command may read. A laptop's entry passes only the worker API context, so a
/// command sees there what the Node client saw.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    values: BTreeMap<OsString, OsString>,
}

impl Environment {
    pub fn new(values: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            values: values.into_iter().collect(),
        }
    }

    /// The value, when it is set and is text.
    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.values.get(&OsString::from(key))?.to_str()
    }

    /// A set, non-empty value.
    pub(crate) fn filled(&self, key: &str) -> Option<&str> {
        self.get(key).filter(|value| !value.is_empty())
    }

    pub(crate) fn has(&self, key: &str) -> bool {
        self.values.contains_key(&OsString::from(key))
    }

    /// The home directory as Node's `os.homedir()` gives it.
    pub(crate) fn home(&self) -> Option<String> {
        if let Some(home) = self.filled("HOME") {
            return Some(home.to_owned());
        }
        nix::unistd::User::from_uid(nix::unistd::getuid())
            .ok()
            .flatten()
            .and_then(|user| user.dir.into_os_string().into_string().ok())
    }
}

/// A password sign-in of the console image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Password {
    pub(crate) username: String,
    pub(crate) password: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Context {
    /// `REVERIE_API_URL`.
    pub(crate) api_url: String,
    /// `REVERIE_SESSION_ID`.
    pub(crate) self_id: String,
    pub(crate) auth: Option<Password>,
    /// A laptop's own callback credential. Never a person's password or a grant.
    pub(crate) worker_identity: Option<String>,
}

/// Why no command runs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Not inside a session; exit 4.
    Guard(&'static str),
    /// A selected laptop credential that cannot be used; exit 1.
    Credential,
}

const MANAGED_SESSION_REFUSAL: &str =
    "Not inside a Reverie-managed session (REVERIE_MUX is not 1); refusing to act.";
const IDENTITY_FILE: &str = "REVERIE_WORKER_IDENTITY_FILE";

/// A lowercase canonical session id, the only form a laptop credential is bound to.
pub(crate) fn canonical_uuid(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// Resolve the caller from the environment, in the order every client of the API uses.
pub(crate) fn resolve(
    env: &Environment,
    identity: impl FnOnce() -> Option<String>,
    env_file: impl FnOnce() -> BTreeMap<String, String>,
) -> Result<Context, Refusal> {
    let mux = env.get("REVERIE_MUX") == Some("1");
    if !mux && !env.has(IDENTITY_FILE) {
        return Err(Refusal::Guard(MANAGED_SESSION_REFUSAL));
    }
    let api_url = env
        .get("REVERIE_API_URL")
        .map(str::trim)
        .unwrap_or_default();
    if api_url.is_empty() {
        return Err(Refusal::Guard(
            "REVERIE_API_URL is not set; refusing to guess a server.",
        ));
    }
    let self_id = env
        .get("REVERIE_SESSION_ID")
        .map(str::trim)
        .unwrap_or_default();
    if self_id.is_empty() {
        return Err(Refusal::Guard(
            "REVERIE_SESSION_ID is not set; cannot tell which session is me.",
        ));
    }
    let context = |auth, worker_identity| Context {
        api_url: api_url.to_owned(),
        self_id: self_id.to_owned(),
        auth,
        worker_identity,
    };
    if env.has(IDENTITY_FILE) {
        // A selected credential that cannot be trusted never falls back to a password.
        let token = Some(self_id)
            .filter(|id| canonical_uuid(id) && env.filled(IDENTITY_FILE).is_some())
            .and_then(|_| identity())
            .ok_or(Refusal::Credential)?;
        return Ok(context(None, Some(token)));
    }
    let file = env_file();
    let pick = |key: &str| {
        env.filled(key)
            .map(str::to_owned)
            .or_else(|| file.get(key).filter(|value| !value.is_empty()).cloned())
    };
    let auth = pick("REVERIE_PASSWORD").map(|password| Password {
        username: pick("REVERIE_USERNAME").unwrap_or_else(|| "admin".into()),
        password,
    });
    Ok(context(auth, None))
}

/// Parse a `KEY=value` file: blank lines and `#` comments skipped, `export ` tolerated, one layer
/// of matching quotes removed, anything that is not an assignment ignored.
pub(crate) fn parse_env_file(text: &str) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = match line.strip_prefix("export") {
            Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
            _ => line,
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let named = key.bytes().enumerate().all(|(index, byte)| {
            byte == b'_' || byte.is_ascii_alphabetic() || (index > 0 && byte.is_ascii_digit())
        });
        if key.is_empty() || !named {
            continue;
        }
        let mut value = value.trim();
        for quote in ['"', '\''] {
            if value.len() >= 2 && value.starts_with(quote) && value.ends_with(quote) {
                value = &value[1..value.len() - 1];
                break;
            }
        }
        result.insert(key.to_owned(), value.to_owned());
    }
    result
}

/// The data directory's `.env`. Absent or unreadable means nothing.
pub(crate) fn data_env_file(env: &Environment) -> BTreeMap<String, String> {
    let directory = match env.filled("REVERIE_DATA_DIR") {
        Some(directory) => PathBuf::from(directory),
        None => {
            let Some(home) = env.home() else {
                return BTreeMap::new();
            };
            let instance: String = env
                .filled("REVERIE_INSTANCE")
                .unwrap_or_default()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .take(32)
                .collect();
            let suffix = if env.filled("REVERIE_INSTANCE").is_some() {
                format!("-{instance}")
            } else {
                String::new()
            };
            PathBuf::from(home).join(format!(".reverie{suffix}"))
        }
    };
    fs::read_to_string(directory.join(".env"))
        .map(|text| parse_env_file(&text))
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn environment(pairs: &[(&str, &str)]) -> Environment {
        Environment::new(
            pairs
                .iter()
                .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        )
    }

    const SID: &str = "11111111-1111-4111-8111-111111111111";

    fn resolved(pairs: &[(&str, &str)], token: Option<&str>) -> Result<Context, Refusal> {
        resolve(
            &environment(pairs),
            || token.map(str::to_owned),
            || parse_env_file("REVERIE_USERNAME=filed\nexport REVERIE_PASSWORD='from file'\n"),
        )
    }

    #[test]
    fn refuses_outside_a_session_before_guessing_anything() {
        assert_eq!(
            resolved(
                &[("REVERIE_API_URL", "http://x"), ("REVERIE_SESSION_ID", SID)],
                None
            ),
            Err(Refusal::Guard(MANAGED_SESSION_REFUSAL))
        );
        assert_eq!(
            resolved(&[("REVERIE_MUX", "1"), ("REVERIE_SESSION_ID", SID)], None),
            Err(Refusal::Guard(
                "REVERIE_API_URL is not set; refusing to guess a server."
            ))
        );
        assert_eq!(
            resolved(
                &[("REVERIE_MUX", "1"), ("REVERIE_API_URL", " http://x ")],
                None
            ),
            Err(Refusal::Guard(
                "REVERIE_SESSION_ID is not set; cannot tell which session is me."
            ))
        );
    }

    #[test]
    fn a_laptop_credential_is_sent_alone_and_never_replaced_by_a_password() {
        let laptop = [
            ("REVERIE_API_URL", "http://office:3000"),
            ("REVERIE_SESSION_ID", SID),
            (
                "REVERIE_WORKER_IDENTITY_FILE",
                "/home/agent/.reverie/identity",
            ),
            ("REVERIE_PASSWORD", "human"),
            ("REVERIE_MUX", "1"),
        ];
        let context = resolved(&laptop, Some("binding.signature")).unwrap();
        assert_eq!(
            context.worker_identity.as_deref(),
            Some("binding.signature")
        );
        assert_eq!(context.auth, None);
        assert_eq!(resolved(&laptop, None), Err(Refusal::Credential));
        let mut short = laptop;
        short[1].1 = "1111";
        assert_eq!(
            resolved(&short, Some("binding.signature")),
            Err(Refusal::Credential)
        );
        let mut empty = laptop;
        empty[2].1 = "";
        assert_eq!(
            resolved(&empty, Some("binding.signature")),
            Err(Refusal::Credential)
        );
    }

    #[test]
    fn a_console_session_reads_each_field_from_the_environment_then_the_file() {
        let base = [
            ("REVERIE_MUX", "1"),
            ("REVERIE_API_URL", "https://127.0.0.1:3000"),
            ("REVERIE_SESSION_ID", "session"),
        ];
        let context = resolved(&base, None).unwrap();
        assert_eq!(
            context.auth,
            Some(Password {
                username: "filed".into(),
                password: "from file".into()
            })
        );
        let mut own = base.to_vec();
        own.push(("REVERIE_PASSWORD", "mine"));
        own.push(("REVERIE_USERNAME", "me"));
        assert_eq!(
            resolved(&own, None).unwrap().auth,
            Some(Password {
                username: "me".into(),
                password: "mine".into()
            })
        );
        let open = resolve(&environment(&base), || None, BTreeMap::new).unwrap();
        assert_eq!(open.auth, None);
    }

    #[test]
    fn reads_a_hand_written_env_file() {
        let parsed = parse_env_file(
            "# comment\n\nexport A=1\nB = spaced\n C=\"quoted value\"\nD='single'\nE=\"open\n1X=no\nnot an assignment\nF=\n",
        );
        let expect = [
            ("A", "1"),
            ("C", "quoted value"),
            ("D", "single"),
            ("E", "\"open"),
            ("F", ""),
        ];
        assert_eq!(
            parsed,
            expect
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect()
        );
    }
}
