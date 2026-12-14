//! The order in which Office credentials may establish a request principal.
use super::Caller;

#[derive(Clone, Copy)]
pub enum Source {
    Worker,
    Browser,
    Service,
    Parent,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Browser => "browser",
            Self::Service => "service",
            Self::Parent => "parent",
        }
    }
}

pub enum Evidence {
    Absent,
    Refused,
    Session(String),
    Browser { limited: bool, restricted: bool },
    Service(String),
}

pub enum Principal {
    Agent(String),
    Service(String),
    Owner,
    RestrictedOwner,
    Limited,
    Invalid,
    Anonymous,
}

impl Principal {
    pub fn kind(&self) -> Caller {
        match self {
            Self::Agent(_) => Caller::Agent,
            Self::Service(_) => Caller::Service,
            Self::Owner => Caller::Owner,
            Self::RestrictedOwner => Caller::RestrictedOwner,
            Self::Limited => Caller::Limited,
            Self::Invalid => Caller::Invalid,
            Self::Anonymous => Caller::Anonymous,
        }
    }

    pub fn subject(self) -> Option<String> {
        match self {
            Self::Agent(subject) | Self::Service(subject) => Some(subject),
            _ => None,
        }
    }
}

/// A refused proof stops resolution. Lower-priority observations are lazy so
/// a worker request cannot touch a browser session or look up an agent hint.
pub fn select<E>(mut observe: impl FnMut(Source) -> Result<Evidence, E>) -> Result<Principal, E> {
    for source in [
        Source::Worker,
        Source::Browser,
        Source::Service,
        Source::Parent,
    ] {
        let principal = match (source, observe(source)?) {
            (_, Evidence::Absent) => continue,
            (Source::Worker | Source::Parent, Evidence::Session(id)) if !id.is_empty() => {
                Principal::Agent(id)
            }
            (Source::Browser, Evidence::Browser { limited: true, .. }) => Principal::Limited,
            (
                Source::Browser,
                Evidence::Browser {
                    restricted: true, ..
                },
            ) => Principal::RestrictedOwner,
            (Source::Browser, Evidence::Browser { .. }) => Principal::Owner,
            (Source::Service, Evidence::Service(name)) if !name.is_empty() => {
                Principal::Service(name)
            }
            _ => Principal::Invalid,
        };
        return Ok(principal);
    }
    Ok(Principal::Anonymous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    #[test]
    fn worker_refusal_does_not_consult_cookies_or_hints() {
        let result = select(|source| match source {
            Source::Worker => Ok::<_, Infallible>(Evidence::Refused),
            _ => panic!("refused worker must stop caller selection"),
        });
        assert!(matches!(result, Ok(Principal::Invalid)));
    }

    #[test]
    fn a_service_principal_requires_a_service_observation() {
        let result = select(|source| match source {
            Source::Worker => Ok::<_, Infallible>(Evidence::Service("host".into())),
            _ => panic!("unsupported worker evidence must stop caller selection"),
        });
        assert!(matches!(result, Ok(Principal::Invalid)));
    }
}
