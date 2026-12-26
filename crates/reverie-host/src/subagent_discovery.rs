//! Discover Claude's flat and workflow-nested subagent directories.
pub mod notifications;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct Directory {
    pub path: PathBuf,
    pub project: String,
    pub session: String,
}

/// Visit the known transcript layout without reading transcript contents.
pub fn directories(root: &Path) -> io::Result<Vec<Directory>> {
    if fs::metadata(root).is_err() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for path in entries(root)?.into_iter().filter(|path| path.is_dir()) {
        project(&path, &mut found);
    }
    Ok(found)
}

/// List only transcript and metadata sidecar names in a selected subagent directory.
pub fn transcript_names(directory: &Path) -> io::Result<Vec<String>> {
    Ok(entries(directory)?
        .iter()
        .filter_map(|path| name(path).filter(|name| notifications::source_name(name)))
        .map(str::to_owned)
        .collect())
}

fn entries(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(root)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn name(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

fn project(path: &Path, found: &mut Vec<Directory>) {
    let Some(project) = name(path) else { return };
    for path in entries(path).unwrap_or_default() {
        session(&path, project, found);
    }
}

fn session(path: &Path, project: &str, found: &mut Vec<Directory>) {
    let Some(session) = name(path) else { return };
    let source = path.join("subagents");
    if !source.is_dir() {
        return;
    }
    let workflows = entries(&source.join("workflows")).unwrap_or_default();
    found.push(directory(source, project, session));
    found.extend(
        workflows
            .into_iter()
            .filter(|path| workflow(path))
            .map(|path| directory(path, project, session)),
    );
}

fn workflow(path: &Path) -> bool {
    name(path).is_some_and(|name| !name.ends_with(".jsonl") && !name.ends_with(".json"))
        && path.is_dir()
}

fn directory(path: PathBuf, project: &str, session: &str) -> Directory {
    Directory {
        path,
        project: project.to_owned(),
        session: session.to_owned(),
    }
}
