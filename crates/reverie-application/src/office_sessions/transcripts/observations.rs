use reverie_contracts::js_json::{self, Object, Value};

#[derive(Debug, Eq, PartialEq)]
pub enum Observation {
    Complete,
    PlanMode,
    ToolStart(Vec<u16>),
    ToolEnd { tool: Vec<u16>, failed: bool },
    UserPrompt(Vec<u16>),
    ReadError(String),
}

#[derive(Default)]
pub(super) struct Turn {
    tool: Option<Vec<u16>>,
}

impl Turn {
    pub(super) fn consume(&mut self, line: &[u8], events: &mut Vec<Observation>) -> bool {
        let Ok(Value::Object(entry)) = js_json::parse(&String::from_utf8_lossy(line), 128) else {
            return false;
        };
        let content = object(entry.get("message")).and_then(|body| body.get("content"));
        let kind = text(entry.get("type")).unwrap_or_default();
        if equals(kind, "result") {
            self.tool = None;
            events.push(Observation::Complete);
        } else if equals(kind, "assistant") {
            self.assistant(content, events);
        } else if equals(kind, "user") {
            self.user(content, events);
        }
        true
    }

    fn assistant(&mut self, content: Option<&Value>, events: &mut Vec<Observation>) {
        let (text, plan_tool) = match content {
            Some(Value::Array(blocks)) => self.assistant_blocks(blocks, events),
            Some(Value::String(text)) => (text.clone(), false),
            _ => return,
        };
        if plan_tool || plan_text(&String::from_utf16_lossy(&text)) {
            events.push(Observation::PlanMode);
        }
    }

    fn assistant_blocks(
        &mut self,
        blocks: &[Value],
        events: &mut Vec<Observation>,
    ) -> (Vec<u16>, bool) {
        let mut content = Vec::new();
        let mut plan_tool = false;
        for block in blocks.iter().filter_map(|value| object(Some(value))) {
            let kind = text(block.get("type")).unwrap_or_default();
            if equals(kind, "tool_use") {
                plan_tool |= self.start_tool(block, events);
            } else if equals(kind, "tool_result") {
                self.end_tool(block, events);
            } else if equals(kind, "text") {
                append(&mut content, text(block.get("text")));
            }
        }
        (content, plan_tool)
    }

    fn user(&mut self, content: Option<&Value>, events: &mut Vec<Observation>) {
        let content = match content {
            Some(Value::Array(blocks)) => self.user_blocks(blocks, events),
            Some(Value::String(text)) => text.clone(),
            _ => return,
        };
        if content.iter().any(|unit| !blank(*unit)) {
            events.push(Observation::UserPrompt(content));
        }
    }

    fn user_blocks(&mut self, blocks: &[Value], events: &mut Vec<Observation>) -> Vec<u16> {
        let mut content = Vec::new();
        for block in blocks.iter().filter_map(|value| object(Some(value))) {
            let kind = text(block.get("type")).unwrap_or_default();
            if equals(kind, "tool_result") {
                self.end_tool(block, events);
            } else if equals(kind, "text") {
                append(&mut content, text(block.get("text")));
            }
        }
        content
    }

    fn start_tool(&mut self, block: &Object, events: &mut Vec<Observation>) -> bool {
        let Some(name) = text(block.get("name")).filter(|value| !value.is_empty()) else {
            return false;
        };
        self.tool = Some(name.to_vec());
        events.push(Observation::ToolStart(name.to_vec()));
        equals(name, "ExitPlanMode") || equals(name, "AskUserQuestion")
    }

    fn end_tool(&mut self, block: &Object, events: &mut Vec<Observation>) {
        if let Some(tool) = self.tool.take() {
            events.push(Observation::ToolEnd {
                tool,
                failed: block.get("is_error") == Some(&Value::Bool(true)),
            });
        }
    }
}

pub(super) fn object(value: Option<&Value>) -> Option<&Object> {
    match value {
        Some(Value::Object(object)) => Some(object),
        _ => None,
    }
}

pub(super) fn text(value: Option<&Value>) -> Option<&[u16]> {
    match value {
        Some(Value::String(units)) => Some(units),
        _ => None,
    }
}

pub(super) fn equals(value: &[u16], expected: &str) -> bool {
    value.iter().copied().eq(expected.encode_utf16())
}

pub(super) fn modified_ms(time: std::time::SystemTime) -> f64 {
    let millis = |elapsed: std::time::Duration| elapsed.as_secs_f64() * 1_000.0;
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or_else(|error| -millis(error.duration()), millis)
}

pub(super) fn jsonl_objects(bytes: &[u8]) -> impl Iterator<Item = Object> {
    bytes.split(|&byte| byte == b'\n').filter_map(|line| {
        match js_json::parse(&String::from_utf8_lossy(line), 512).ok()? {
            Value::Object(row) => Some(row),
            _ => None,
        }
    })
}

fn append(output: &mut Vec<u16>, input: Option<&[u16]>) {
    let Some(input) = input.filter(|input| !input.is_empty()) else {
        return;
    };
    if !output.is_empty() {
        output.push(u16::from(b' '));
    }
    output.extend_from_slice(input);
}

pub(super) fn blank(unit: u16) -> bool {
    matches!(
        unit,
        9..=13 | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f
            | 0x205f | 0x3000 | 0xfeff
    )
}

fn plan_text(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains("exitplanmode")
        || lower.contains("askuserquestion")
        || lower.contains("ready for user approval")
        || lower
            .split(['\r', '\n', '\u{2028}', '\u{2029}'])
            .any(|line| {
                line.split_once("approve")
                    .is_some_and(|(_, after)| after.contains("plan"))
            })
}
