//! The existing main-state launch receipt for a saved local shell tab.
use crate::{
    error::{Result, StoreError, StoreFault, need},
    main_state::{self, SaveKind},
    office_settings::TerminalLimits,
    owner_stop::{OwnerStopJournal, valid_session},
    private_fs::random_uuid,
    terminal_receipts::input_hold,
};
use reverie_contracts::{
    js_json::{self, Object, Value},
    provider_launch::{
        LaunchScope, fingerprint,
        shell::Mark,
        state_edit::{self, Change, SavedProviderSession, SavedShellIntent},
    },
};
use std::{num::NonZeroU64, path::Path};

const CHANGED: StoreError = StoreError::Refused(StoreFault::Changed);

pub struct SavedShell {
    state: String,
    id: String,
    row: Object,
    owner: Option<Vec<u16>>,
    workspace: String,
    history: NonZeroU64,
}

pub struct LaunchIntent {
    shell: SavedShell,
    receipt: SavedShellIntent,
}

pub struct Prepared {
    base: String,
    intent: LaunchIntent,
}

impl SavedShell {
    pub fn read(root: &Path, id: &str) -> Result<Option<Self>> {
        let Some((state, saved)) = read(root, id)? else {
            return Ok(None);
        };
        need(!saved.launch_held, StoreFault::Changed)?;
        Self::load(root, id, state, saved.session).map(Some)
    }

    fn load(root: &Path, id: &str, state: String, row: Object) -> Result<Self> {
        need(eligible(&row) && clear_holds(root, id), StoreFault::Changed)?;
        let owner = match row.get("owner") {
            None | Some(Value::Null) => None,
            Some(Value::String(owner)) => Some(owner.clone()),
            _ => return Err(CHANGED),
        };
        let Some(Value::String(path)) = row.get("workingDir") else {
            return Err(CHANGED);
        };
        let workspace = String::from_utf16(path).map_err(|_| CHANGED)?;
        let history =
            NonZeroU64::new(u64::from(TerminalLimits::read(root)?.history_lines)).ok_or(CHANGED)?;
        Ok(Self {
            state,
            id: id.into(),
            row,
            owner,
            workspace,
            history,
        })
    }

    pub fn owner(&self) -> Option<&[u16]> {
        self.owner.as_deref()
    }
    pub fn workspace(&self) -> &str {
        &self.workspace
    }
    pub fn history(&self) -> NonZeroU64 {
        self.history
    }

    pub fn prepare(mut self, recipe: [u8; 32]) -> Result<Prepared> {
        let mut scope = Object::default();
        scope.set("sessionId", text(&self.id));
        scope.set(
            "owner",
            self.owner.clone().map_or(Value::Null, Value::String),
        );
        scope.set("mode", text("shell"));
        scope.set("workingDir", text(&self.workspace));
        scope.set("transport", text("local-mux"));
        let scope = LaunchScope::from_json(&encode(scope)).ok_or(CHANGED)?;
        let attempt = random_uuid()?;
        let wire = scope.intent(&attempt, &recipe);
        let selected = encode(self.row.clone());
        let staged = state_edit::project(
            &self.state,
            &self.id.encode_utf16().collect::<Vec<_>>(),
            None,
            Change::Launch {
                intent: &wire,
                snapshot: &selected,
            },
        )
        .map_err(|_| CHANGED)?;
        let base = std::mem::replace(&mut self.state, staged);
        Ok(Prepared {
            base,
            intent: LaunchIntent {
                shell: self,
                receipt: SavedShellIntent {
                    wire,
                    attempt,
                    recipe,
                },
            },
        })
    }
}

impl Prepared {
    pub fn intent(&self) -> &LaunchIntent {
        &self.intent
    }

    pub fn publish(self, root: &Path, current: impl FnOnce() -> bool) -> Result<LaunchIntent> {
        let shell = &self.intent.shell;
        main_state::publish(
            &root.join("state.json"),
            Some(self.base.as_bytes()),
            shell.state.as_bytes(),
            SaveKind::Acknowledged,
            || clear_holds(root, &shell.id) && current(),
        )?;
        Ok(self.intent)
    }
}

impl LaunchIntent {
    pub fn read(root: &Path, id: &str) -> Result<Option<Self>> {
        let Some((state, saved)) = read(root, id)? else {
            return Ok(None);
        };
        let Some(receipt) = saved.local_shell_intent else {
            return Ok(None);
        };
        let shell = SavedShell::load(root, id, state, saved.session)?;
        Ok(Some(Self { shell, receipt }))
    }

    pub fn scope(&self) -> &SavedShell {
        &self.shell
    }

    pub fn attempt(&self) -> &str {
        &self.receipt.attempt
    }

    /// Bind the original recipe and tab to the actual workspace, socket and base
    /// metadata binding. A later configuration change cannot inherit this proof.
    pub fn mark(
        &self,
        socket: &str,
        name: &str,
        workspace: &str,
        previous_pid: Option<i32>,
    ) -> Result<Mark> {
        let mut facts = Object::default();
        facts.set("purpose", text("local-shell-pane-v1"));
        facts.set("attempt", text(&self.receipt.attempt));
        facts.set(
            "recipe",
            Value::Array(
                self.receipt
                    .recipe
                    .iter()
                    .map(|byte| Value::Number(f64::from(*byte)))
                    .collect(),
            ),
        );
        facts.set("session", text(&self.shell.id));
        facts.set(
            "owner",
            self.shell.owner.clone().map_or(Value::Null, Value::String),
        );
        facts.set("savedDirectory", text(&self.shell.workspace));
        facts.set("directory", text(workspace));
        facts.set("socket", text(socket));
        facts.set("name", text(name));
        facts.set(
            "previousPid",
            previous_pid.map_or(Value::Null, |pid| Value::Number(f64::from(pid))),
        );
        Mark::new(
            &self.receipt.attempt,
            previous_pid,
            fingerprint(&encode(facts)),
        )
        .ok_or(CHANGED)
    }

    pub fn current(&self, root: &Path) -> bool {
        clear_holds(root, &self.shell.id)
            && main_state::read(root)
                .is_ok_and(|bytes| bytes.as_deref() == Some(self.shell.state.as_bytes()))
    }

    pub fn finish(&self, root: &Path, current: impl FnOnce() -> bool) -> Result<()> {
        let mut selected = self.shell.row.clone();
        selected.remove_named("paneExit");
        selected.set("status", text("idle"));
        self.retire(
            root,
            Change::RetireStarted {
                snapshot: &encode(selected),
            },
            || clear_holds(root, &self.shell.id) && current(),
        )
    }

    /// Use only when the holder never issued an effect or obtained its definite refusal.
    pub fn cancel(&self, root: &Path, current: impl FnOnce() -> bool) -> Result<()> {
        self.retire(root, Change::RetireUnused { restore: None }, current)
    }

    fn retire(
        &self,
        root: &Path,
        change: Change<'_>,
        current: impl FnOnce() -> bool,
    ) -> Result<()> {
        let next = state_edit::project(
            &self.shell.state,
            &self.shell.id.encode_utf16().collect::<Vec<_>>(),
            Some(&self.receipt.wire),
            change,
        )
        .map_err(|_| CHANGED)?;
        main_state::publish(
            &root.join("state.json"),
            Some(self.shell.state.as_bytes()),
            next.as_bytes(),
            SaveKind::Acknowledged,
            current,
        )
    }
}

fn read(root: &Path, id: &str) -> Result<Option<(String, SavedProviderSession)>> {
    need(valid_session(id), StoreFault::InvalidPath)?;
    let Some(bytes) = main_state::read(root)? else {
        return Ok(None);
    };
    let state = String::from_utf8(bytes).map_err(|_| CHANGED)?;
    let saved = state_edit::read_session(&state, &id.encode_utf16().collect::<Vec<_>>())
        .map_err(|_| CHANGED)?;
    Ok(saved.map(|saved| (state, saved)))
}

fn clear_holds(root: &Path, id: &str) -> bool {
    !OwnerStopJournal::new(root.join("owner-stops")).pending(id)
        && input_hold(root, id).is_ok_and(|hold| hold.pending.is_none())
}

fn eligible(row: &Object) -> bool {
    row.get("mode") == Some(&text("shell"))
        && ["remote", "docker"]
            .into_iter()
            .all(|field| matches!(row.get(field), None | Some(Value::Null)))
        && ["terminalInputHeld", "providerDispatchHeld"]
            .into_iter()
            .all(|field| {
                matches!(
                    row.get(field),
                    None | Some(Value::Bool(false) | Value::Null)
                )
            })
        && row.get("status") != Some(&text("stopped"))
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn encode(row: Object) -> String {
    let mut output = String::new();
    js_json::stringify(&Value::Object(row), &mut output);
    output
}
