//! Assemble an original STOP checkpoint from the immutable source in the journal.
use super::{
    CursorPublication, INVALID, Result, checkpoint, entry,
    evidence::{init, init_value, required, string, valid_digest},
    object, phase, require, same, source_stop, text,
};
use crate::js_json::{self, Object};
use reverie_core::{
    ids::{ContainerId, NativeOperationId},
    plan_move::source::{Init, StopIntent},
};

pub struct OriginalStop {
    cursor: Object,
    container: ContainerId,
    configuration: String,
    epoch: String,
    original: Option<Init>,
    intent: StopIntent,
}

impl OriginalStop {
    pub fn parse(wire: &str) -> Result<Self> {
        let cursor = object(wire)?;
        let source = required(required(&cursor, "seed")?, "source")?;
        let destination = required(required(source, "record")?, "destination")?;
        let container =
            ContainerId::parse(&text(destination, "containerId")).map_err(|_| INVALID)?;
        require(
            container.as_str() == text(required(source, "binding")?, "containerId"),
            INVALID,
        )?;
        let configuration = digest(destination, "configurationDigest")?;
        let observation = required(source, "observation")?;
        let original = match text(observation, "kind").as_str() {
            "running" => Some(init(required(observation, "init")?)?),
            "stopped" => None,
            _ => return Err(INVALID),
        };
        let epoch = epoch(&cursor)?;
        let mut stop = Self {
            cursor,
            container,
            configuration,
            epoch,
            original,
            intent: StopIntent::Unissued,
        };
        stop.read_intent()?;
        Ok(stop)
    }

    fn read_intent(&mut self) -> Result<()> {
        let Some(receipt) = entry(&self.cursor, "sourceStop")? else {
            return Ok(());
        };
        let original = init_value(self.original.as_ref());
        require(
            text(receipt, "sourceContainerId") == self.container.as_str()
                && text(receipt, "sourceConfigurationDigest") == self.configuration
                && same(receipt.get("sourceInit"), Some(&original)),
            INVALID,
        )?;
        self.intent = match phase(receipt).as_str() {
            "issued" if self.original.is_some() => StopIntent::Issued,
            "closed" => {
                digest(receipt, "terminalStateDigest")?;
                StopIntent::Closed
            }
            _ => return Err(INVALID),
        };
        self.epoch = epoch(receipt)?;
        Ok(())
    }

    pub fn container(&self) -> &ContainerId {
        &self.container
    }

    pub fn original(&self) -> Option<&Init> {
        self.original.as_ref()
    }

    pub fn intent(&self) -> StopIntent {
        self.intent
    }

    pub fn source_wires(&self) -> Result<(String, String)> {
        let source = required(required(&self.cursor, "seed")?, "source")?;
        let encode = |field| {
            required(source, field).map(|object| {
                let mut wire = String::new();
                js_json::stringify_object(object, &mut wire, false);
                wire
            })
        };
        Ok((encode("record")?, encode("binding")?))
    }

    pub fn issue(&mut self, init: &Init) -> Result<CursorPublication> {
        require(
            self.intent == StopIntent::Unissued && self.original() == Some(init),
            INVALID,
        )?;
        self.update(StopIntent::Issued, self.receipt("issued"))
    }

    pub fn close(&mut self, init: Option<&Init>, terminal: &str) -> Result<CursorPublication> {
        require(
            self.intent != StopIntent::Closed && self.original() == init && valid_digest(terminal),
            INVALID,
        )?;
        let mut receipt = self.receipt("closed");
        receipt.set("terminalStateDigest", string(terminal));
        self.update(StopIntent::Closed, receipt)
    }

    fn receipt(&self, phase: &str) -> Object {
        let mut receipt = Object::default();
        receipt.set("phase", string(phase));
        receipt.set("epoch", string(&self.epoch));
        receipt.set("sourceContainerId", string(self.container.as_str()));
        receipt.set("sourceConfigurationDigest", string(&self.configuration));
        receipt.set("sourceInit", init_value(self.original()));
        receipt
    }

    fn update(&mut self, intent: StopIntent, receipt: Object) -> Result<CursorPublication> {
        source_stop(entry(&self.cursor, "sourceStop")?, Some(&receipt))?;
        let change = checkpoint(&mut self.cursor, "sourceStop", receipt);
        self.intent = intent;
        Ok(change)
    }
}

fn epoch(row: &Object) -> Result<String> {
    let value = text(row, "epoch");
    NativeOperationId::parse(&value).map_err(|_| INVALID)?;
    Ok(value)
}

fn digest(row: &Object, key: &str) -> Result<String> {
    let value = text(row, key);
    require(valid_digest(&value), INVALID)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const FIRST: &str = "00000001-1111-4111-8111-111111111111";
    const RESUMED: &str = "00000002-1111-4111-8111-111111111111";

    fn cursor(observed: Value) -> Value {
        json!({
            "epoch": FIRST,
            "seed": {"source": {
                "observation": observed,
                "binding": {"containerId": "a".repeat(64)},
                "record": {"destination": {
                    "containerId": "a".repeat(64), "configurationDigest": "b".repeat(64)
                }}
            }}
        })
    }

    #[test]
    fn only_the_saved_init_can_be_issued_and_resume_keeps_that_receipt() {
        let before = cursor(json!({"kind":"running", "init":{"pid":19, "startTicks":"104"}}));
        let mut stop = OriginalStop::parse(&before.to_string()).unwrap();
        let mut init = stop.original().unwrap().clone();
        init.start_ticks = "105".into();
        assert!(stop.issue(&init).is_err());
        init.start_ticks = "104".into();
        let issued = stop.issue(&init).unwrap();
        assert_eq!(
            super::super::validate(&issued.before, &issued.after),
            Ok(())
        );
        let mut resumed: Value = serde_json::from_str(&issued.after).unwrap();
        resumed["epoch"] = json!(RESUMED);
        let mut stop = OriginalStop::parse(&resumed.to_string()).unwrap();
        assert_eq!(stop.intent(), StopIntent::Issued);
        assert!(stop.issue(&init).is_err());
        assert!(stop.close(None, &"c".repeat(64)).is_err());
        let closed = stop.close(Some(&init), &"c".repeat(64)).unwrap();
        assert_eq!(
            super::super::validate(&closed.before, &closed.after),
            Ok(())
        );
        let after: Value = serde_json::from_str(&closed.after).unwrap();
        assert_eq!(after["sourceStop"]["epoch"], FIRST);
        assert_eq!(after["sourceStop"]["sourceInit"]["pid"], 19);
        assert_eq!(after["epoch"], RESUMED);
    }

    #[test]
    fn an_already_stopped_original_has_no_init_and_cannot_earn_a_stop() {
        let mut before = cursor(json!({"kind":"stopped"}));
        let mut stop = OriginalStop::parse(&before.to_string()).unwrap();
        assert!(stop.close(None, "unknown").is_err());
        let closed = stop.close(None, &"c".repeat(64)).unwrap();
        let after: Value = serde_json::from_str(&closed.after).unwrap();
        assert!(after["sourceStop"]["sourceInit"].is_null());
        assert_eq!(
            after["sourceStop"]["sourceConfigurationDigest"],
            "b".repeat(64)
        );
        before["seed"]["source"]["binding"]["containerId"] = json!("d".repeat(64));
        assert!(OriginalStop::parse(&before.to_string()).is_err());
    }
}
