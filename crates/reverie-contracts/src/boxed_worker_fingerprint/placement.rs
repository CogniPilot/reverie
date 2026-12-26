//! Project the durable mounts and bounded attachment overlays for a new worker.
use super::{Inspection, Invalid, Mount, Value, equal, string, units};
use crate::js_json::Object;

impl Inspection {
    pub fn placement(&self) -> Result<Value, Invalid> {
        let mut mounts = self
            .retained_mounts()
            .map(Mount::placement)
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(Value::Object(host)) = self.row.get("HostConfig")
            && let Some(Value::Array(original)) = host.get("Mounts")
        {
            add_attachment_overlays(&mut mounts, original)?;
        }
        Ok(Value::Array(mounts))
    }
}

impl Mount {
    fn placement(&self) -> Result<Value, Invalid> {
        let source = if self.kind == "volume" {
            self.raw
                .get("Name")
                .filter(|value| units(Some(value)).is_some_and(|name| !name.is_empty()))
                .cloned()
                .ok_or(Invalid::VolumeIdentity)?
        } else {
            Value::String(self.source.clone())
        };
        let mut mount = Object::default();
        mount.set("Type", string(&self.kind));
        mount.set("Source", source);
        mount.set("Target", Value::String(self.destination.clone()));
        if !self.read_write {
            mount.set("ReadOnly", Value::Bool(true));
        }
        if self.kind == "bind"
            && let Some(propagation) = self.raw.get("Propagation")
            && units(Some(propagation)).is_some_and(|mode| !mode.is_empty())
        {
            mount.set(
                "BindOptions",
                super::fields([("Propagation", propagation.clone())]),
            );
        }
        Ok(Value::Object(mount))
    }
}

fn add_attachment_overlays(mounts: &mut Vec<Value>, original: &[Value]) -> Result<(), Invalid> {
    let overlays = original.iter().filter_map(|value| match value {
        Value::Object(fields)
            if units(fields.get("Type")).is_some_and(|kind| equal(kind, "tmpfs")) =>
        {
            Some(fields)
        }
        _ => None,
    });
    for (index, overlay) in overlays.enumerate() {
        if index == 2 || !attachment_overlay(overlay) {
            return Err(Invalid::AttachmentOverlay);
        }
        mounts.push(Value::Object(overlay.clone()));
    }
    Ok(())
}

fn attachment_overlay(overlay: &Object) -> bool {
    let Some(Value::Object(options)) = overlay.get("TmpfsOptions") else {
        return false;
    };
    let target = units(overlay.get("Target")).is_some_and(|target| {
        equal(target, "/workspace/attachments") || equal(target, "/reverie_workspace/attachments")
    });
    overlay.len() == 4
        && target
        && overlay.get("ReadOnly") == Some(&Value::Bool(true))
        && options.len() == 2
        && integer(options.get("SizeBytes"), 1.0, 16_777_216.0)
        && integer(options.get("Mode"), 0.0, 511.0)
}

fn integer(value: Option<&Value>, minimum: f64, maximum: f64) -> bool {
    matches!(value, Some(Value::Number(number)) if number.fract() == 0.0 && (minimum..=maximum).contains(number))
}
