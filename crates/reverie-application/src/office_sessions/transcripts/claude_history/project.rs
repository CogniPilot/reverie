//! Recover a display path from a legacy, lossy project directory name.
use std::{collections::HashMap, fs, path::Path};

const COMPONENT_WINDOW: usize = 4;
// Only spend this budget when the bounded spelling guesses fail. A partial
// listing cannot establish the preferred spelling of a legacy directory.
const DIRECTORY_ENTRY_BUDGET: usize = 8192;

pub(super) fn decode(project: &str, home: &str) -> String {
    let segments = project
        .strip_prefix('-')
        .unwrap_or(project)
        .split('-')
        .collect();
    let mut decoder = Decoder {
        segments,
        directories: HashMap::new(),
        entries_left: DIRECTORY_ENTRY_BUDGET,
    };
    // The known home can itself contain any number of separators. Start at
    // that exact directory when its entire prefix matches the project key.
    if let Some(index) = home_boundary(project, home)
        && let Some(path) = decoder.find(index, home.to_owned())
    {
        return path;
    }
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
    entries_left: usize,
}

fn home_boundary(project: &str, home: &str) -> Option<usize> {
    if !home.starts_with('/') || home.ends_with('/') || !project.starts_with('-') {
        return None;
    }
    let prefix = project.get(..home.encode_utf16().count())?;
    (encodes_as(home, prefix) && project.as_bytes().get(prefix.len()) == Some(&b'-'))
        .then(|| prefix.bytes().filter(|byte| *byte == b'-').count())
}

impl Decoder<'_> {
    fn find(&mut self, index: usize, path: String) -> Option<String> {
        if index == self.segments.len() {
            return (!path.is_empty()).then_some(path);
        }
        let options = self.options(index, false);
        if let Some(found) = self.descend(&path, options) {
            return Some(found);
        }
        let longer = self.long_components(&path, index);
        self.descend(&path, longer)
    }

    fn descend(&mut self, path: &str, names: Vec<(usize, String)>) -> Option<String> {
        for (next, name) in names {
            let child = format!("{path}/{name}");
            if self.exists(&child)
                && let Some(found) = self.find(next, child)
            {
                return Some(found);
            }
        }
        None
    }

    // Generating all mixtures of dots, hyphens and underscores takes
    // exponential work. Match real names for the longer components instead.
    fn long_components(&mut self, parent: &str, index: usize) -> Vec<(usize, String)> {
        let remaining = &self.segments[index..];
        if remaining.len() <= COMPONENT_WINDOW || self.entries_left == 0 {
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(if parent.is_empty() { "/" } else { parent }) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in entries {
            if self.entries_left == 0 {
                return Vec::new();
            }
            self.entries_left -= 1;
            let Ok(entry) = entry else { return Vec::new() };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if let Some(width) = long_component(&name, remaining) {
                names.push((index + width, name));
            }
        }
        names.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        names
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

fn long_component(name: &str, remaining: &[&str]) -> Option<usize> {
    if !valid_component(name)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return None;
    }
    let width = name.split(['-', '_', '.']).count();
    if width <= COMPONENT_WINDOW || width > remaining.len() {
        return None;
    }
    encodes_as(name, &remaining[..width].join("-")).then_some(width)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_prefix_requires_a_component_boundary_and_counts_utf16_units() {
        let home = "/a-long.home_name-1";
        assert_eq!(home_boundary("-a-long-home-name-1--leaf", home), Some(5));
        assert_eq!(home_boundary("-a-long-home-name-10-leaf", home), None);
        assert_eq!(home_boundary("-a---b-leaf", "/a😀b"), None);
        assert_eq!(home_boundary("-a--b-leaf", "/a😀b"), Some(3));
        assert_eq!(home_boundary("-a--b-leaf", "a😀b"), None);
    }

    #[test]
    fn matches_only_existing_component_spellings_with_the_same_encoded_parts() {
        let parts = ["cache", "v1", "build", "2", "with", "dots", "leaf"];
        assert_eq!(
            long_component("cache.v1_build-2.with.dots", &parts),
            Some(6)
        );
        assert_eq!(long_component("cache.v1_build-2", &parts), None);
        assert_eq!(long_component("cache.v1_build-2.with.other", &parts), None);
        assert_eq!(long_component("cache.v1_build-2/with.dots", &parts), None);
        assert_eq!(long_component("..", &parts), None);
    }
}
