//! Resolve one primary owner's current plan source from the installed stores.
use super::{
    CompanyWorkers, Holds, OwnerStopJournal, Path, ProfileSessionId, RawValue, Result, Session,
    SourceHolds, SourceObservation, StockProvider, boxed_recovery, invalid, read_company,
    selected_session, stock_provider, terminal_receipts,
};
use crate::plan_allocations::{object, session_selection};
use reverie_contracts::{
    docker_worker_selection::{PlanMoveSource, RecordImage},
    js_json::{self, Object, Value},
    plan_move_status::PreviewInput,
    subscription_profiles_v1::{PlanSelection, Provider},
};

pub fn published_laptop_images(root: &Path) -> Result<Vec<RecordImage>> {
    let Some(company) = read_company::<Box<RawValue>>(root)? else {
        return Ok(Vec::new());
    };
    let directory = CompanyWorkers::parse(company.get()).map_err(|_| invalid())?;
    Ok(directory.laptop_images())
}

#[derive(PartialEq, Eq)]
pub struct PlanPreviewSource {
    pub worker: PlanMoveSource,
    pub selection: PlanSelection,
    pub provider: Provider,
    pub mode: String,
    pub name: String,
    pub model: Option<String>,
}

pub fn plan_preview_source(root: &Path, input: &PreviewInput) -> Result<Option<PlanPreviewSource>> {
    if ProfileSessionId::parse(&input.session_id).is_err() {
        return Ok(None);
    }
    let Some(company) = read_company::<Box<RawValue>>(root)? else {
        return Ok(None);
    };
    let directory = CompanyWorkers::parse(company.get()).map_err(|_| invalid())?;
    let holds: Holds = serde_json::from_str(company.get()).map_err(|_| invalid())?;
    let held = holds
        .employee_recovery_operations
        .iter()
        .any(|row| row.holds(&input.employee_id))
        || OwnerStopJournal::new(root.join("owner-stops")).pending(&input.session_id)
        || boxed_recovery::input_held(root, &input.session_id)
        || terminal_receipts::input_hold(root, &input.session_id)?
            .pending
            .is_some();
    if held {
        return Ok(None);
    }
    let Some(wire) = selected_session(root, &input.session_id)? else {
        return Ok(None);
    };
    let session: Session = serde_json::from_str(&wire).map_err(|_| invalid())?;
    let Some(provider) = stock_provider(root, session.mode())? else {
        return Ok(None);
    };
    let Some(details) = Details::read(&wire, provider) else {
        return Ok(None);
    };
    let source = directory.plan_move_source(
        &input.employee_id,
        &input.session_id,
        session.mode(),
        SourceHolds {
            recovery_available: true,
            stop_pending: false,
        },
        SourceObservation {
            saved: wire,
            protocol: provider.protocol(),
        },
    );
    Ok(source.and_then(|worker| details.bind(&session, worker)))
}

struct Details {
    selection: PlanSelection,
    provider: Provider,
    name: Option<String>,
    model: Option<String>,
}

impl Details {
    fn read(wire: &str, stock: StockProvider) -> Option<Self> {
        let Value::Object(saved) = js_json::parse_unique(wire, 128).ok()? else {
            return None;
        };
        if !matches!(saved.get("customModel"), None | Some(Value::Null)) {
            return None;
        }
        let (provider, model) = match stock {
            StockProvider::Claude => (Provider::Anthropic, saved.get("model")),
            StockProvider::Codex => (
                Provider::Openai,
                object(saved.get("codexConfig")).and_then(|value| value.get("model")),
            ),
            StockProvider::OpenCode => return None,
        };
        Some(Self {
            selection: selection(&saved, provider)?,
            provider,
            name: wire_text(saved.get("name")),
            model: wire_text(model),
        })
    }

    fn bind(self, session: &Session, worker: PlanMoveSource) -> Option<PlanPreviewSource> {
        if !session.binds(&worker.worker, worker.namespace) {
            return None;
        }
        Some(PlanPreviewSource {
            name: self.name.or_else(|| worker.name.clone())?,
            worker,
            mode: session.mode().to_owned(),
            selection: self.selection,
            provider: self.provider,
            model: self.model,
        })
    }
}

fn selection(saved: &Object, provider: Provider) -> Option<PlanSelection> {
    let env = match saved.get("__envOverrides") {
        None => None,
        Some(Value::Object(env))
            if env
                .entries()
                .iter()
                .all(|(_, value)| matches!(value, Value::String(_))) =>
        {
            Some(env)
        }
        _ => return None,
    };
    Some(session_selection(saved, env, Some(provider)))
}

fn wire_text(value: Option<&Value>) -> Option<String> {
    let Some(Value::String(units)) = value else {
        return None;
    };
    let mut wire = String::new();
    js_json::quote(&mut wire, units);
    Some(wire)
}
