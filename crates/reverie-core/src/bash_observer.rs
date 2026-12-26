//! Accumulate file-viewing Bash commands and their terminal lifecycle.
mod grammar;
pub mod paths;
mod updates;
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
    expires_at: Option<f64>,
}

pub struct Observer {
    pub paths: Paths,
    pending: Vec<u16>,
    tools: IndexMap<String, Tool>,
    last_invocation: Option<String>,
    update_at: Option<f64>,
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
            update_at: None,
        }
    }

    pub fn feed(
        &mut self,
        chunk: &[u16],
        clean: bool,
        now: f64,
        monotonic: f64,
        next_id: impl Fn() -> Option<String>,
    ) -> Vec<Tool> {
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
            self.observe(line, clean, (now, monotonic), &next_id, &mut changes);
        }
        if !changes.is_empty() {
            self.schedule_update(monotonic);
        }
        changes
    }

    fn observe(
        &mut self,
        line: &[u16],
        clean: bool,
        clocks: (f64, f64),
        next_id: &impl Fn() -> Option<String>,
        changes: &mut Vec<Tool>,
    ) {
        let change = match grammar::read(line, clean, self.last_invocation.is_some()) {
            Line::Ignore => None,
            Line::Invocation(view) => self.begin(view, Source::Invocation, clocks, next_id),
            Line::Completion => self.finish(clocks.1),
            Line::Suggestion(view) => self.begin(view, Source::Suggestion, clocks, next_id),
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
                    changes.extend(self.begin(view, Source::Mention, clocks, next_id));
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
        (now, monotonic): (f64, f64),
        next_id: &impl Fn() -> Option<String>,
    ) -> Option<Tool> {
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
            expires_at: source.expiry().map(|delay| monotonic + f64::from(delay)),
        };
        self.tools.insert(id, tool.clone());
        Some(tool)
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

    fn finish(&mut self, monotonic: f64) -> Option<Tool> {
        let id = self.last_invocation.take()?;
        let tool = self.tools.get_mut(&id)?;
        if tool.complete {
            return None;
        }
        tool.complete = true;
        tool.expires_at = Some(monotonic + 2_000.0);
        Some(tool.clone())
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

    pub fn clear(&mut self) {
        self.pending.clear();
        self.tools.clear();
        self.last_invocation = None;
        self.update_at = None;
    }
}
