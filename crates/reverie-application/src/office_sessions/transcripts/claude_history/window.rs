//! Extract the history projection from a bounded transcript window.
use super::preview;
use crate::office_sessions::transcripts::{
    observations::{equals, object, text},
    response_wire::named,
};
use reverie_contracts::js_json::{self, Object, Value};

const USER: &str = r#""type":"user""#;
const ASSISTANT: &str = r#""type":"assistant""#;
const SUMMARY: &str = r#""type":"summary""#;

#[derive(Default)]
pub(super) struct Window {
    pub conversation: bool,
    pub first_prompt: Option<Vec<u16>>,
    pub last_prompt: Option<Vec<u16>>,
    pub entrypoint: Option<Vec<u16>>,
    pub git: Git,
}

#[derive(Default)]
pub(super) struct Git {
    pub cwd: Option<Vec<u16>>,
    pub branch: Option<Vec<u16>>,
    pub worktree: Option<Vec<u16>>,
    pub repository: Option<Vec<u16>>,
}

impl Window {
    pub(super) fn read(bytes: &[u8]) -> Self {
        let mut view = Self::default();
        for line in String::from_utf8_lossy(bytes).split('\n') {
            let user = line.contains(USER);
            let message = user || line.contains(ASSISTANT);
            view.conversation |= message || line.contains(SUMMARY);
            let worktree = line.contains(r#""worktree-state""#);
            if !message && !worktree {
                continue;
            }
            let Ok(Value::Object(row)) = js_json::parse(line, 512) else {
                continue;
            };
            if worktree {
                view.git.worktree_record(&row);
            }
            if !message {
                continue;
            }
            if !worktree {
                view.git.message(&row);
            }
            view.observe_entrypoint(&row);
            if user
                && named(&row, "type", "user")
                && let Some(prompt) = preview::user(&row)
            {
                view.first_prompt.get_or_insert_with(|| prompt.clone());
                view.last_prompt = Some(prompt);
            }
        }
        view.git.infer_worktree();
        view
    }

    fn observe_entrypoint(&mut self, row: &Object) {
        if !named(row, "type", "user") && !named(row, "type", "assistant") {
            return;
        }
        if let Some(entrypoint) = text(row.get("entrypoint"))
            && (self.entrypoint.is_none() || equals(entrypoint, "cli"))
        {
            self.entrypoint = Some(entrypoint.to_vec());
        }
    }
}

impl Git {
    fn message(&mut self, row: &Object) {
        if let Some(cwd) = text(row.get("cwd")).filter(|value| !value.is_empty()) {
            prefer_first(&mut self.cwd, Some(cwd));
        }
        if let Some(branch) = text(row.get("gitBranch")).filter(|value| !value.is_empty()) {
            self.branch = Some(branch.to_vec());
        }
    }

    fn worktree_record(&mut self, row: &Object) {
        if let Some(worktree) = object(row.get("worktreeSession")) {
            prefer_first(&mut self.cwd, text(worktree.get("worktreePath")));
            prefer_first(&mut self.worktree, text(worktree.get("worktreeName")));
            prefer_first(&mut self.repository, text(worktree.get("originalCwd")));
        }
    }

    fn infer_worktree(&mut self) {
        if self.worktree.as_ref().is_some_and(|name| !name.is_empty()) {
            return;
        }
        let Some(cwd) = self.cwd.as_deref() else {
            return;
        };
        let slash = u16::from(b'/');
        let cwd = cwd.strip_suffix(&[slash]).unwrap_or(cwd);
        let segment: Vec<_> = "/.claude/worktrees/".encode_utf16().collect();
        if let Some(start) = cwd
            .windows(segment.len())
            .rposition(|units| units == segment)
        {
            let name = &cwd[start + segment.len()..];
            if !name.is_empty() && !name.contains(&slash) {
                self.worktree = Some(name.to_vec());
                prefer_first(&mut self.repository, Some(&cwd[..start]));
            }
        }
    }
}

fn prefer_first(value: &mut Option<Vec<u16>>, observed: Option<&[u16]>) {
    if value.as_ref().is_none_or(Vec::is_empty)
        && let Some(observed) = observed
    {
        *value = Some(observed.to_vec());
    }
}
