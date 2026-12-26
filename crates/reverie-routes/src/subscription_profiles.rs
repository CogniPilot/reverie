//! Shared subscription profile reader for HTTP, plan allocation and session launch.
//! The HTTP path adds the mode lists supplied by the CLI registry. Reading
//! profiles only inspects credential metadata.
use crate::node_path::{join, resolve};
use reverie_contracts::plan_move_status::AccountSelection;
use reverie_contracts::subscription_profiles_v1::{
    self as v1, Environment, FILE_NAME, JsString, MAX_FILE_BYTES, Modes, PlanAccount,
    PlanSelection, Platform, Profile, Provider, Refusal, Request, Response,
};
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::{collections::HashSet, env, fs};

mod binding;
pub use binding::read_plan_bindings;

#[cfg(target_os = "linux")]
mod mutation;
#[cfg(target_os = "linux")]
pub use mutation::{apply_profile_change, change_profile, rename_installed_profile};

const ACCOUNT_DIRS: [(Provider, &str); 2] = [
    (Provider::Anthropic, ".claude-accounts"),
    (Provider::Openai, ".codex-accounts"),
];

/// Where a read leaves the route.
#[derive(Debug, Eq, PartialEq)]
pub enum Read {
    /// The answer needs no modes: an invalid file, or no profiles (TS maps none).
    Done(Response),
    /// Profiles were read; their providers' modes are observed next.
    NeedModes(Pending),
}

#[derive(Debug, Eq, PartialEq)]
pub struct Pending {
    profiles: Vec<Profile>,
}

impl Pending {
    /// The distinct providers of the read profiles, in first-appearance order.
    pub fn providers(&self) -> Vec<Provider> {
        let mut providers = Vec::new();
        for profile in &self.profiles {
            if !providers.contains(&profile.provider) {
                providers.push(profile.provider);
            }
        }
        providers
    }
}

/// Only Node `path.posix` semantics are implemented; a win32 front gets a refusal, never different paths.
pub fn read(request: &Request) -> Result<Read, Refusal> {
    let Some(loaded) = load_profiles(request)? else {
        return Ok(Read::Done(v1::invalid_file()));
    };
    let profiles = loaded.profiles;
    if profiles.is_empty() {
        return v1::profiles_response(&profiles, &Modes::default()).map(Read::Done);
    }
    Ok(Read::NeedModes(Pending { profiles }))
}

/// Internal callers use the same reader without requesting CLI modes.
pub fn read_catalogue(json: &[u8]) -> Result<Response, Refusal> {
    let request = v1::decode_request(json)?;
    match load_profiles(&request)? {
        Some(loaded) => v1::catalogue_response(&loaded.profiles),
        None => Ok(v1::invalid_file()),
    }
}

/// Build plan allocations from the same catalogue and the account directory aliases.
pub fn read_plan_catalogue(json: &[u8]) -> Result<Response, Refusal> {
    let input = v1::decode_plan_request(json)?;
    let Some(accounts) = observe_plan_accounts(&input.request, &input.accounts_home)? else {
        return Ok(v1::invalid_file());
    };
    let bindings = observe_plan_bindings(&input.request, &accounts, &input.sessions);
    v1::plan_catalogue_response(&accounts, &bindings)
}

/// Observe the same profile and alias inventory without JSON IPC.
pub fn observe_plan_accounts(
    request: &Request,
    accounts_home: &str,
) -> Result<Option<Vec<PlanAccount>>, Refusal> {
    Ok(load_profiles(request)?.map(|loaded| plan_accounts(request, accounts_home, loaded)))
}

pub fn observe_plan_bindings(
    request: &Request,
    accounts: &[PlanAccount],
    sessions: &[PlanSelection],
) -> Vec<Option<usize>> {
    let host = Host { cwd: &request.cwd };
    binding::bindings(&host, accounts.iter(), sessions)
}

pub fn installed_plan_request(root: &Path) -> Option<Request> {
    let optional = |name| {
        env::var_os(name)
            .map(|value| value.into_string())
            .transpose()
            .ok()
    };
    Some(Request {
        env: Environment {
            claude_config_dir: optional("CLAUDE_CONFIG_DIR")?,
            codex_home: optional("CODEX_HOME")?,
            xdg_data_home: optional("XDG_DATA_HOME")?,
        },
        home: env::home_dir()?.into_os_string().into_string().ok()?,
        cwd: env::current_dir()
            .ok()?
            .into_os_string()
            .into_string()
            .ok()?,
        platform: env::consts::OS.to_owned(),
        data_dir: root.to_str()?.to_owned(),
    })
}

pub fn observe_selected_plan(
    request: &Request,
    selection: &PlanSelection,
) -> Result<Option<PlanAccount>, Refusal> {
    let Some(accounts) = observe_plan_accounts(request, &request.home)? else {
        return Ok(None);
    };
    let selected = observe_plan_bindings(request, &accounts, std::slice::from_ref(selection));
    Ok(selected
        .into_iter()
        .next()
        .flatten()
        .and_then(|index| accounts.into_iter().nth(index)))
}

/// Resolve a single catalogue ID, including an account discovered through an alias.
pub fn observe_plan_destination(
    request: &Request,
    id: &str,
) -> Result<Option<AccountSelection>, Refusal> {
    Ok(observe_plan_account(request, id)?
        .as_ref()
        .and_then(AccountSelection::from_catalogue))
}

pub fn observe_plan_account(request: &Request, id: &str) -> Result<Option<PlanAccount>, Refusal> {
    let Some(accounts) = observe_plan_accounts(request, &request.home)? else {
        return Ok(None);
    };
    let mut selected = accounts.into_iter().filter(|account| {
        account
            .profile
            .id
            .units()
            .iter()
            .copied()
            .eq(id.encode_utf16())
    });
    let first = selected.next();
    Ok(first.filter(|_| selected.next().is_none()))
}

fn plan_accounts(request: &Request, home: &str, loaded: Loaded) -> Vec<PlanAccount> {
    let host = Host { cwd: &request.cwd };
    let defaults = default_profiles(request);
    let default_dirs = defaults
        .each_ref()
        .map(|p| host.real(&String::from_utf16_lossy(p.config_dir.units())));
    let default_dir = |provider| match provider {
        Provider::Anthropic => &default_dirs[0],
        Provider::Openai => &default_dirs[1],
    };
    let mut accounts: Vec<_> = loaded
        .profiles
        .into_iter()
        .map(|profile| {
            let real_dir = host.real(&String::from_utf16_lossy(profile.config_dir.units()));
            let is_default = *default_dir(profile.provider) == real_dir;
            plan_account(profile, real_dir, true, is_default)
        })
        .collect();
    let data_dir = opencode_data_dir(request, home);
    for (provider, directory) in ACCOUNT_DIRS {
        let base = join(&[home, directory]);
        for name in host.account_names(&base, 64) {
            let config_dir = join(&[&base, &name]);
            let real_dir = host.real(&config_dir);
            let existing = accounts.iter_mut().find(|account| {
                account.profile.provider == provider && account.real_dir == real_dir
            });
            if let Some(account) = existing {
                apply_alias(account, name, &defaults);
            } else if !loaded.configured && host.has_credential(&config_dir, provider) {
                let profile = profile(
                    &account_id(provider, &name),
                    &name,
                    provider,
                    &config_dir,
                    &data_dir,
                );
                let is_default = *default_dir(provider) == real_dir;
                let mut account = plan_account(profile, real_dir, false, is_default);
                account.acct_name = Some(name);
                accounts.push(account);
            }
        }
    }
    accounts
}

fn plan_account(
    profile: Profile,
    real_dir: String,
    registered: bool,
    is_default: bool,
) -> PlanAccount {
    PlanAccount {
        label: profile.label.clone(),
        profile,
        real_dir,
        registered,
        is_default,
        acct_name: None,
    }
}

fn apply_alias(account: &mut PlanAccount, name: String, defaults: &[Profile]) {
    if !account.registered
        || defaults
            .iter()
            .any(|p| p.id == account.profile.id && p.label == account.label)
    {
        account.label = JsString::from(name.as_str());
    }
    account.acct_name = Some(name);
}

struct Loaded {
    profiles: Vec<Profile>,
    configured: bool,
}

fn load_profiles(request: &Request) -> Result<Option<Loaded>, Refusal> {
    if !cfg!(unix) || Platform::from_node(&request.platform) != Platform::Posix {
        return Err(Refusal::Platform);
    }
    let host = Host { cwd: &request.cwd };
    let loaded = match host.read(&join(&[&request.data_dir, FILE_NAME]))? {
        Contents::Found(raw) => v1::parse_file(&raw, Platform::Posix)
            .ok()
            .map(|profiles| Loaded {
                profiles,
                configured: true,
            }),
        Contents::Missing => Some(Loaded {
            profiles: discover(request, &host),
            configured: false,
        }),
        Contents::Failed => None,
    };
    Ok(loaded)
}

pub fn finish(pending: Pending, modes: &Modes) -> Result<Response, Refusal> {
    v1::profiles_response(&pending.profiles, modes)
}

/// The ENOENT branch: default logins with a credential file, then sorted account folders.
fn discover(request: &Request, host: &Host<'_>) -> Vec<Profile> {
    let mut profiles = Vec::new();
    let mut seen = HashSet::new();
    for default in default_profiles(request) {
        let provider = default.provider;
        let config_dir = String::from_utf16_lossy(default.config_dir.units());
        if !host.has_credential(&config_dir, provider) {
            continue;
        }
        let real = host.real(&config_dir);
        seen.insert(format!("{}:{real}", provider.as_str()));
        // Built-in defaults are returned without the schema parse, as in TS.
        profiles.push(default);
    }
    let data_dir = opencode_data_dir(request, &request.home);
    for (provider, directory) in ACCOUNT_DIRS {
        let base = join(&[&request.home, directory]);
        for name in host.account_names(&base, 48) {
            let config_dir = join(&[&base, &name]);
            if !host.has_credential(&config_dir, provider) {
                continue;
            }
            let Some(real) = host.realpath(&config_dir) else {
                continue;
            };
            // TS records the directory before its schema parse, so a refused account still claims it.
            if !seen.insert(format!("{}:{real}", provider.as_str())) {
                continue;
            }
            let id = account_id(provider, &name);
            let parsed =
                profile(&id, &name, provider, &config_dir, &data_dir).checked(Platform::Posix);
            profiles.extend(parsed);
        }
    }
    profiles
}

fn opencode_data_dir(request: &Request, home: &str) -> String {
    set_or(&request.env.xdg_data_home, || join(&[home, ".local/share"]))
}

fn default_profiles(request: &Request) -> [Profile; 2] {
    let home = &request.home;
    let data_dir = opencode_data_dir(request, home);
    [
        profile(
            "anthropic-default",
            "Default Claude",
            Provider::Anthropic,
            &set_or(&request.env.claude_config_dir, || join(&[home, ".claude"])),
            &data_dir,
        ),
        profile(
            "openai-default",
            "Default Codex",
            Provider::Openai,
            &set_or(&request.env.codex_home, || join(&[home, ".codex"])),
            &data_dir,
        ),
    ]
}

fn profile(id: &str, label: &str, provider: Provider, config_dir: &str, data_dir: &str) -> Profile {
    Profile {
        id: JsString::from(id),
        label: JsString::from(label),
        provider,
        config_dir: JsString::from(config_dir),
        open_code_data_dir: JsString::from(data_dir),
    }
}

/// `` `acct-${provider}-${name}`.toLowerCase().replace(/[^a-z0-9_-]/g, '-') `` for an ASCII name.
fn account_id(provider: Provider, name: &str) -> String {
    format!("acct-{}-{name}", provider.as_str())
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// `process.env.X || fallback`: an empty value counts as unset.
fn set_or(value: &Option<String>, fallback: impl FnOnce() -> String) -> String {
    value
        .as_deref()
        .filter(|value| !value.is_empty())
        .map_or_else(fallback, str::to_owned)
}

fn account_name(name: &str, max_len: usize) -> bool {
    (1..=max_len).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

enum Contents {
    Found(Vec<u8>),
    Missing,
    Failed,
}

/// The TS process's view of the filesystem: a relative path is resolved by the kernel against TS's cwd.
struct Host<'a> {
    cwd: &'a str,
}
impl Host<'_> {
    fn path(&self, path: &str) -> Option<PathBuf> {
        match path {
            "" => None,
            absolute if absolute.starts_with('/') => Some(PathBuf::from(absolute)),
            relative => Some(PathBuf::from(format!("{}/{relative}", self.cwd))),
        }
    }
    /// `fs.readFile`: only ENOENT selects discovery; every other error is the invalid-file reply.
    fn read(&self, path: &str) -> Result<Contents, Refusal> {
        let Some(path) = self.path(path) else {
            return Ok(Contents::Missing);
        };
        let file = match crate::config_file::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Contents::Missing),
            Err(_) => return Ok(Contents::Failed),
        };
        let mut raw = Vec::new();
        let limit = u64::try_from(MAX_FILE_BYTES).map_or(u64::MAX, |bytes| bytes + 1);
        if file.take(limit).read_to_end(&mut raw).is_err() {
            return Ok(Contents::Failed);
        }
        if raw.len() > MAX_FILE_BYTES {
            return Err(Refusal::FileBound);
        }
        Ok(Contents::Found(raw))
    }
    /// `fs.stat(join(configDir, credential))` is a non-empty file. Symlinks are followed, as stat does.
    fn has_credential(&self, config_dir: &str, provider: Provider) -> bool {
        self.path(&join(&[config_dir, provider.credential_file()]))
            .and_then(|path| fs::metadata(path).ok())
            .is_some_and(|stat| stat.is_file() && stat.len() > 0)
    }
    /// `fs.realpath` as a UTF-8 string, which Node decodes with replacement characters.
    fn realpath(&self, path: &str) -> Option<String> {
        let real = fs::canonicalize(self.path(path)?).ok()?;
        Some(real.to_string_lossy().into_owned())
    }
    fn real(&self, path: &str) -> String {
        self.realpath(path)
            .unwrap_or_else(|| resolve(self.cwd, path))
    }
    /// `fs.readdir(base).catch(() => [])`, sorted, keeping only valid account names. Sorting the ASCII
    /// survivors by byte equals the JS default sort, which compares UTF-16 code units.
    fn account_names(&self, base: &str, max_len: usize) -> Vec<String> {
        let Some(entries) = self.path(base).and_then(|path| fs::read_dir(path).ok()) else {
            return Vec::new();
        };
        let Ok(entries) = entries.collect::<Result<Vec<_>, _>>() else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .into_iter()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| account_name(name, max_len))
            .collect();
        names.sort_unstable();
        names
    }
}
