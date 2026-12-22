//! One office request and its reply, as every command sees them.
use crate::{
    context::Context,
    json::{Lookup, Value, truthy},
};
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
    Put,
}

impl Method {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
        }
    }
}

/// A byte ceiling and a deadline for the whole exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bounds {
    pub(crate) max_bytes: usize,
    pub(crate) deadline: Duration,
}

impl Bounds {
    pub(crate) const fn new(max_bytes: usize, deadline_ms: u64) -> Self {
        Self {
            max_bytes,
            deadline: Duration::from_millis(deadline_ms),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub(crate) method: Method,
    /// An absolute office path.
    pub(crate) path: String,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) body: Option<Value>,
    /// Sent after the caller's own headers. None may name a credential.
    pub(crate) headers: Vec<(&'static str, String)>,
    /// Idle limit; thirty seconds when absent.
    pub(crate) timeout: Option<Duration>,
    /// A raw reply with a declared length, never decoded as text.
    pub(crate) binary: Option<Bounds>,
    /// A bounded JSON reply.
    pub(crate) bounds: Option<Bounds>,
}

impl Request {
    pub(crate) fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            body: None,
            headers: Vec::new(),
            timeout: None,
            binary: None,
            bounds: None,
        }
    }

    pub(crate) fn get(path: impl Into<String>) -> Self {
        Self::new(Method::Get, path)
    }

    pub(crate) fn post(path: impl Into<String>) -> Self {
        Self::new(Method::Post, path)
    }

    pub(crate) fn bounded(mut self, max_bytes: usize, deadline_ms: u64) -> Self {
        self.bounds = Some(Bounds::new(max_bytes, deadline_ms));
        self
    }

    pub(crate) fn timeout_ms(mut self, millis: u64) -> Self {
        self.timeout = Some(Duration::from_millis(millis));
        self
    }
}

#[derive(Debug, Default)]
pub(crate) struct Response {
    pub(crate) status: u16,
    /// The parsed body, when it was JSON. Guards answer in plain text.
    pub(crate) json: Option<Value>,
    pub(crate) text: String,
    /// Only a binary request has bytes; they are wiped when dropped.
    pub(crate) bytes: Option<Zeroizing<Vec<u8>>>,
    /// The few reply headers a binary request binds its bytes with, names in lower case.
    pub(crate) headers: Vec<(String, String)>,
}

impl Response {
    /// `res.json?.success`, as a condition.
    pub(crate) fn success(&self) -> bool {
        truthy(self.json.as_ref().field("success"))
    }

    pub(crate) fn data(&self) -> Option<&Value> {
        self.json.as_ref().field("data")
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// A request that got no reply. The words are for the person, and may name the server.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Failed(pub(crate) String);

impl From<&str> for Failed {
    fn from(message: &str) -> Self {
        Self(message.to_owned())
    }
}

pub(crate) type Reply = Result<Response, Failed>;

/// The office, or a fixture of it.
pub(crate) trait Api {
    fn request(&mut self, context: &Context, request: &Request) -> Reply;
}
