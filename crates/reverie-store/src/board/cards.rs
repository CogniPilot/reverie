//! Audit and publish one Board command while holding the Board document lock.
use super::{
    DOCUMENT, MAX_BYTES, WAIT, check_requested_root, next_revision, notes, read_board, read_state,
};
use crate::{
    audit_line,
    error::{Result, StoreError, StoreFault, need},
    owner_account::office_identity::primary_issue_context,
    private_fs::{self, Directory},
};
use reverie_contracts::{
    board_decisions,
    board_issues::BoardError,
    board_state::{
        Author, State,
        cards::{CardFacts, Command, Prepared},
        decisions, entries,
        import::{
            Authority as ImportAuthority, Context as ImportContext, Plan as ImportPlan,
            Request as ImportRequest,
        },
        notes::{self as note_rules, Command as NoteCommand, Observed as NoteTarget},
    },
    js_json::Value,
};
use std::path::Path;

type Checked<T> = std::result::Result<T, BoardError>;
type WriteResult = Result<Checked<String>>;
const AUDIT_FILE: &str = "chatrooms.json.audit.jsonl";

pub fn structured_decision_writes(root: &Path) -> bool {
    crate::office_settings::read(root).is_ok_and(|settings| {
        settings.is_some_and(|settings| {
            settings.get("structuredDecisionWrites") == Some(&Value::Bool(true))
        })
    })
}

pub enum Change<'a> {
    Card(&'a Command),
    Decision(&'a board_decisions::Command),
    Entry(&'a entries::Command),
    Note(&'a NoteCommand),
    Import {
        request: &'a ImportRequest,
        structured: bool,
    },
}

/// Who asks for a Board change: the credential they hold, and what the committed records let
/// them do on the Board now. Both are read while the Board lock is held, before the audit line
/// is written and again after it, so a change is saved only for a caller who could still make it.
pub trait Writer {
    type Credential;
    /// The caller's credential, when the caller is still the one who was admitted.
    fn admit(&self) -> Option<Self::Credential>;
    fn live(&self, credential: &Self::Credential) -> bool;
    /// The caller as the committed company and chat records describe them now.
    fn author(&self, root: &Path) -> Result<Author>;
    /// What a caller is told whose credential ended while the change was being made.
    fn lost(&self) -> BoardError;
}

/// What a change's admission read besides its author, kept to ask the same question again.
enum Admitted {
    Card(CardFacts),
    Plain,
    Note(NoteTarget),
    Import(Box<ImportPlan>),
}

impl Change<'_> {
    pub fn needs_name(&self) -> bool {
        match self {
            Self::Card(command) => command.records_track(),
            Self::Decision(command) => command.records_recommendation(),
            Self::Entry(_) => false,
            Self::Note(command) => command.records_recommendation(),
            Self::Import { .. } => false,
        }
    }

    fn expected_revision(&self) -> Option<u64> {
        match self {
            Self::Card(command) => command.expected_revision(),
            Self::Decision(command) => command.expected_revision(),
            Self::Entry(command) => command.expected_revision(),
            Self::Note(command) => command.expected_revision(),
            Self::Import { request, .. } => request.expected_revision(),
        }
    }

    /// Admit `author` to this change of `state` and build the Board, receipt and audit line.
    fn prepare(
        &self,
        root: &Path,
        state: State,
        id: &str,
        author: &Author,
        at: u64,
        revision: u64,
    ) -> Checked<(Prepared, Admitted)> {
        match self {
            Self::Card(command) => {
                let facts = state.card_facts(id);
                let prepared = state.prepare_card(command, id, author, at, revision)?;
                Ok((prepared, Admitted::Card(facts)))
            }
            Self::Decision(command) => state
                .prepare_decision(command, id, author, at, revision)
                .map(|prepared| (prepared, Admitted::Plain)),
            Self::Entry(command) => state
                .prepare_entry(command, id, author, at, revision)
                .map(|prepared| (prepared, Admitted::Plain)),
            Self::Note(command) => {
                let target = notes::observe(root, command.target())?;
                let prepared = state.prepare_note(command, author, at, revision, &target)?;
                Ok((prepared, Admitted::Note(target)))
            }
            Self::Import {
                request,
                structured,
            } => {
                let plan = plan_import(root, request, *structured, author, at)?;
                let prepared = plan.prepare(state, author, at, revision)?;
                Ok((prepared, Admitted::Import(Box::new(plan))))
            }
        }
    }

    /// Ask the admission's question again for the author and the targets as they are now.
    fn readmit(&self, root: &Path, author: &Author, before: &Admitted) -> Checked<()> {
        match (self, before) {
            (Self::Card(command), Admitted::Card(facts)) => command.admit(author, facts),
            (Self::Decision(command), Admitted::Plain) => decisions::admit(command, author),
            (Self::Entry(command), Admitted::Plain) => entries::admit(command, author),
            (Self::Note(command), Admitted::Note(before)) => {
                let target = notes::observe(root, command.target())?;
                note_rules::admit(command.target(), author, &target, true)?;
                target.verify(before)
            }
            (Self::Import { structured, .. }, Admitted::Import(plan)) => plan.authorize(
                &import_context(root)?,
                &ImportAuthority::of(author, *structured),
            ),
            _ => Err(BoardError::unavailable()),
        }
    }

    fn id(&self, target: Option<&str>) -> Result<String> {
        let (prefix, custom) = match self {
            Self::Card(command) => (command.creates().then_some('i'), None),
            Self::Decision(command) => (command.creates().then_some('d'), command.requested_id()),
            Self::Entry(command) if command.kind().targets_collection() && target.is_none() => {
                return Ok(String::new());
            }
            Self::Entry(command) => (command.kind().id_prefix(), None),
            Self::Note(_) | Self::Import { .. } if target.is_none() => return Ok(String::new()),
            Self::Note(_) | Self::Import { .. } => {
                return Err(StoreError::Refused(StoreFault::InvalidPath));
            }
        };
        match (prefix, target, custom) {
            (Some(_), None, Some(id)) => Ok(id),
            (Some(prefix), None, None) => {
                let [a, b, c, d, ..] = private_fs::random_bytes()?;
                Ok(format!("{prefix}-{:08x}", u32::from_be_bytes([a, b, c, d])))
            }
            (None, Some(id), None) => Ok(id.to_owned()),
            _ => Err(StoreError::Refused(StoreFault::InvalidPath)),
        }
    }
}

/// Make one Board change for `writer`, whose credential and Board authority are checked
/// before the audit line is written and again before the Board is saved.
pub fn write_change<W: Writer>(
    root: &Path,
    change: Change<'_>,
    target: Option<&str>,
    at: u64,
    writer: &W,
) -> WriteResult {
    let canonical = root.canonicalize().map_err(StoreError::io)?;
    if let Change::Import {
        request,
        structured,
    } = &change
        && request.dry_run()
    {
        return preview_import(root, &canonical, request, *structured, at, writer);
    }
    let dir = Directory::open_owner_writable(&canonical)?;
    let id = change.id(target)?;
    DOCUMENT.transact(dir, WAIT, |dir, lock, attempted| {
        check_requested_root(root, &canonical)?;
        let current = DOCUMENT.load(dir)?;
        let state = match current.existing() {
            Some(raw) => read_state(raw)?,
            None => State::empty(),
        };
        let revision = match next_revision(state.rev(), change.expected_revision()) {
            Ok(revision) => revision,
            Err(error) => return Ok(Err(BoardError::new(409, error.to_string()))),
        };
        let author = writer.author(dir.path())?;
        let (prepared, admitted) =
            match change.prepare(dir.path(), state, &id, &author, at, revision) {
                Ok(prepared) => prepared,
                Err(error) => return Ok(Err(error)),
            };
        let bytes = prepared.draft.as_str().as_bytes();
        need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
        let Some(credential) = writer.admit().filter(|held| writer.live(held)) else {
            return Ok(Err(writer.lost()));
        };
        check_requested_root(root, &canonical)?;
        dir.check()?;
        if let Err(error) = change.readmit(dir.path(), &author, &admitted) {
            return Ok(Err(error));
        }
        let mut audit = prepared.audit;
        audit.push('\n');
        if audit_line::append(dir, AUDIT_FILE, audit.as_bytes()).is_err() {
            return Ok(Err(BoardError::new(
                500,
                "Could not write the audit line; nothing was changed",
            )));
        }
        if !writer.live(&credential) {
            return Ok(Err(writer.lost()));
        }
        let author = writer.author(dir.path())?;
        if let Err(error) = change.readmit(dir.path(), &author, &admitted) {
            return Ok(Err(error));
        }
        check_requested_root(root, &canonical)?;
        DOCUMENT.publish(dir, lock, &current, bytes, attempted)?;
        check_requested_root(root, &canonical)?;
        Ok(Ok(prepared.receipt))
    })
}

fn import_context(root: &Path) -> Checked<ImportContext> {
    let context = primary_issue_context(root).map_err(|_| BoardError::unavailable())?;
    ImportContext::parse(&context)
}

fn plan_import(
    root: &Path,
    request: &ImportRequest,
    structured: bool,
    author: &Author,
    at: u64,
) -> Checked<ImportPlan> {
    request.plan(
        import_context(root)?,
        &author.by,
        at,
        &ImportAuthority::of(author, structured),
    )
}

/// What an import would change, for a caller who could make it. Nothing is written.
fn preview_import<W: Writer>(
    root: &Path,
    canonical: &Path,
    request: &ImportRequest,
    structured: bool,
    at: u64,
    writer: &W,
) -> WriteResult {
    let Some(credential) = writer.admit().filter(|held| writer.live(held)) else {
        return Ok(Err(writer.lost()));
    };
    let author = writer.author(canonical)?;
    let state = read_board(canonical)?.unwrap_or_else(State::empty);
    let result = plan_import(canonical, request, structured, &author, at)
        .and_then(|plan| plan.preview(state));
    check_requested_root(root, canonical)?;
    Ok(if writer.live(&credential) {
        result
    } else {
        Err(writer.lost())
    })
}
