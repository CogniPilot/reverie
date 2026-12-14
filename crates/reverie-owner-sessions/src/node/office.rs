//! Node-API transport of the Rust Office access policy.
use napi_derive::napi;
use reverie_core::office_access::{Caller, Request, Route, RouteGroup, STATUS_PAGE, limited};

#[napi(object)]
pub struct OfficeRoute {
    pub method: String,
    pub matched: Option<String>,
    pub path: Option<String>,
    pub accepts_html: bool,
}

impl OfficeRoute {
    fn route(&self) -> Route<'_> {
        Route {
            method: &self.method,
            matched: self.matched.as_deref(),
            path: self.path.as_deref(),
            accepts_html: self.accepts_html,
        }
    }
}

#[napi(object)]
pub struct OfficeRequest {
    pub route: OfficeRoute,
    pub caller: String,
    pub capability: bool,
    pub same_origin: bool,
    pub upgrade: bool,
    pub admin_grant: bool,
    pub delegated_hire: bool,
}

#[napi(object)]
pub struct OfficeAdmission {
    pub action: String,
    pub admin: bool,
    pub track_owner: bool,
    pub session_scope: String,
}

fn caller_kind(name: &str) -> napi::Result<Caller> {
    Caller::ALL
        .into_iter()
        .find(|caller| caller.name() == name)
        .ok_or_else(|| napi::Error::from_reason("Unknown Office caller kind"))
}

#[napi]
pub fn admit_office_request(input: OfficeRequest) -> napi::Result<OfficeAdmission> {
    let result = Request {
        route: input.route.route(),
        caller: caller_kind(&input.caller)?,
        capability: input.capability,
        same_origin: input.same_origin,
        upgrade: input.upgrade,
        admin_grant: input.admin_grant,
        delegated_hire: input.delegated_hire,
    }
    .admit();
    Ok(OfficeAdmission {
        action: result.action.name().to_owned(),
        admin: result.admin,
        track_owner: result.track_owner,
        session_scope: result.session_scope.name().to_owned(),
    })
}

#[napi]
pub fn admit_limited_request(
    route: OfficeRoute,
    restricted: bool,
    mixed_identity: bool,
    same_origin: bool,
    upgrade: bool,
) -> String {
    limited(
        route.route(),
        restricted,
        mixed_identity,
        same_origin,
        upgrade,
    )
    .name()
    .to_owned()
}

#[napi]
pub fn classify_office_route(route: OfficeRoute) -> String {
    route.route().scope().name().to_owned()
}

fn group(name: &str) -> napi::Result<RouteGroup> {
    RouteGroup::ALL
        .into_iter()
        .find(|group| group.name() == name)
        .ok_or_else(|| napi::Error::from_reason("Unknown Office route group"))
}

#[napi]
pub fn office_route_matches(
    name: String,
    method: String,
    matched: Option<String>,
) -> napi::Result<bool> {
    Ok(Route {
        method: &method,
        matched: matched.as_deref(),
        path: None,
        accepts_html: false,
    }
    .matches(group(&name)?))
}

#[napi]
pub fn office_admin_routes() -> Vec<String> {
    RouteGroup::Admin.keys().map(str::to_owned).collect()
}

#[napi]
pub fn office_status_page() -> String {
    STATUS_PAGE.to_owned()
}

#[napi]
pub fn is_office_app_page(route: OfficeRoute) -> bool {
    route.route().app_page()
}

#[napi(object)]
pub struct OfficeCredentialEvidence {
    pub kind: String,
    pub subject: Option<String>,
    pub limited: Option<bool>,
    pub restricted: Option<bool>,
}

impl OfficeCredentialEvidence {
    fn evidence(self) -> reverie_core::office_access::principal::Evidence {
        use reverie_core::office_access::principal::Evidence;
        match (
            self.kind.as_str(),
            self.subject,
            self.limited,
            self.restricted,
        ) {
            ("absent", None, None, None) => Evidence::Absent,
            ("browser", None, Some(limited), Some(restricted)) => Evidence::Browser {
                limited,
                restricted,
            },
            ("session", Some(id), None, None) => Evidence::Session(id),
            ("service", Some(name), None, None) => Evidence::Service(name),
            _ => Evidence::Refused,
        }
    }
}

#[napi(object)]
pub struct OfficeCaller {
    pub kind: String,
    pub subject: Option<String>,
}

#[napi]
pub fn office_caller(
    read: napi::bindgen_prelude::Function<'_, String, OfficeCredentialEvidence>,
) -> napi::Result<OfficeCaller> {
    let caller = reverie_core::office_access::principal::select(|source| {
        read.call(source.name().to_owned())
            .map(OfficeCredentialEvidence::evidence)
    })?;
    Ok(OfficeCaller {
        kind: caller.kind().name().to_owned(),
        subject: caller.subject(),
    })
}
