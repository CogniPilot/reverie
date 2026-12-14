//! Exact Office route grants and the baseline caller admission policy.
mod admission;
pub mod employee;
pub use admission::{Action, Admission, Request, Route, SessionScope, limited};
pub mod principal;
pub mod relations;
mod routes;
use routes::*;

pub const PRIVATE_TREES: &[&str] = &["/api", "/ws"];
pub const OWNER_PAGE_TREE: &str = "/owner";
pub const AGENT_CHAT_PREFIX: &str = "/api/chatrooms";
pub const STATUS_PAGE: &str = "/status/:name";

#[derive(Clone, Copy)]
pub enum RouteGroup {
    Public,
    Embassy,
    Agent,
    Service,
    Admin,
    BoardWrite,
    Routine,
    SessionScoped,
    CrossSessionInput,
    ParentBody,
    Restricted,
    Limited,
    SafeMethods,
}

impl RouteGroup {
    pub const ALL: [Self; 13] = [
        Self::Public,
        Self::Embassy,
        Self::Agent,
        Self::Service,
        Self::Admin,
        Self::BoardWrite,
        Self::Routine,
        Self::SessionScoped,
        Self::CrossSessionInput,
        Self::ParentBody,
        Self::Restricted,
        Self::Limited,
        Self::SafeMethods,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Embassy => "embassy",
            Self::Agent => "agent",
            Self::Service => "service",
            Self::Admin => "admin",
            Self::BoardWrite => "boardWrite",
            Self::Routine => "routine",
            Self::SessionScoped => "sessionScoped",
            Self::CrossSessionInput => "crossSessionInput",
            Self::ParentBody => "parentBody",
            Self::Restricted => "restricted",
            Self::Limited => "limited",
            Self::SafeMethods => "safeMethods",
        }
    }

    /// Methods or exact method-and-route patterns provided by the HTTP router.
    pub fn keys(self) -> impl Iterator<Item = &'static str> {
        let sources: &'static [&[&str]] = match self {
            Self::Public => &[PUBLIC_ROUTES],
            Self::Embassy => &[EMBASSY_ROUTES],
            Self::Agent => &[
                AGENT_ROUTES,
                ROUTINE_ROUTES,
                BOARD_WRITE_ROUTES,
                BOARD_DECISION_ROUTES,
                CROSS_SESSION_INPUT,
            ],
            Self::Service => &[SERVICE_ROUTES],
            Self::Admin => &[ADMIN_ROUTES],
            Self::BoardWrite => &[BOARD_WRITE_ROUTES, BOARD_DECISION_ROUTES],
            Self::Routine => &[ROUTINE_ROUTES],
            Self::SessionScoped => &[SESSION_SCOPED_ROUTES, CROSS_SESSION_INPUT],
            Self::CrossSessionInput => &[CROSS_SESSION_INPUT],
            Self::ParentBody => &[PARENT_BODY_ROUTES],
            Self::Restricted => &[RESTRICTED_ROUTES],
            Self::Limited => &[LIMITED_ROUTES],
            Self::SafeMethods => &[SAFE_METHODS],
        };
        sources.iter().copied().flatten().copied()
    }
}

#[derive(Clone, Copy)]
pub enum RouteScope {
    Public,
    Agent,
    Service,
    Owner,
}

impl RouteScope {
    pub const ALL: [Self; 4] = [Self::Public, Self::Agent, Self::Service, Self::Owner];

    pub fn name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Agent => "agent",
            Self::Service => "service",
            Self::Owner => "owner",
        }
    }

    pub fn permits(self, caller: Caller) -> bool {
        matches!(
            (self, caller),
            (Self::Public, _)
                | (_, Caller::Owner)
                | (Self::Agent, Caller::Agent | Caller::Service)
                | (Self::Service, Caller::Service)
        )
    }
}

#[derive(Clone, Copy)]
pub enum Caller {
    Owner,
    RestrictedOwner,
    Limited,
    Service,
    Agent,
    Invalid,
    Anonymous,
}

impl Caller {
    pub const ALL: [Self; 7] = [
        Self::Owner,
        Self::RestrictedOwner,
        Self::Limited,
        Self::Service,
        Self::Agent,
        Self::Invalid,
        Self::Anonymous,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::RestrictedOwner => "restricted-owner",
            Self::Limited => "limited",
            Self::Service => "service",
            Self::Agent => "agent",
            Self::Invalid => "invalid",
            Self::Anonymous => "anonymous",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn keys(group: RouteGroup) -> BTreeSet<&'static str> {
        let unique: BTreeSet<_> = group.keys().collect();
        assert_eq!(unique.len(), group.keys().count(), "{}", group.name());
        unique
    }

    #[test]
    fn restricted_groups_remain_narrow_and_mutations_have_a_principal() {
        let agent = keys(RouteGroup::Agent);
        let admin = keys(RouteGroup::Admin);
        assert!(keys(RouteGroup::BoardWrite).is_subset(&agent));
        assert!(keys(RouteGroup::Routine).is_subset(&agent));
        assert!(keys(RouteGroup::SessionScoped).is_subset(&agent.union(&admin).copied().collect()));
        assert!(!agent.contains("PUT /api/company/settings"));
        assert!(!keys(RouteGroup::Limited).contains("GET /api/sessions"));
        assert!(!keys(RouteGroup::Public).contains("POST /api/company/office-update"));
        assert!(!RouteScope::Owner.permits(Caller::Service));
        assert!(!RouteScope::Agent.permits(Caller::Limited));
        assert!(!RouteScope::Service.permits(Caller::Agent));
    }
}
