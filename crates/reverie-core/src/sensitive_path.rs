//! Paths that are never served to a browser, however they were reached.
//!
//! This is the console's blocklist (`apps/web/src/web/sensitive-path.ts`), not a confinement check:
//! callers decide where a file may come from, and this names the well-known secrets inside those places.
//! A caller resolves symlinks first, so a link to a secret is matched by its target.
use regex_lite::Regex;
use std::sync::LazyLock;

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("constant sensitive path pattern")
}

/// Runtime JSON with credentials, private prompts or owner state, with its atomic-write siblings and backups.
static RUNTIME_FILE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"^(?:hook-secret|state[^/]*\.json|(?:users|settings|push-keys|push-subscriptions",
        r"|subscription-profiles|custom-model-hosts|webhook|webviews|remote-hosts|remote-cases",
        r"|docker-hosts|docker-cases|intents|external-chat|embassy-guest|chatrooms|company",
        r"|company-research|mux-sessions|subagent-parents|subagent-window-states|linked-cases|clis",
        r"|plan-usage-history|docker-env-applied|update-status)\.json)(?:\.(?:bak|[^/]*tmp))?$",
    ))
});
/// The append-only audit logs hold deleted message text and reports.
static RUNTIME_LOG: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:chatrooms\.json\.audit|admin-audit)\.jsonl(?:\.(?:bak|[^/]*tmp))?$")
});
/// Native document publication uses random temporary leaves and lock files beside the document.
static NATIVE_DOCUMENT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"^(?:\.(?:subscription-profiles|chat-cursors|plan-usage-history|state(?:-backup)?)-[a-f0-9]{32}",
        r"|(?:chat-last-seen|chat-digest-cursor|plan-usage-marks)\.json",
        r"|(?:subscription-profiles|chat-last-seen|chat-digest-cursor|plan-usage-history|state[^/]*\.json)\.lock)$",
    ))
});
/// Whole private trees. `chatroom-files-deleted` keeps the files of deleted channels for the audit log.
static RUNTIME_TREE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"^(?:certs|accounts|embassy-guest|docker-seeds|cred-seeds|custom-model-configs",
        r"|chatroom-files-deleted)(?:/|$)",
    ))
});

/// Secrets that are recognised wherever they sit.
static ANYWHERE: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // System account databases.
        r"^/etc/shadow$",
        r"^/etc/gshadow$",
        r"^/etc/master\.passwd$",
        // SSH and GPG private key material, at any depth.
        r"/\.ssh/",
        r"/\.gnupg/",
        // Dotenv in every conventional spelling.
        r"/\.env$",
        r"/\.env\.",
        // Generic credential files and the per-vendor spellings.
        r"(?i)/credentials(\.json|\.yml|\.yaml|\.xml|\.toml|\.db)?$",
        r"/\.aws/(credentials|config)$",
        r"/\.aws/sso/cache/",
        r"/\.gcloud/credentials\.db$",
        r"/\.config/gcloud/",
        r"/\.azure/",
        r"/\.docker/config\.json$",
        r"/\.kube/config$",
        // Package-registry and forge tokens.
        r"/\.npmrc$",
        r"/\.yarnrc\.yml$",
        r"/\.git-credentials$",
        r"/\.config/gh/",
        r"/\.config/hub$",
        r"/\.netrc$",
        r"/_netrc$",
        r"/\.pypirc$",
        r"/\.gem/credentials$",
        r"/\.cargo/credentials(\.toml)?$",
        r"/\.terraformrc$",
        r"/\.terraform\.d/",
        // Database client credentials.
        r"/\.pgpass$",
        r"/\.my\.cnf$",
        // Agent CLI credential.
        r"/\.claude/\.credentials\.json$",
    ]
    .into_iter()
    .map(pattern)
    .collect()
});

/// Claude configuration that carries credentials only under the user's own home directory.
const HOME_MEMBERS: [&str; 3] = [
    ".claude.json",
    ".claude/settings.json",
    ".claude/settings.local.json",
];

/// The places whose members are private runtime state for this caller.
#[derive(Clone, Copy, Default)]
pub struct Roots<'a> {
    /// Resolved data directories, each without a trailing slash.
    pub data: &'a [&'a str],
    /// The user's home directory, when there is one.
    pub home: Option<&'a str>,
}

fn private_member(member: &str) -> bool {
    RUNTIME_FILE.is_match(member)
        || RUNTIME_LOG.is_match(member)
        || NATIVE_DOCUMENT.is_match(member)
        || RUNTIME_TREE.is_match(member)
}

/// The path below `root`, when it is strictly inside it.
fn member<'a>(root: &str, path: &'a str) -> Option<&'a str> {
    path.strip_prefix(root.trim_end_matches('/'))?
        .strip_prefix('/')
        .filter(|member| !member.is_empty())
}

/// Every path below a `.reverie*` directory, the default, legacy and named instance stores.
fn instance_members(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices("/.reverie").filter_map(|(at, marker)| {
        let (_, member) = path[at + marker.len()..].split_once('/')?;
        Some(member)
    })
}

/// Whether an absolute, symlink-resolved path must not be served.
pub fn blocked(path: &str, roots: Roots<'_>) -> bool {
    ANYWHERE.iter().any(|pattern| pattern.is_match(path))
        || instance_members(path).any(private_member)
        || roots
            .data
            .iter()
            .any(|root| member(root, path).is_some_and(private_member))
        || roots.home.is_some_and(|home| {
            member(home, path).is_some_and(|member| HOME_MEMBERS.contains(&member))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/home/dev";

    fn anywhere(path: &str) -> bool {
        blocked(path, Roots::default())
    }

    #[test]
    fn instance_stores_keep_their_secret_and_state_members_private() {
        for path in [
            "/home/dev/.reverie/archive/.reverie/state.json",
            "/home/dev/.reverie/.reverie-classroom/external-chat.json",
            "/home/dev/.reverie/accounts/.reverie-profile/report.md",
        ] {
            assert!(anywhere(path), "{path}");
        }
        for directory in [".reverie", ".reverie-teaching", ".reverie-beta"] {
            for member in [
                "hook-secret",
                "users.json",
                "state.json",
                "state-inner.json",
                "settings.json",
                "push-keys.json",
                "intents.json",
                "external-chat.json",
                "chatrooms.json",
                "chatrooms.json.audit.jsonl",
                "admin-audit.jsonl",
                "company.json",
                "company-research.json",
                "external-chat.json.123.random.tmp",
                "state.json.bak",
                "state.json.lock",
                ".state-0123456789abcdef0123456789abcdef",
                ".state-backup-0123456789abcdef0123456789abcdef",
                "users.json.123.random.tmp",
                "subscription-profiles.lock",
                ".subscription-profiles-0123456789abcdef0123456789abcdef",
                "chat-last-seen.json",
                "chat-digest-cursor.lock",
                ".chat-cursors-0123456789abcdef0123456789abcdef",
                "plan-usage-history.json",
                "plan-usage-history.lock",
                "plan-usage-marks.json",
                ".plan-usage-history-0123456789abcdef0123456789abcdef",
                "certs/key.pem",
                "chatroom-files-deleted/room-1/a.png",
                "custom-model-configs/profile.json",
                "docker-seeds/claude.seed.json",
            ] {
                assert!(
                    anywhere(&format!("{HOME}/{directory}/{member}")),
                    "{member}"
                );
            }
            for member in [
                "screenshots/review.png",
                "research/report.md",
                "external-chat.json.example",
                "session-lifecycle.jsonl",
            ] {
                assert!(
                    !anywhere(&format!("{HOME}/{directory}/{member}")),
                    "{member}"
                );
            }
        }
    }

    #[test]
    fn a_configured_data_directory_is_protected_without_its_neighbours() {
        let roots = Roots {
            data: &["/srv/private-console", "/mnt/real/console/"],
            home: None,
        };
        for member in [
            "external-chat.json",
            "state.json",
            "settings.json",
            "users.json",
            "company.json",
            "intents.json",
            "push-keys.json",
            "hook-secret",
            "certs/key.pem",
            "accounts/profile/opencode/auth.json",
            ".subscription-profiles-0123456789abcdef0123456789abcdef",
            ".chat-cursors-0123456789abcdef0123456789abcdef",
            "custom-model-hosts.json",
            "webhook.json",
            "push-subscriptions.json",
        ] {
            assert!(
                blocked(&format!("/srv/private-console/{member}"), roots),
                "{member}"
            );
            assert!(
                blocked(&format!("/mnt/real/console/{member}"), roots),
                "{member}"
            );
        }
        for path in [
            "/srv/private-console/screenshots/review.png",
            "/srv/private-console/chatroom-files/general/0-a.png",
            "/srv/private-console/chatroom-emotes/global/party.png",
            "/srv/private-console-sibling/external-chat.json",
            "/srv/project/settings.json",
            "/srv/private-console",
        ] {
            assert!(!blocked(path, roots), "{path}");
        }
    }

    #[test]
    fn well_known_secrets_are_blocked_wherever_they_sit() {
        for path in [
            "/etc/shadow",
            "/etc/gshadow",
            "/etc/master.passwd",
            "/home/dev/.ssh/id_ed25519",
            "/srv/deploy/.ssh/id_rsa",
            "/home/dev/.ssh/looks-innocent",
            "/home/dev/.gnupg/private-keys-v1.d/key.key",
            "/srv/app/.env",
            "/srv/app/.env.production",
            "/srv/app/.env.example",
            "/srv/app/credentials",
            "/srv/app/credentials.json",
            "/srv/app/Credentials.TOML",
            "/home/dev/.aws/credentials",
            "/home/dev/.aws/config",
            "/home/dev/.aws/sso/cache/abc.json",
            "/home/dev/.gcloud/credentials.db",
            "/home/dev/.config/gcloud/application_default_credentials.json",
            "/home/dev/.azure/accessTokens.json",
            "/home/dev/.docker/config.json",
            "/home/dev/.kube/config",
            "/home/dev/.npmrc",
            "/home/dev/.yarnrc.yml",
            "/home/dev/.git-credentials",
            "/home/dev/.config/gh/hosts.yml",
            "/home/dev/.config/hub",
            "/home/dev/.netrc",
            "/home/dev/_netrc",
            "/home/dev/.pypirc",
            "/home/dev/.gem/credentials",
            "/home/dev/.cargo/credentials.toml",
            "/home/dev/.terraformrc",
            "/home/dev/.terraform.d/credentials.tfrc.json",
            "/home/dev/.pgpass",
            "/home/dev/.my.cnf",
            "/home/dev/.claude/.credentials.json",
        ] {
            assert!(anywhere(path), "{path}");
        }
    }

    #[test]
    fn ordinary_files_stay_servable() {
        for path in [
            "/srv/app/src/index.ts",
            "/srv/app/.gitignore",
            "/srv/app/.github/workflows/ci.yml",
            "/home/dev/.reverie/screenshots/shot.png",
            "/home/dev/.claude/projects/proj/session.jsonl",
            "/home/dev/.claude/teams/alpha/inboxes/bob.json",
            "/srv/notes/.sshd-setup.md",
            "/srv/app/credentials-policy.md",
            "/srv/app/looks-innocent",
            "/reverie_workspace/attachments/general/0-credentials.json",
        ] {
            assert!(!anywhere(path), "{path}");
        }
    }

    #[test]
    fn claude_configuration_is_blocked_only_under_the_users_own_home() {
        let roots = Roots {
            data: &[],
            home: Some("/home/owner"),
        };
        for member in HOME_MEMBERS {
            assert!(blocked(&format!("/home/owner/{member}"), roots), "{member}");
            assert!(!blocked(&format!("/home/dev/{member}"), roots), "{member}");
            assert!(!blocked(&format!("/srv/app/{member}"), roots), "{member}");
            assert!(!anywhere(&format!("/home/owner/{member}")), "{member}");
        }
        assert!(!blocked(
            "/home/owner/.claude/projects/settings.json",
            roots
        ));
    }
}
