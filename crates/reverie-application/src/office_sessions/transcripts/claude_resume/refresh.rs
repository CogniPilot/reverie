//! Execute a refresh against the account copies just admitted by the inspector.
mod files;
use super::{Copy, Decision, Root, changed_copy, transcript_leaf};
use files::{Changes, Stage, create_private, parent};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) fn apply<'a>(
    id: &[u16],
    root: &Root,
    newest: &'a Copy,
    copies: Vec<&'a Copy>,
    stamp: u64,
) -> io::Result<Decision<'a>> {
    let id = String::from_utf16_lossy(id);
    let leaf = transcript_leaf(&id).ok_or_else(changed_copy)?;
    let project = parent(&newest.path)?;
    let slug = project.file_name().ok_or_else(changed_copy)?;
    let destination = root.projects.join(slug).join(leaf);
    let update = if destination != newest.path {
        Some(Update::stage(
            &id,
            project,
            &root.projects,
            newest,
            &destination,
        )?)
    } else {
        None
    };
    newest.require_current()?;
    for copy in &copies {
        copy.require_current()?;
    }
    let mut changes = Changes::new(stamp);
    let result = publish(&mut changes, update.as_ref(), &destination, newest, copies);
    match result {
        Ok(set_aside) => Ok(Decision::Refreshed {
            refreshed: destination,
            set_aside,
        }),
        Err(error) => Err(changes.rollback(error)),
    }
}

struct Update {
    transcript: Stage,
    sidecars: Vec<(Stage, PathBuf)>,
    stale: Vec<PathBuf>,
}

impl Update {
    fn stage(
        id: &str,
        source_project: &Path,
        target_projects: &Path,
        newest: &Copy,
        destination: &Path,
    ) -> io::Result<Self> {
        let source = sidecars(parent(source_project)?, id)?;
        let target = sidecars(target_projects, id)?;
        let mut staged = Vec::with_capacity(source.len());
        for (slug, directory) in &source {
            let dest = target_projects.join(slug).join(id);
            create_private(parent(&dest)?)?;
            staged.push((Stage::tree(&dest, directory)?, dest));
        }
        let stale = target
            .into_iter()
            .filter_map(|(slug, path)| (!source.contains_key(&slug)).then_some(path))
            .collect();
        create_private(parent(destination)?)?;
        let mut original = newest.open()?;
        let permissions = fs::metadata(&newest.path)?.permissions();
        let transcript = Stage::file(destination, original.snapshot()?, newest.size, permissions)?;
        newest.require_current()?;
        Ok(Self {
            transcript,
            sidecars: staged,
            stale,
        })
    }
}

fn sidecars(root: &Path, id: &str) -> io::Result<BTreeMap<OsString, PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error),
    };
    let mut result = BTreeMap::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path().join(id);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {
                result.insert(entry.file_name(), path);
            }
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(result)
}

fn publish(
    changes: &mut Changes,
    update: Option<&Update>,
    destination: &Path,
    newest: &Copy,
    copies: Vec<&Copy>,
) -> io::Result<Vec<PathBuf>> {
    if let Some(update) = update {
        for (stage, path) in &update.sidecars {
            changes.install(stage, path)?;
        }
        for path in &update.stale {
            changes.set_aside(path)?;
        }
        newest.require_current()?;
        if let Some(previous) = copies.iter().find(|copy| copy.path == destination) {
            previous.require_current()?;
        } else {
            files::require_absent(destination)?;
        }
        changes.install(&update.transcript, destination)?;
    }
    let mut set_aside = Vec::new();
    for copy in copies.into_iter().filter(|copy| copy.path != destination) {
        copy.require_current()?;
        changes.set_aside(&copy.path)?;
        set_aside.push(copy.path.clone());
    }
    Ok(set_aside)
}
