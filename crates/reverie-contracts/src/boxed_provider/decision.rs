//! The guest reports only known widget selections. A report cannot authorize input or recovery.
use serde::{Deserialize, Serialize};

const PURPOSE: &str = "reverie-boxed-decision-v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionSelection {
    Exit,
    ChangeLogin,
    Copy,
    GoBack,
    Continue,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Report<'a> {
    purpose: &'a str,
    selection: Option<DecisionSelection>,
}

impl DecisionSelection {
    pub fn argument(self) -> &'static str {
        match self {
            Self::Exit => "exit",
            Self::ChangeLogin => "change-login",
            Self::Copy => "copy",
            Self::GoBack => "go-back",
            Self::Continue => "continue",
        }
    }

    pub fn from_argument(value: &str) -> Option<Self> {
        match value {
            "exit" => Some(Self::Exit),
            "change-login" => Some(Self::ChangeLogin),
            "copy" => Some(Self::Copy),
            "go-back" => Some(Self::GoBack),
            "continue" => Some(Self::Continue),
            _ => None,
        }
    }

    pub fn from_widget(screen: &str, row: &str) -> Option<Self> {
        match (screen, row) {
            ("claude-cross-account-resume", "exitclaudecode") => Some(Self::Exit),
            ("claude-cross-account-resume", "changelogin") => Some(Self::ChangeLogin),
            ("claude-cross-account-resume", "copyto") => Some(Self::Copy),
            ("claude-cross-account-copy", "goback") => Some(Self::GoBack),
            ("claude-cross-account-copy", "continue") => Some(Self::Continue),
            _ => None,
        }
    }

    pub fn encode(selection: Option<Self>) -> serde_json::Result<String> {
        serde_json::to_string(&Report {
            purpose: PURPOSE,
            selection,
        })
    }

    pub fn decode(wire: &str) -> Option<Self> {
        if wire.len() > super::BOUND {
            return None;
        }
        let report: Report<'_> = serde_json::from_str(wire).ok()?;
        (report.purpose == PURPOSE)
            .then_some(report.selection)
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_row_of_its_own_widget_matches_the_guest_report() {
        let selection = DecisionSelection::from_widget("claude-cross-account-resume", "copyto");
        let encoded = DecisionSelection::encode(selection).unwrap();
        assert_eq!(
            DecisionSelection::decode(&encoded),
            Some(DecisionSelection::Copy)
        );
        assert_eq!(
            DecisionSelection::from_widget("claude-cross-account-copy", "copyto"),
            None
        );
        assert_eq!(
            DecisionSelection::decode(&encoded.replace("decision-v1", "wake-v1")),
            None
        );
        assert_eq!(
            DecisionSelection::decode(&encoded.replace("\"copy\"", "\"private\"")),
            None
        );
    }
}
