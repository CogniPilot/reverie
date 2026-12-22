//! Accumulate file-viewing Bash commands and their terminal lifecycle.
mod grammar;
pub mod paths;
use grammar::{Line, View};
use indexmap::IndexMap;
use paths::Paths;

const MAX_TOOLS: usize = 20;
const MAX_LINE_BUFFER: usize = 64 * 1024;
const NEWLINE: u16 = b'\n' as u16;

#[derive(Clone)]
pub struct Tool {
    pub id: String,
    pub command: Vec<u16>,
    pub paths: Vec<Vec<u16>>,
    pub timeout: Option<Vec<u16>>,
    pub started: f64,
    pub complete: bool,
}

pub struct Change {
    pub tool: Tool,
    pub expires_in_ms: Option<u32>,
}

pub struct Observer {
    pub paths: Paths,
    pending: Vec<u16>,
    tools: IndexMap<String, Tool>,
    last_invocation: Option<String>,
}

#[derive(PartialEq)]
enum Source {
    Invocation,
    Suggestion,
    Mention,
}

impl Source {
    fn expiry(&self) -> Option<u32> {
        match self {
            Self::Invocation => None,
            Self::Suggestion => Some(30_000),
            Self::Mention => Some(60_000),
        }
    }
}

impl Observer {
    pub fn new(working: Vec<u16>, home: Vec<u16>) -> Self {
        Self {
            paths: Paths::new(working, home),
            pending: Vec::new(),
            tools: IndexMap::new(),
            last_invocation: None,
        }
    }

    pub fn feed(
        &mut self,
        chunk: &[u16],
        clean: bool,
        now: f64,
        next_id: impl Fn() -> Option<String>,
    ) -> Vec<Change> {
        self.pending.extend_from_slice(chunk);
        if self.pending.len() > MAX_LINE_BUFFER {
            let midpoint = MAX_LINE_BUFFER / 2;
            let start = self.pending[..=midpoint]
                .iter()
                .rposition(|&unit| unit == NEWLINE)
                .filter(|&offset| offset > 0)
                .map_or(self.pending.len() - midpoint, |offset| offset + 1);
            self.pending.drain(..start);
        }
        let Some(end) = self.pending.iter().rposition(|&unit| unit == NEWLINE) else {
            return Vec::new();
        };
        let mut lines = self.pending.split_off(end + 1);
        std::mem::swap(&mut lines, &mut self.pending);
        let mut changes = Vec::new();
        for line in lines[..end].split(|&unit| unit == NEWLINE) {
            self.observe(line, clean, now, &next_id, &mut changes);
        }
        changes
    }

    fn observe(
        &mut self,
        line: &[u16],
        clean: bool,
        now: f64,
        next_id: &impl Fn() -> Option<String>,
        changes: &mut Vec<Change>,
    ) {
        let change = match grammar::read(line, clean, self.last_invocation.is_some()) {
            Line::Ignore => None,
            Line::Invocation(view) => self.begin(view, Source::Invocation, now, next_id),
            Line::Completion => self.finish(),
            Line::Suggestion(view) => self.begin(view, Source::Suggestion, now, next_id),
            Line::Mentions(paths) => {
                for path in paths {
                    let view = View {
                        command: "View: "
                            .encode_utf16()
                            .chain(path.iter().copied())
                            .collect(),
                        paths: vec![path],
                        timeout: None,
                    };
                    changes.extend(self.begin(view, Source::Mention, now, next_id));
                }
                None
            }
        };
        changes.extend(change);
    }

    fn begin(
        &mut self,
        mut view: View,
        source: Source,
        now: f64,
        next_id: &impl Fn() -> Option<String>,
    ) -> Option<Change> {
        view.paths = self.paths.deduplicate(view.paths);
        if view.paths.is_empty() || view.paths.iter().any(|path| self.tracks(path)) {
            return None;
        }
        let id = next_id()?;
        if source == Source::Invocation {
            self.evict_oldest();
            self.last_invocation = Some(id.clone());
        }
        let tool = Tool {
            id: id.clone(),
            command: view.command,
            paths: view.paths,
            timeout: view.timeout,
            started: now,
            complete: false,
        };
        self.tools.insert(id, tool.clone());
        Some(Change {
            tool,
            expires_in_ms: source.expiry(),
        })
    }

    fn evict_oldest(&mut self) {
        if self.tools.len() >= MAX_TOOLS
            && let Some((at, _)) = self
                .tools
                .values()
                .enumerate()
                .min_by(|(_, left), (_, right)| left.started.total_cmp(&right.started))
        {
            self.tools.shift_remove_index(at);
        }
    }

    fn finish(&mut self) -> Option<Change> {
        let id = self.last_invocation.take()?;
        let tool = self.tools.get_mut(&id)?;
        if tool.complete {
            return None;
        }
        tool.complete = true;
        Some(Change {
            tool: tool.clone(),
            expires_in_ms: Some(2_000),
        })
    }

    pub fn tracks(&self, path: &[u16]) -> bool {
        let normalized = self.paths.normalize(path);
        self.tracked()
            .any(|old| self.paths.normalize(old) == normalized)
    }

    pub fn tracked(&self) -> impl Iterator<Item = &[u16]> {
        self.tools
            .values()
            .filter(|tool| !tool.complete)
            .flat_map(|tool| tool.paths.iter().map(Vec::as_slice))
    }

    pub fn tools(&self) -> impl Iterator<Item = &Tool> {
        self.tools.values()
    }

    pub fn remove(&mut self, id: &str) {
        self.tools.shift_remove(id);
    }

    pub fn clear(&mut self) {
        self.pending.clear();
        self.tools.clear();
        self.last_invocation = None;
    }
}
