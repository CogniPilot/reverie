//! Nested background tasks reported by the Claude transcript and terminal.
use crate::chat_message::WHITESPACE_PATTERN;
use indexmap::IndexMap;
use regex_lite::Regex;
use std::sync::LazyLock;

const MAX_COMPLETED: usize = 100;
type Text = Vec<u16>;

struct TerminalPatterns {
    launch: [Regex; 3],
    complete: [Regex; 3],
}

static TERMINAL: LazyLock<TerminalPatterns> = LazyLock::new(|| {
    let space = format!("[{WHITESPACE_PATTERN}]+");
    let launch = |verb: &str, kind: &str| {
        Regex::new(&format!("{verb}{space}([a-z0-9_]+){space}{kind}"))
            .expect("fixed terminal launch pattern")
    };
    let complete = |phrase: &str| {
        Regex::new(&phrase.replace(' ', &space)).expect("fixed terminal completion pattern")
    };
    TerminalPatterns {
        launch: [
            launch("launching", "agent"),
            launch("starting", "task"),
            launch("spawning", "agent"),
        ],
        complete: [
            complete("task completed"),
            complete("agent finished"),
            complete("background task done"),
        ],
    }
});

#[derive(Clone)]
pub struct Task {
    pub id: Text,
    pub parent: Option<Text>,
    pub description: Text,
    pub agent: Text,
    pub started: f64,
    pub children: Vec<Text>,
    pub result: Option<Finished>,
}

#[derive(Clone)]
pub struct Finished {
    pub at: f64,
    pub failed: bool,
    pub output: Option<Text>,
}

#[derive(Default)]
pub struct Stats {
    pub running: u32,
    pub completed: u32,
    pub failed: u32,
}

#[derive(Default)]
pub struct Tasks {
    tasks: IndexMap<Text, Task>,
    active: Vec<Text>,
}

impl Tasks {
    pub fn start(
        &mut self,
        id: Text,
        description: Option<Text>,
        prompt: Option<&[u16]>,
        agent: Option<Text>,
        now: f64,
    ) -> Task {
        let description = description
            .filter(|value| !value.is_empty())
            .or_else(|| {
                let prompt = prompt.filter(|value| !value.is_empty())?;
                Some(prompt[..prompt.len().min(50)].to_vec())
            })
            .unwrap_or_else(|| "Background task".encode_utf16().collect());
        let agent = agent
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "general".encode_utf16().collect());
        self.insert(id, description, agent, now)
    }

    fn insert(&mut self, id: Text, description: Text, agent: Text, started: f64) -> Task {
        let parent = self.active.last().cloned();
        let task = Task {
            id: id.clone(),
            parent: parent.clone(),
            description,
            agent,
            started,
            children: Vec::new(),
            result: None,
        };
        self.tasks.insert(id.clone(), task.clone());
        if let Some(task) = parent
            .as_ref()
            .and_then(|parent| self.tasks.get_mut(parent))
        {
            task.children.push(id.clone());
        }
        self.active.push(id);
        task
    }

    pub fn finish(&mut self, id: &[u16], result: Finished) -> Option<Task> {
        let finished = self.record_result(id, result)?;
        self.prune();
        Some(finished)
    }

    fn record_result(&mut self, id: &[u16], result: Finished) -> Option<Task> {
        let task = self.tasks.get_mut(id)?;
        task.result = Some(result);
        let finished = task.clone();
        if let Some(index) = self.active.iter().position(|candidate| candidate == id) {
            self.active.remove(index);
        }
        Some(finished)
    }

    fn prune(&mut self) {
        let mut finished: Vec<_> = self
            .tasks
            .values()
            .filter_map(|task| Some((task.id.clone(), task.result.as_ref()?.at)))
            .collect();
        if finished.len() <= MAX_COMPLETED {
            return;
        }
        finished.sort_by(|(_, left), (_, right)| left.total_cmp(right));
        let excess = finished.len() - MAX_COMPLETED;
        for (id, _) in finished.into_iter().take(excess) {
            let parent = self.tasks.shift_remove(&id).and_then(|task| task.parent);
            if let Some(task) = parent.and_then(|parent| self.tasks.get_mut(&parent))
                && let Some(index) = task.children.iter().position(|candidate| candidate == &id)
            {
                task.children.remove(index);
            }
        }
    }

    pub fn terminal(
        &mut self,
        text: &str,
        now: f64,
        next_id: impl Fn() -> Option<Text>,
    ) -> Vec<Task> {
        let text = text.to_ascii_lowercase();
        let mut events = Vec::new();
        for pattern in &TERMINAL.launch {
            let Some(agent) = pattern.captures(&text).and_then(|groups| groups.get(1)) else {
                continue;
            };
            let agent = agent.as_str();
            let kind: Text = agent.encode_utf16().collect();
            if !self
                .tasks
                .values()
                .any(|task| task.agent == kind && task.result.is_none())
                && let Some(id) = next_id()
            {
                events.push(self.insert(
                    id,
                    format!("{agent} agent").encode_utf16().collect(),
                    kind,
                    now,
                ));
            }
        }
        for pattern in &TERMINAL.complete {
            if pattern.is_match(&text)
                && let Some(task) = self.finish_latest_terminal(now)
            {
                events.push(task);
            }
        }
        events
    }

    fn finish_latest_terminal(&mut self, now: f64) -> Option<Task> {
        let id = self.active.last()?.clone();
        if self.tasks.get(&id)?.result.is_some() {
            return None;
        }
        self.record_result(
            &id,
            Finished {
                at: now,
                failed: false,
                output: None,
            },
        )
    }

    pub fn get(&self, id: &[u16]) -> Option<&Task> {
        self.tasks.get(id)
    }

    pub fn rows(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values()
    }

    pub fn stats(&self) -> Stats {
        let mut stats = Stats::default();
        for task in self.tasks.values() {
            match &task.result {
                None => stats.running += 1,
                Some(result) if result.failed => stats.failed += 1,
                Some(_) => stats.completed += 1,
            }
        }
        stats
    }

    pub fn clear(&mut self) {
        self.tasks.clear();
        self.active.clear();
    }
}
