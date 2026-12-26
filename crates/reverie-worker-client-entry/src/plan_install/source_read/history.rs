use super::super::{
    Failure, Result,
    files::Files,
    generation::SourceGeneration,
    input::{Context, Conversation, Provider, Role, Source, relative},
    need,
};
use super::{
    args::{self, Generation},
    selected_generation,
};
use nix::{sys::stat::SFlag, unistd::geteuid};
use reverie_contracts::plan_install_receipt::placement::generation_name;
use std::path::{Path, PathBuf};

const HOME: &str = "/home/agent";
const HISTORY_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

pub(super) fn context(
    files: &mut Files,
    home: usize,
    account: &Path,
    provider: Provider,
    source: &args::Source,
    thread: &str,
) -> Result<Context> {
    let (history, instructions) = roles(provider);
    let (root, source) = match source {
        args::Source::Legacy(path) => legacy(files, home, provider, history, path.as_deref())?,
        args::Source::Account(identity) => {
            let root = files.root(account, geteuid().as_raw(), false)?;
            let actual = files.identity(root)?;
            need(
                actual.dev == identity.dev && actual.ino == identity.ino,
                "root-identity",
            )?;
            (
                root,
                Source::Intake {
                    dev: actual.dev.to_string(),
                    ino: actual.ino.to_string(),
                },
            )
        }
        args::Source::Generation(request) => generation(files, home, provider, history, request)?,
    };
    let mut search = Search {
        files,
        provider,
        thread,
        visited: 0,
        selected: None,
    };
    let directory = search.files.child(root, history.filename(), false, false)?;
    search.directory(directory, &mut vec![history.filename().to_owned()])?;
    let conversation = search
        .selected
        .ok_or_else(|| Failure::refused("conversation-missing"))?;
    let mut roles = vec![history];
    if matches!(source, Source::Home { .. }) && !files.absent(root, instructions.filename())? {
        files.hash_file(root, instructions.filename(), 1024 * 1024)?;
        roles.push(instructions);
    }
    let value = Context {
        source,
        roles,
        conversation: Some(conversation),
    };
    value.validate(provider).map_err(Failure::refused)?;
    Ok(value)
}

fn roles(provider: Provider) -> (Role, Role) {
    match provider {
        Provider::Anthropic => (Role::ClaudeProjects, Role::ClaudeInstructions),
        Provider::Openai => (Role::CodexSessions, Role::CodexInstructions),
    }
}

fn walk(files: &mut Files, mut root: usize, path: &[String]) -> Result<usize> {
    need(relative(path), "path")?;
    for part in path {
        root = files.child(root, part, false, false)?;
    }
    Ok(root)
}

fn home_source(files: &Files, root: usize, path: Vec<String>) -> Result<(usize, Source)> {
    let actual = files.identity(root)?;
    Ok((
        root,
        Source::Home {
            relative: path,
            dev: actual.dev.to_string(),
            ino: actual.ino.to_string(),
        },
    ))
}

fn legacy(
    files: &mut Files,
    home: usize,
    provider: Provider,
    history: Role,
    relative: Option<&[String]>,
) -> Result<(usize, Source)> {
    let path = relative
        .map(<[String]>::to_vec)
        .unwrap_or_else(|| vec![format!(".{}", provider.directory())]);
    let config = walk(files, home, &path)?;
    if files.kind(config, history.filename())? != SFlag::S_IFLNK {
        return home_source(files, config, path);
    }
    let target = files.link_target(config, history.filename())?;
    let path = linked_relative(&target, history)?;
    let root = walk(files, home, &path)?;
    home_source(files, root, path)
}

fn linked_relative(link: &Path, history: Role) -> Result<Vec<String>> {
    let target = link
        .to_str()
        .and_then(|link| link.strip_prefix("/home/agent/"))
        .ok_or_else(|| Failure::refused("history-link"))?;
    let mut parts = target.split('/').map(str::to_owned).collect::<Vec<_>>();
    need(
        parts.pop().as_deref() == Some(history.filename()) && relative(&parts),
        "history-link",
    )?;
    Ok(parts)
}

fn generation(
    files: &mut Files,
    home: usize,
    provider: Provider,
    role: Role,
    request: &Generation,
) -> Result<(usize, Source)> {
    let saved = selected_generation(files, home, provider, request)?;
    let source = &saved.material.context.source;
    match source {
        Source::Home { relative, dev, ino } => {
            let root = walk(files, home, relative)?;
            let actual = files.identity(root)?;
            need(
                actual.dev.to_string() == *dev && actual.ino.to_string() == *ino,
                "generation",
            )?;
            let target = PathBuf::from(HOME)
                .join(relative.join("/"))
                .join(role.filename());
            files.link_matches(saved.config, role.filename(), &target)?;
            require_retained_history(files, &saved, root, role)?;
            Ok((root, source.clone()))
        }
        Source::Intake { .. } => {
            require_retained_history(files, &saved, saved.config, role)?;
            staged_source(files, request, provider, saved.config)
        }
        Source::None => {
            need(
                saved.readback.roles.is_empty() && saved.readback.conversation_digest.is_none(),
                "generation",
            )?;
            staged_source(files, request, provider, saved.config)
        }
    }
}

fn staged_source(
    files: &Files,
    request: &Generation,
    provider: Provider,
    config: usize,
) -> Result<(usize, Source)> {
    home_source(
        files,
        config,
        vec![
            ".reverie".to_owned(),
            "plan-moves".to_owned(),
            request.operation.clone(),
            generation_name(&request.projection),
            provider.directory().to_owned(),
        ],
    )
}

fn require_retained_history(
    files: &mut Files,
    saved: &SourceGeneration,
    root: usize,
    role: Role,
) -> Result<()> {
    let directory = files.child(root, role.filename(), false, false)?;
    let actual = files.identity(directory)?;
    need(
        saved.readback.roles.iter().any(|row| {
            row.role == role
                && row.dev == actual.dev.to_string()
                && row.ino == actual.ino.to_string()
        }),
        "generation",
    )
}

struct Search<'a> {
    files: &'a mut Files,
    provider: Provider,
    thread: &'a str,
    visited: usize,
    selected: Option<Conversation>,
}

impl Search<'_> {
    fn directory(&mut self, directory: usize, path: &mut Vec<String>) -> Result<()> {
        self.visited += 1;
        need(
            path.len() <= 13 && self.visited <= 4096,
            "history-too-large",
        )?;
        for name in self.files.names(directory)? {
            match self.files.kind(directory, &name)? {
                SFlag::S_IFDIR => {
                    let child = self.files.child(directory, &name, false, false)?;
                    path.push(name);
                    self.directory(child, path)?;
                    path.pop();
                }
                SFlag::S_IFREG if self.matches(&name) => {
                    self.select(directory, &name, path)?;
                }
                _ => (),
            }
        }
        Ok(())
    }

    fn matches(&self, name: &str) -> bool {
        let Some(name) = name.strip_suffix(".jsonl") else {
            return false;
        };
        match self.provider {
            Provider::Anthropic => self.thread == name,
            Provider::Openai => name
                .strip_suffix(self.thread)
                .is_some_and(|prefix| prefix.ends_with('-')),
        }
    }

    fn select(&mut self, directory: usize, name: &str, path: &[String]) -> Result<()> {
        need(self.selected.is_none(), "conversation-ambiguous")?;
        let sha256 = self.files.hash_file(directory, name, HISTORY_LIMIT)?;
        let mut relative = path.to_vec();
        relative.push(name.to_owned());
        self.selected = Some(Conversation {
            native_id: self.thread.to_owned(),
            relative,
            sha256,
        });
        Ok(())
    }
}
