//! The fixed boxed Claude goal observation. Pane text stays in the laptop.
use super::BOUND;
use crate::{provider_usage::ScreenUsage, terminal_api::valid_input_fingerprint};
use reverie_core::assignment_goal::Indicator;
use serde::{Deserialize, Serialize};

const PURPOSE: &str = "reverie-boxed-goal-observation-v1";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation<'a> {
    version: u8,
    purpose: &'a str,
    goal: Goal,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<ScreenUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    idle: Option<IdleEvidence>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IdleEvidence {
    activity: String,
    background: bool,
}

impl IdleEvidence {
    pub fn new(activity: String, background: bool) -> Option<Self> {
        valid_input_fingerprint(&activity).then_some(Self {
            activity,
            background,
        })
    }

    pub fn background(&self) -> bool {
        self.background
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "lowercase", deny_unknown_fields)]
enum Goal {
    Unverified,
    Absent,
    Active {
        #[serde(rename = "maxAgeMs")]
        max_age_ms: Option<f64>,
    },
}

pub struct GoalObservation {
    indicator: Option<Indicator>,
    usage: Option<ScreenUsage>,
    idle: Option<IdleEvidence>,
}

impl GoalObservation {
    pub fn new(indicator: Indicator) -> Option<Self> {
        if let Indicator::Active {
            max_age_ms: Some(age),
        } = indicator
            && !(1.0..=9_007_199_254_740_991.0).contains(&age)
        {
            return None;
        }
        Some(Self {
            indicator: Some(indicator),
            usage: None,
            idle: None,
        })
    }

    pub fn indicator(&self) -> Option<Indicator> {
        self.indicator
    }

    pub fn with_usage(mut self, usage: ScreenUsage) -> Self {
        self.usage = Some(usage);
        self
    }

    pub fn usage(&self) -> Option<ScreenUsage> {
        self.usage
    }

    pub fn with_idle(mut self, idle: IdleEvidence) -> Self {
        if matches!(self.indicator, Some(Indicator::Active { .. })) {
            self.idle = Some(idle);
        }
        self
    }

    pub fn idle(&self) -> Option<&IdleEvidence> {
        self.idle.as_ref()
    }

    pub fn usage_only(usage: ScreenUsage) -> Self {
        Self {
            indicator: None,
            usage: Some(usage),
            idle: None,
        }
    }

    pub fn encode(&self) -> serde_json::Result<String> {
        let goal = match self.indicator {
            None => Goal::Unverified,
            Some(Indicator::Absent) => Goal::Absent,
            Some(Indicator::Active { max_age_ms }) => Goal::Active { max_age_ms },
        };
        serde_json::to_string(&Observation {
            version: 1,
            purpose: PURPOSE,
            goal,
            usage: self.usage,
            idle: self.idle.clone(),
        })
    }

    pub fn decode(wire: &[u8]) -> Option<Self> {
        if wire.len() > BOUND {
            return None;
        }
        let report: Observation<'_> = serde_json::from_slice(wire).ok()?;
        if report.version != 1 || report.purpose != PURPOSE {
            return None;
        }
        if report.idle.as_ref().is_some_and(|idle| {
            !valid_input_fingerprint(&idle.activity) || !matches!(report.goal, Goal::Active { .. })
        }) {
            return None;
        }
        let mut observation = Self::new(match report.goal {
            Goal::Unverified => return report.usage.map(Self::usage_only),
            Goal::Absent => Indicator::Absent,
            Goal::Active { max_age_ms } => Indicator::Active { max_age_ms },
        })?;
        observation.usage = report.usage;
        observation.idle = report.idle;
        Some(observation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_only_bounded_goal_state() {
        let valid = GoalObservation::new(Indicator::Active {
            max_age_ms: Some(180_000.0),
        })
        .unwrap();
        let wire = valid.encode().unwrap();
        assert_eq!(
            GoalObservation::decode(wire.as_bytes())
                .unwrap()
                .indicator(),
            valid.indicator()
        );
        assert!(GoalObservation::decode(wire.replace("180000.0", "-1").as_bytes()).is_none());
        assert!(
            GoalObservation::decode(wire.replace(PURPOSE, "reverie-boxed-wake-v1").as_bytes())
                .is_none()
        );
        let text = wire.replacen('{', r#"{"text":"private pane contents","#, 1);
        assert!(GoalObservation::decode(text.as_bytes()).is_none());
        assert!(!wire.contains("usage"));
        assert_eq!(
            GoalObservation::decode(wire.as_bytes()).unwrap().usage(),
            None
        );
    }

    #[test]
    fn billed_screen_can_be_observed_without_proving_goal_absence() {
        let observation = GoalObservation::usage_only(ScreenUsage::ExtraUsage);
        let wire = observation.encode().unwrap();
        let decoded = GoalObservation::decode(wire.as_bytes()).unwrap();
        assert!(decoded.indicator().is_none());
        assert_eq!(decoded.usage(), Some(ScreenUsage::ExtraUsage));
        assert!(
            GoalObservation::decode(wire.replace("extra-usage", "unbounded").as_bytes()).is_none()
        );
        let incomplete = wire.replace(r#","usage":"extra-usage""#, "");
        assert!(GoalObservation::decode(incomplete.as_bytes()).is_none());
    }

    #[test]
    fn idle_evidence_is_bounded_and_requires_an_active_goal() {
        let evidence = IdleEvidence::new("a".repeat(64), true).unwrap();
        let observation = GoalObservation::new(Indicator::Active {
            max_age_ms: Some(50.0),
        })
        .unwrap()
        .with_idle(evidence.clone());
        let wire = observation.encode().unwrap();
        assert_eq!(
            GoalObservation::decode(wire.as_bytes()).unwrap().idle(),
            Some(&evidence)
        );
        assert!(GoalObservation::decode(wire.replace("active", "absent").as_bytes()).is_none());
        assert!(
            GoalObservation::decode(wire.replace(&"a".repeat(64), "text").as_bytes()).is_none()
        );
    }
}
