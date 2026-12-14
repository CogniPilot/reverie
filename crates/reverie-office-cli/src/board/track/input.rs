use super::{Action, Result};
use clap::{Args, builder::PossibleValuesParser};
use reverie_contracts::board_state::track::{
    CI_CONCLUSIONS, GATE_STATES, REVIEW_KINDS, REVIEW_VERDICTS,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::File, io, path::PathBuf};

#[derive(Args)]
pub(crate) struct Target {
    /// Exact Board card ID.
    pub(super) id: String,
    /// Save only if the Board is still at this revision.
    #[arg(long, value_parser = clap::value_parser!(u64).range(..=9_007_199_254_740_991))]
    pub(super) if_rev: Option<u64>,
}

#[derive(Args)]
pub(crate) struct Identify {
    #[command(flatten)]
    target: Target,
    /// Repository as OWNER/NAME.
    repository: String,
    /// Pull request number, optionally prefixed by #.
    number: String,
}

#[derive(Args)]
pub(crate) struct Head {
    #[command(flatten)]
    target: Target,
    /// New commit ID.
    sha: String,
    /// Branch that carries the head.
    #[arg(long)]
    branch: Option<String>,
    /// Commit used as the gate base.
    #[arg(long)]
    base: Option<String>,
    /// SHA-256 of the sealed packet's SHA256SUMS.
    #[arg(long)]
    seal: Option<String>,
}

#[derive(Args)]
struct Body {
    /// Hash the exact PR body file.
    #[arg(long, conflicts_with = "body_sha")]
    body_file: Option<PathBuf>,
    /// SHA-256 of the exact PR body as 64 lowercase hex characters.
    #[arg(long)]
    body_sha: Option<String>,
}

#[derive(Args)]
pub(crate) struct Review {
    #[command(flatten)]
    target: Target,
    /// Current PR head.
    head: String,
    #[arg(long, value_parser = PossibleValuesParser::new(REVIEW_KINDS.iter().copied()))]
    kind: String,
    #[arg(long, ignore_case = true, value_parser = PossibleValuesParser::new(REVIEW_VERDICTS.iter().copied()))]
    verdict: String,
    #[command(flatten)]
    body: Body,
    /// Chat source in ROOM:MESSAGE_ID form.
    #[arg(long)]
    from: Option<String>,
}

#[derive(Args)]
pub(crate) struct Applied {
    #[command(flatten)]
    target: Target,
    /// Current PR head.
    head: String,
    #[command(flatten)]
    body: Body,
}

#[derive(Args)]
pub(crate) struct Gate {
    #[command(flatten)]
    target: Target,
    head: String,
    name: String,
    #[arg(long, value_parser = PossibleValuesParser::new(GATE_STATES.iter().copied()))]
    state: String,
    /// Evidence for the gate state.
    #[arg(long)]
    note: Option<String>,
}

#[derive(Args)]
pub(crate) struct Ci {
    #[command(flatten)]
    target: Target,
    head: String,
    name: String,
    #[arg(long, value_parser = PossibleValuesParser::new(CI_CONCLUSIONS.iter().copied()))]
    conclusion: String,
    /// URL of the observed run.
    #[arg(long)]
    url: Option<String>,
}

pub(super) struct Change<'a> {
    pub(super) target: &'a Target,
    pub(super) body: Value,
    pub(super) source: Option<&'a str>,
}

impl Action {
    pub(super) fn change(&self) -> Result<Change<'_>> {
        let (target, body) = match self {
            Self::Show { .. } => return Err("Use a PR tracking write command".into()),
            Self::Identify(args) => (&args.target, args.body()?),
            Self::Head(args) => (&args.target, args.body()),
            Self::Review(args) => return args.change(),
            Self::Applied(args) => (
                &args.target,
                json!({"op":"applied","head":args.head.to_ascii_lowercase(),"bodySha256":args.body.digest()?}),
            ),
            Self::Gate(args) => (&args.target, args.body()),
            Self::Ci(args) => (&args.target, args.body()),
        };
        Ok(Change {
            target,
            body,
            source: None,
        })
    }
}

impl Identify {
    fn body(&self) -> Result<Value> {
        let number = self
            .number
            .strip_prefix('#')
            .unwrap_or(&self.number)
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=9_007_199_254_740_991).contains(n))
            .ok_or("The pull request number is a positive integer")?;
        Ok(json!({"op":"identify","repository":self.repository,"number":number}))
    }
}

impl Head {
    fn body(&self) -> Value {
        let mut body = json!({"op":"head","sha":self.sha.to_ascii_lowercase()});
        optional(&mut body, "branch", self.branch.as_deref());
        let base = self.base.as_ref().map(|base| base.to_ascii_lowercase());
        optional(&mut body, "base", base.as_deref());
        optional(&mut body, "seal", self.seal.as_deref());
        body
    }
}

impl Review {
    fn change(&self) -> Result<Change<'_>> {
        let mut body = json!({"op":"review","head":self.head.to_ascii_lowercase(),"kind":self.kind,"verdict":self.verdict.to_ascii_uppercase()});
        if self.kind == "text" {
            body["bodySha256"] = json!(self.body.digest()?);
        } else if self.body.body_file.is_some() || self.body.body_sha.is_some() {
            return Err("A source review takes no body".into());
        }
        Ok(Change {
            target: &self.target,
            body,
            source: self.from.as_deref(),
        })
    }
}

impl Body {
    fn digest(&self) -> Result<String> {
        match (&self.body_file, &self.body_sha) {
            (None, Some(digest)) => Ok(digest.to_owned()),
            (Some(file), None) => {
                let mut file = File::open(file)
                    .map_err(|error| format!("Cannot read --body-file: {error}"))?;
                let mut digest = Sha256::new();
                io::copy(&mut file, &mut digest)
                    .map_err(|error| format!("Cannot hash --body-file: {error}"))?;
                Ok(format!("{:x}", digest.finalize()))
            }
            _ => Err("Give exactly one of --body-file and --body-sha".into()),
        }
    }
}

impl Gate {
    fn body(&self) -> Value {
        let mut body = json!({"op":"gate","head":self.head.to_ascii_lowercase(),"name":self.name,"state":self.state});
        optional(&mut body, "note", self.note.as_deref());
        body
    }
}

impl Ci {
    fn body(&self) -> Value {
        let mut body = json!({"op":"ci","head":self.head.to_ascii_lowercase(),"name":self.name,"conclusion":self.conclusion});
        optional(&mut body, "url", self.url.as_deref());
        body
    }
}

fn optional(body: &mut Value, key: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        body[key] = json!(value);
    }
}
