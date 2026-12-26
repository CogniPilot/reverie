//! Recover a display path from a legacy, lossy project directory name.
use std::{collections::HashMap, path::Path};

const COMPONENT_WINDOW: usize = 4;

pub(super) fn decode(project: &str, home: &str) -> String {
    let segments = project
        .strip_prefix('-')
        .unwrap_or(project)
        .split('-')
        .collect();
    let mut decoder = Decoder {
        segments,
        directories: HashMap::new(),
    };
    if let Some(path) = decoder.find(0, String::new()) {
        return path;
    }
    let path = decoder.fallback();
    if !path.is_empty() && Path::new(&path).exists() {
        path
    } else {
        home.to_owned()
    }
}

struct Decoder<'a> {
    segments: Vec<&'a str>,
    directories: HashMap<String, bool>,
}

impl Decoder<'_> {
    fn find(&mut self, index: usize, path: String) -> Option<String> {
        if index == self.segments.len() {
            return (!path.is_empty()).then_some(path);
        }
        for (next, name) in self.options(index, false) {
            let child = format!("{path}/{name}");
            if self.exists(&child)
                && let Some(found) = self.find(next, child)
            {
                return Some(found);
            }
        }
        None
    }

    fn fallback(&mut self) -> String {
        let mut index = 0;
        let mut path = String::new();
        while index < self.segments.len() {
            let found = self
                .options(index, true)
                .into_iter()
                .find_map(|(next, name)| {
                    let child = format!("{path}/{name}");
                    self.exists(&child).then_some((next, child))
                });
            if let Some((next, child)) = found {
                index = next;
                path = child;
                continue;
            }
            let segment = self.segments[index];
            if !segment.is_empty() {
                path.push('/');
                path.push_str(segment);
            } else if let Some(segment) = self.segments.get(index + 1) {
                path.push_str("/.");
                path.push_str(segment);
                index += 1;
            }
            index += 1;
        }
        path
    }

    fn exists(&mut self, path: &str) -> bool {
        if let Some(exists) = self.directories.get(path) {
            return *exists;
        }
        let exists = Path::new(path).is_dir();
        self.directories.insert(path.to_owned(), exists);
        exists
    }

    fn options(&self, index: usize, shortest: bool) -> Vec<(usize, String)> {
        let mut options = self.components(index, shortest, "");
        if self.segments[index].is_empty() && index + 1 < self.segments.len() {
            options.extend(self.components(index + 1, shortest, "."));
        }
        options
    }

    fn components(&self, index: usize, shortest: bool, prefix: &str) -> Vec<(usize, String)> {
        let end = (index + COMPONENT_WINDOW).min(self.segments.len());
        let mut boundaries: Vec<_> = (index + 1..=end).collect();
        if !shortest {
            boundaries.reverse();
        }
        boundaries
            .into_iter()
            .flat_map(|next| {
                names(&self.segments[index..next], shortest)
                    .into_iter()
                    .map(move |name| (next, format!("{prefix}{name}")))
            })
            .collect()
    }
}

fn names(parts: &[&str], underscore_first: bool) -> Vec<String> {
    let dashed = parts.join("-");
    let underscore = parts.join("_");
    let mut candidates = if underscore_first {
        vec![underscore, dashed.clone()]
    } else {
        vec![dashed.clone(), underscore]
    };
    let mut mixed = vec![parts[0].to_owned()];
    for part in &parts[1..] {
        mixed = mixed
            .into_iter()
            .flat_map(|prefix| {
                ['-', '_', '.'].map(|separator| format!("{prefix}{separator}{part}"))
            })
            .collect();
    }
    candidates.extend(
        mixed
            .into_iter()
            .filter(|name| name.contains('.') && encodes_as(name, &dashed)),
    );
    let mut unique = Vec::new();
    for name in candidates {
        if valid_component(&name) && !unique.contains(&name) {
            unique.push(name);
        }
    }
    unique
}

fn encodes_as(name: &str, key: &str) -> bool {
    name.encode_utf16()
        .map(|unit| {
            u8::try_from(unit)
                .ok()
                .filter(u8::is_ascii_alphanumeric)
                .unwrap_or(b'-')
        })
        .eq(key.bytes())
}

fn valid_component(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\'])
}
