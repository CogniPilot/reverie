//! A scripted person, a scripted Office and a private directory for sign-in tests.
use super::{console::Console, flow::Refusal};
use crate::{OfficeRequest, ReadError, SessionReply};
use std::{
    collections::VecDeque,
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use zeroize::Zeroizing;

pub(super) const FIRST: &str = "reverie_owner=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(super) const SECOND: &str = "reverie_owner=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(super) const BASE: &str = "https://office.example/company";

/// Answers in the order the command asks for them.
pub(super) struct Script {
    pub(super) interactive: bool,
    answers: VecDeque<&'static str>,
    /// Each prompt, marked when the answer must stay hidden.
    pub(super) asked: Vec<String>,
    pub(super) notes: Vec<String>,
}

impl Script {
    pub(super) fn typed(answers: &[&'static str]) -> Self {
        Self {
            interactive: true,
            answers: answers.iter().copied().collect(),
            asked: Vec::new(),
            notes: Vec::new(),
        }
    }

    pub(super) fn piped(answers: &[&'static str]) -> Self {
        Self {
            interactive: false,
            ..Self::typed(answers)
        }
    }

    fn answer(&mut self, prompt: String) -> Result<&'static str, Refusal> {
        self.asked.push(prompt);
        self.answers
            .pop_front()
            .ok_or_else(|| Refusal::new("invalid_input", "no more input", 2))
    }
}

impl Console for Script {
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn line(&mut self, label: &str) -> Result<String, Refusal> {
        self.answer(label.to_owned()).map(str::to_owned)
    }

    fn secret(&mut self, label: &str) -> Result<Zeroizing<String>, Refusal> {
        self.answer(format!("hidden {label}"))
            .map(|answer| Zeroizing::new(answer.to_owned()))
    }

    fn note(&mut self, text: &str) {
        self.notes.push(text.to_owned());
    }
}

pub(super) struct Sent {
    pub(super) url: String,
    pub(super) origin: Option<String>,
    pub(super) cookie: Option<String>,
    pub(super) body: serde_json::Value,
}

/// Replies in order, and every request the command sent.
#[derive(Default)]
pub(super) struct Wire {
    replies: VecDeque<Result<SessionReply, ReadError>>,
    pub(super) sent: Vec<Sent>,
}

impl Wire {
    pub(super) fn reply(mut self, body: &str, cookies: &[&str]) -> Self {
        self.replies.push_back(Ok(SessionReply {
            body: body.to_owned(),
            cookies: cookies.iter().map(|cookie| (*cookie).to_owned()).collect(),
        }));
        self
    }

    pub(super) fn refuse(mut self, error: ReadError) -> Self {
        self.replies.push_back(Err(error));
        self
    }

    pub(super) fn send(&mut self, request: OfficeRequest<'_>) -> Result<SessionReply, ReadError> {
        let header = |name: &str| {
            let mut values = request.headers.iter().filter(|(key, _)| *key == name);
            let value = values.next().map(|(_, value)| value.clone());
            assert!(values.next().is_none(), "repeated {name}");
            value
        };
        assert_eq!(request.method, crate::RequestMethod::Post);
        self.sent.push(Sent {
            url: request.url.to_owned(),
            origin: header("Origin"),
            cookie: header("Cookie"),
            body: serde_json::from_str(request.body.expect("a JSON body")).unwrap(),
        });
        self.replies.pop_front().expect("an unexpected request")
    }
}

/// A private directory removed with the test.
pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    pub(super) fn create() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "reverie-office-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
