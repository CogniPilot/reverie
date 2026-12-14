use super::{Action, Result};
use crate::{
    RequestMethod,
    board::write::{insert, insert_nonempty},
};
use clap::Args;
use reverie_contracts::board_decisions::{Command, Kind};
use serde_json::{Map, Value, json};

#[derive(Args)]
struct Notes {
    /// Selectable choice. Give 2–10 distinct values.
    #[arg(long = "option")]
    choices: Vec<String>,
    /// Recommend one of the selectable choices.
    #[arg(long)]
    recommend: Option<String>,
    /// Explain the recommendation.
    #[arg(long, requires = "recommend")]
    reason: Option<String>,
    /// Short question or summary.
    #[arg(long)]
    summary: Option<String>,
    /// State the cost of choosing differently.
    #[arg(long)]
    tradeoff: Option<String>,
}

#[derive(Args)]
pub(crate) struct Add {
    /// Question presented to the owner.
    #[arg(required = true, num_args = 1..)]
    text: Vec<String>,
    /// Supply a stable decision ID.
    #[arg(long)]
    id: Option<String>,
    /// Where the decision applies.
    #[arg(long)]
    r#where: Option<String>,
    #[command(flatten)]
    notes: Notes,
    /// Save only if the Board is still at this revision.
    #[arg(long, value_parser = clap::value_parser!(u64).range(..=9_007_199_254_740_991))]
    if_rev: Option<u64>,
}

#[derive(Args)]
pub(crate) struct Target {
    /// Exact decision ID.
    id: String,
    /// Save only if the Board is still at this revision.
    #[arg(long, value_parser = clap::value_parser!(u64).range(..=9_007_199_254_740_991))]
    if_rev: Option<u64>,
}

#[derive(Args)]
pub(crate) struct Update {
    #[command(flatten)]
    target: Target,
    #[command(flatten)]
    notes: Notes,
}

#[derive(Args)]
pub(crate) struct Choose {
    #[command(flatten)]
    target: Target,
    /// An exact option from the decision.
    option: String,
    /// The key returned by decision show for the card you reviewed.
    #[arg(long)]
    if_decision: String,
}

pub(super) struct Change<'a> {
    pub(super) method: RequestMethod,
    pub(super) target: Option<&'a str>,
    pub(super) suffix: &'static str,
    pub(super) command: Command,
}

impl Action {
    pub(super) fn change(&self) -> Result<Change<'_>> {
        match self {
            Self::Add(add) => add.change(),
            Self::Update(update) => {
                Change::new(Kind::Note, Some(&update.target), "", update.notes.body())
            }
            Self::Clear(target) => Change::new(Kind::Clear, Some(target), "/clear", Map::new()),
            Self::Choose(args) => Change::new(
                Kind::Choose,
                Some(&args.target),
                "/choose",
                Map::from_iter([
                    ("option".into(), json!(args.option)),
                    ("ifDecision".into(), json!(args.if_decision)),
                ]),
            ),
            Self::Show { .. } => Err("Use a decision write command.".into()),
        }
    }
}

impl Add {
    fn change(&self) -> Result<Change<'_>> {
        if self.notes.choices.is_empty() {
            return Err("Give 2–10 distinct choices by repeating --option.".into());
        }
        let mut body = self.notes.body();
        body.insert("text".into(), json!(self.text.join(" ")));
        insert(&mut body, "id", self.id.as_ref());
        insert(&mut body, "where", self.r#where.as_ref());
        insert(&mut body, "ifRev", self.if_rev);
        Change::new(Kind::Add, None, "", body)
    }
}

impl Notes {
    fn body(&self) -> Map<String, Value> {
        let mut body = Map::new();
        insert_nonempty(&mut body, "options", &self.choices);
        insert(&mut body, "summary", self.summary.as_ref());
        insert(&mut body, "tradeoff", self.tradeoff.as_ref());
        if let Some(option) = &self.recommend {
            body.insert(
                "recommendation".into(),
                json!({"option":option,"reason":self.reason.as_deref().unwrap_or("")}),
            );
        }
        body
    }
}

impl<'a> Change<'a> {
    fn new(
        kind: Kind,
        target: Option<&'a Target>,
        suffix: &'static str,
        mut body: Map<String, Value>,
    ) -> Result<Self> {
        insert(&mut body, "ifRev", target.and_then(|target| target.if_rev));
        let mut command = Command::for_kind(kind, &Value::Object(body).to_string())
            .map_err(|error| error.message)?;
        command
            .normalize_input_recommendation()
            .map_err(|error| error.message)?;
        let method = if kind == Kind::Note {
            RequestMethod::Patch
        } else {
            RequestMethod::Post
        };
        Ok(Self {
            method,
            target: target.map(|target| target.id.as_str()),
            suffix,
            command,
        })
    }
}
