//! Admission of a request after the transport has matched its route and observed credentials.
use super::{
    AGENT_CHAT_PREFIX, Caller, OWNER_PAGE_TREE, PRIVATE_TREES, RouteGroup, RouteScope, STATUS_PAGE,
};

#[derive(Clone, Copy)]
pub struct Route<'a> {
    pub method: &'a str,
    pub matched: Option<&'a str>,
    /// A decoded, slash-collapsed path. None means that decoding failed.
    pub path: Option<&'a str>,
    pub accepts_html: bool,
}

impl Route<'_> {
    pub fn matches(self, group: RouteGroup) -> bool {
        let Some(matched) = self.matched else {
            return false;
        };
        group
            .keys()
            .any(|key| key.split_once(' ') == Some((self.method, matched)))
    }

    pub fn scope(self) -> RouteScope {
        let Some(matched) = self.matched else {
            return if self
                .path
                .is_none_or(|path| private(path) || path.contains("/../") || path.ends_with("/.."))
            {
                RouteScope::Owner
            } else {
                RouteScope::Public
            };
        };
        if self.matches(RouteGroup::Embassy)
            || self.matches(RouteGroup::Public)
            || in_tree(matched, OWNER_PAGE_TREE)
        {
            RouteScope::Public
        } else if matched.starts_with(AGENT_CHAT_PREFIX) || self.matches(RouteGroup::Agent) {
            RouteScope::Agent
        } else if self.matches(RouteGroup::Service) {
            RouteScope::Service
        } else if private(matched) || matched == STATUS_PAGE {
            RouteScope::Owner
        } else {
            RouteScope::Public
        }
    }

    pub fn app_page(self) -> bool {
        if self.method != "GET" {
            return false;
        }
        match self.matched {
            Some(path) => matches!(path, "/" | "/index.html" | STATUS_PAGE),
            None => {
                let path = self.path.unwrap_or_default();
                self.accepts_html && !private(path) && !path.starts_with(OWNER_PAGE_TREE)
            }
        }
    }

    fn needs_origin(self, upgrade: bool) -> bool {
        upgrade
            || !RouteGroup::SafeMethods
                .keys()
                .any(|method| method == self.method)
    }
}

fn in_tree(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
}

fn private(path: &str) -> bool {
    PRIVATE_TREES.iter().any(|root| {
        path.get(..root.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(root))
            && path
                .as_bytes()
                .get(root.len())
                .is_none_or(|byte| *byte == b'/')
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Allow,
    CrossOrigin,
    AccountPage,
    OfficePage,
    SignInPage,
    Restricted,
    MixedIdentity,
    Limited,
    BoardService,
    RoutineService,
    Unauthenticated,
    OwnerOnly,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::CrossOrigin => "cross-origin",
            Self::AccountPage => "account-page",
            Self::OfficePage => "office-page",
            Self::SignInPage => "sign-in-page",
            Self::Restricted => "restricted",
            Self::MixedIdentity => "mixed-identity",
            Self::Limited => "limited",
            Self::BoardService => "board-service",
            Self::RoutineService => "routine-service",
            Self::Unauthenticated => "unauthenticated",
            Self::OwnerOnly => "owner-only",
        }
    }
}

#[derive(Clone, Copy)]
pub enum SessionScope {
    Unscoped,
    Related,
    Input,
}

impl SessionScope {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unscoped => "unscoped",
            Self::Related => "related",
            Self::Input => "input",
        }
    }
}

pub struct Admission {
    pub action: Action,
    pub admin: bool,
    pub track_owner: bool,
    pub session_scope: SessionScope,
}

pub struct Request<'a> {
    pub route: Route<'a>,
    pub caller: Caller,
    pub capability: bool,
    pub same_origin: bool,
    pub upgrade: bool,
    /// Grant facts established against the current session by the transport.
    pub admin_grant: bool,
    pub delegated_hire: bool,
}

impl Request<'_> {
    fn owner(&self) -> bool {
        matches!(self.caller, Caller::Owner | Caller::RestrictedOwner)
    }

    fn scope(&self) -> RouteScope {
        if self.capability {
            RouteScope::Public
        } else {
            self.route.scope()
        }
    }

    fn preliminary(&self) -> Option<Action> {
        let route = self.route;
        if self.owner() && route.needs_origin(self.upgrade) && !self.same_origin {
            return Some(Action::CrossOrigin);
        }
        if matches!(self.caller, Caller::RestrictedOwner) {
            return Some(if route.app_page() {
                Action::AccountPage
            } else if matches!(self.scope(), RouteScope::Public)
                || route.matches(RouteGroup::Restricted)
            {
                Action::Allow
            } else {
                Action::Restricted
            });
        }
        if !matches!(self.caller, Caller::Owner) && route.app_page() {
            return Some(Action::SignInPage);
        }
        if matches!(self.caller, Caller::Service) && route.matches(RouteGroup::BoardWrite) {
            return Some(Action::BoardService);
        }
        None
    }

    fn general(&self, admin: bool) -> Action {
        if matches!(self.caller, Caller::Service) && self.route.matches(RouteGroup::Routine) {
            return Action::RoutineService;
        }
        if admin
            || (self.delegated_hire && matches!(self.caller, Caller::Agent))
            || self.scope().permits(self.caller)
        {
            return Action::Allow;
        }
        if matches!(self.caller, Caller::Anonymous) {
            Action::Unauthenticated
        } else {
            Action::OwnerOnly
        }
    }

    pub fn admit(&self) -> Admission {
        let preliminary = self.preliminary();
        let admin = preliminary.is_none()
            && matches!(self.caller, Caller::Agent)
            && self.admin_grant
            && self.route.matches(RouteGroup::Admin);
        let action = preliminary.unwrap_or_else(|| self.general(admin));
        let session_scope = if action == Action::Allow
            && matches!(self.caller, Caller::Agent)
            && self.route.matches(RouteGroup::SessionScoped)
        {
            if self.route.matches(RouteGroup::CrossSessionInput) {
                SessionScope::Input
            } else {
                SessionScope::Related
            }
        } else {
            SessionScope::Unscoped
        };
        Admission {
            action,
            admin,
            track_owner: self.owner() && action != Action::CrossOrigin,
            session_scope,
        }
    }
}

fn limited_asset(path: &str) -> bool {
    if matches!(
        path,
        "/office"
            | "/office.js"
            | "/office.css"
            | "/owner/account"
            | "/owner/owner.js"
            | "/owner/login"
            | "/assets/avatars/pack-manifest.json"
    ) {
        return true;
    }
    let Some(number) = path
        .strip_prefix("/assets/avatars/pack-")
        .and_then(|name| name.strip_suffix(".png"))
    else {
        return false;
    };
    number.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(
            (number.len(), number.parse::<u8>()),
            (2, Ok(1..=99)) | (3, Ok(100..=151))
        )
}

pub fn limited(
    route: Route<'_>,
    restricted: bool,
    mixed_identity: bool,
    same_origin: bool,
    upgrade: bool,
) -> Action {
    if mixed_identity {
        return Action::MixedIdentity;
    }
    if route.needs_origin(upgrade) && !same_origin {
        return Action::CrossOrigin;
    }
    if matches!(route.path, Some("/" | "/index.html")) {
        return if restricted {
            Action::AccountPage
        } else {
            Action::OfficePage
        };
    }
    if restricted
        && !route.matches(RouteGroup::Restricted)
        && !matches!(route.path, Some("/owner/account" | "/owner/owner.js"))
    {
        return Action::Restricted;
    }
    if route.matches(RouteGroup::Limited)
        || (route.method == "GET" && route.path.is_some_and(limited_asset))
    {
        Action::Allow
    } else {
        Action::Limited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_avatars_match_the_published_asset_names() {
        for name in ["01", "99", "100", "151"] {
            assert!(limited_asset(&format!("/assets/avatars/pack-{name}.png")));
        }
        for name in ["00", "001", "099", "152", "+01", "1"] {
            assert!(!limited_asset(&format!("/assets/avatars/pack-{name}.png")));
        }
    }
}
