//! Validate one operation and apply it to the current track under the Board revision.
use super::{
    CI_CONCLUSION, DIGEST, GATE_NAME, GATE_NOTE, GATE_STATE, HEAD_REF, PR, REVIEW_KIND, Record,
    SHA, SOURCE, Stamp, VERDICT, encode, parse_object, text,
};
use crate::{
    board_issues::BoardError,
    board_state::{
        access::IssueAccess,
        validation::{Field, Rule, TIME, label, optional, required, units},
    },
    js_json::{Object, Value},
};

type Result<T> = std::result::Result<T, BoardError>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Identify,
    Head,
    Review,
    Applied,
    Gate,
    Ci,
}

impl Kind {
    fn from_value(value: Option<&Value>) -> Result<Self> {
        let op = value
            .and_then(|value| units(value).ok())
            .map(String::from_utf16_lossy);
        match op.as_deref() {
            Some("identify") => Ok(Self::Identify),
            Some("head") => Ok(Self::Head),
            Some("review") => Ok(Self::Review),
            Some("applied") => Ok(Self::Applied),
            Some("gate") => Ok(Self::Gate),
            Some("ci") => Ok(Self::Ci),
            _ => Err(BoardError::new(400, "op: Unknown track operation")),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Identify => "identify",
            Self::Head => "head",
            Self::Review => "review",
            Self::Applied => "applied",
            Self::Gate => "gate",
            Self::Ci => "ci",
        }
    }

    fn schema(self) -> &'static [Field] {
        match self {
            Self::Identify => PR,
            Self::Head => &HEAD_INPUT,
            Self::Review => &REVIEW_INPUT,
            Self::Applied => &APPLIED_INPUT,
            Self::Gate => &GATE_INPUT,
            Self::Ci => &CI_INPUT,
        }
    }
}

const HEAD_INPUT: [Field; 4] = [
    required("sha", SHA),
    optional("branch", label(100)),
    optional("base", SHA),
    optional("seal", DIGEST),
];
const REVIEW_INPUT: [Field; 5] = [
    HEAD_REF,
    REVIEW_KIND,
    VERDICT,
    optional("bodySha256", DIGEST),
    SOURCE,
];
const APPLIED_INPUT: [Field; 2] = [HEAD_REF, required("bodySha256", DIGEST)];
const GATE_INPUT: [Field; 4] = [HEAD_REF, GATE_NAME, GATE_STATE, GATE_NOTE];
const CI_INPUT: [Field; 4] = [
    HEAD_REF,
    GATE_NAME,
    CI_CONCLUSION,
    optional("url", Rule::Custom(super::http_url)),
];

pub struct Command {
    kind: Kind,
    fields: Object,
    revision: Option<Value>,
}

impl Command {
    pub fn parse(wire: &str) -> Result<Self> {
        let invalid = || BoardError::new(400, "body: Invalid track fields");
        let mut input = if wire == "null" {
            Object::default()
        } else {
            parse_object(wire).map_err(|_| invalid())?
        };
        let revision = input
            .remove_named("ifRev")
            .map(check_revision)
            .transpose()?;
        let kind = Kind::from_value(input.get("op"))?;
        input.remove_named("op");
        let Value::Object(fields) = Rule::Object(kind.schema())
            .check(&Value::Object(input))
            .map_err(|error| BoardError::new(400, error.to_string()))?
        else {
            return Err(invalid());
        };
        Ok(Self {
            kind,
            fields,
            revision,
        })
    }

    pub fn fields(&self) -> String {
        encode(Value::Object(self.input()))
    }

    pub(in crate::board_state) fn input(&self) -> Object {
        let mut fields = Object::default();
        fields.set("op", text(self.kind.label()));
        for (name, value) in self.fields.entries() {
            fields.insert(name.clone(), value.clone());
        }
        if let Some(revision) = &self.revision {
            fields.set("ifRev", revision.clone());
        }
        fields
    }

    pub fn authorize(&self, observations: &str) -> Result<()> {
        self.admit(&IssueAccess::parse(observations)?)
    }

    pub(in crate::board_state) fn admit(&self, access: &IssueAccess) -> Result<()> {
        if self.kind == Kind::Review || access.can_manage() || access.is_assignee() {
            return Ok(());
        }
        Err(BoardError::new(
            403,
            "Only the card's owner or a board lead records heads, bodies and gates",
        ))
    }

    pub fn apply(&self, current: &str, observations: &str) -> Result<String> {
        let stamp = Stamp::parse(observations)?;
        self.apply_record(Record::parse(current)?, &stamp)
            .map(Record::into_json)
    }

    pub(in crate::board_state) fn apply_card(
        &self,
        prior: Option<Value>,
        by: &[u16],
        at: u64,
    ) -> Result<Value> {
        let stamp = Stamp::observed(by, at)?;
        let record = self.apply_record(Record::from_value(prior)?, &stamp)?;
        Ok(record.into_value())
    }

    fn apply_record(&self, mut track: Record, stamp: &Stamp) -> Result<Record> {
        match self.kind {
            Kind::Identify => track.identify(&self.fields)?,
            Kind::Head => track.add_head(&self.fields, stamp)?,
            Kind::Review => track.add_review(&self.fields, stamp)?,
            Kind::Applied => track.add_applied(&self.fields, stamp)?,
            Kind::Gate => track.set_gate(&self.fields, stamp)?,
            Kind::Ci => track.add_ci(&self.fields, stamp)?,
        }
        Ok(track)
    }
}

fn check_revision(value: Value) -> Result<Value> {
    TIME.check(&value)
        .map_err(|_| BoardError::new(400, "ifRev: Expected a nonnegative safe integer"))?;
    Ok(value)
}
