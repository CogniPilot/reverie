//! Join verified runtime observations and the approved provider recipe before
//! the journal's capacity and publication authority checks.
use super::*;
use crate::{
    docker_worker_credential::hex32, docker_worker_selection::valid_plan_start_ticks,
    plan_move_recipe::reservation_template, plan_move_status::AccountSelection,
    worker_image_switch::WorkerImageId,
};

const CHANGED: &str = "The Docker reservation changed the approved move";
const SOURCE_UNCONFIRMED: &str = "DOCKER_PLAN_SOURCE_UNCONFIRMED";

impl MoveIntent {
    /// Prepare the only seed for the approved intent and the caller's current
    /// source, account snapshot, image and stock registry observations.
    pub fn prepare_seed(
        &self,
        expected_digest: &str,
        evidence: &str,
        selected: &AccountSelection,
        snapshot_digest: &str,
    ) -> Result<String, String> {
        if self.digest != expected_digest
            || self.input.get("purpose").is_some()
            || self.input.get("resourceIntent").is_some()
            || self.input.get("resourceOwnerScope").is_some()
        {
            return Err(CHANGED.into());
        }
        let evidence = decode(evidence, MAX_JOURNAL_BYTES as usize).ok_or(CHANGED)?;
        let source = object(evidence.get("source")).ok_or(CHANGED)?;
        let recipe = object(evidence.get("recipe")).ok_or(CHANGED)?;
        let target = Target::parse(&evidence, source, &self.input, selected, snapshot_digest)?;
        let template =
            reservation_template(recipe, selected.recipe_data(), &self.input, &target.recipe)
                .map_err(|error| error.reason())?;
        let mut fields = target.fields;
        fields.set("templateDigest", text(&template.digest));
        if let Some(model) = template.model {
            fields.set("model", model);
        }
        self.seal_seed(source, &fields)
            .ok_or_else(|| CHANGED.into())
    }
}

struct Target {
    fields: Object,
    recipe: Object,
}

impl Target {
    fn parse(
        evidence: &Object,
        source: &Object,
        input: &Object,
        account: &AccountSelection,
        snapshot_digest: &str,
    ) -> Result<Self, &'static str> {
        let record = object(source.get("record")).ok_or(CHANGED)?;
        let binding = object(source.get("binding")).ok_or(CHANGED)?;
        let state = source_state(source)?;
        if !same_field(input, "toAccount", account.id()) || hex32(snapshot_digest).is_none() {
            return Err(CHANGED);
        }
        if input.get("fromAccount") == input.get("toAccount")
            && (input.get("forceBusy") != Some(&Value::Bool(true)) || state != "stopped")
        {
            return Err("A same-plan recovery requires a confirmed stopped Docker worker");
        }
        let identities = object(evidence.get("target")).ok_or(CHANGED)?;
        let mut fields = replacement_ids(identities)?;
        let worker_image = image(evidence, binding)?;
        let mut recipe = project(identities, &["sessionId", "at"]);
        if let Some(owner) = record.get("owner") {
            recipe.set("owner", owner.clone());
        }
        let mut context = Object::default();
        context.set("kind", text("template"));
        context.set("sourceState", text(state));
        recipe.set("context", Value::Object(context));
        fields.set("accountId", text(account.id()));
        fields.set("provider", text(account.provider().as_str()));
        fields.set("accountSnapshotDigest", text(snapshot_digest));
        fields.set("workerImage", Value::Object(worker_image));
        Ok(Self { fields, recipe })
    }
}

fn replacement_ids(target: &Object) -> Result<Object, &'static str> {
    let session = required_text(target, "sessionId", uuid)?;
    let operation = required_text(target, "operationId", uuid)?;
    let credential = required_text(target, "credentialId", uuid)?;
    if session == operation || session == credential || operation == credential {
        return Err(CHANGED);
    }
    let mut fields = Object::default();
    fields.set("sessionId", session);
    fields.set("operationId", operation);
    fields.set("credentialId", credential);
    Ok(fields)
}

fn image(evidence: &Object, binding: &Object) -> Result<Object, &'static str> {
    let image = object(evidence.get("workerImage")).ok_or(CHANGED)?;
    let source = required_text(image, "sourceImageId", |image| {
        WorkerImageId::parse(image).is_ok()
    })?;
    if Some(&source) != binding.get("imageId") {
        return Err(CHANGED);
    }
    required_text(image, "imageId", |image| {
        WorkerImageId::parse(image).is_ok()
    })?;
    required_text(image, "clientManifestDigest", |digest| {
        hex32(digest).is_some()
    })?;
    Ok(project(
        image,
        &["imageId", "sourceImageId", "clientManifestDigest"],
    ))
}

fn source_state(source: &Object) -> Result<&'static str, &'static str> {
    let observation = object(source.get("observation")).ok_or(SOURCE_UNCONFIRMED)?;
    if same_field(observation, "kind", "stopped") {
        required_text(observation, "terminalStateDigest", |digest| {
            hex32(digest).is_some()
        })
        .map_err(|_| SOURCE_UNCONFIRMED)?;
        return Ok("stopped");
    }
    if same_field(observation, "kind", "running") && observed_init(observation).is_some() {
        return Ok("running");
    }
    Err(SOURCE_UNCONFIRMED)
}

fn observed_init(observation: &Object) -> Option<()> {
    let init = object(observation.get("init"))?;
    let provider = object(observation.get("provider"))?;
    let Value::Number(pid) = init.get("pid")? else {
        return None;
    };
    if pid.fract() != 0.0 || !(1.0..=f64::from(i32::MAX)).contains(pid) {
        return None;
    }
    required_text(init, "startTicks", valid_plan_start_ticks).ok()?;
    (same_field(provider, "kind", "unobserved")
        || (same_field(provider, "kind", "observed")
            && required_text(provider, "viewDigest", |digest| hex32(digest).is_some()).is_ok()))
    .then_some(())
}

fn required_text(
    object: &Object,
    key: &str,
    valid: impl FnOnce(&str) -> bool,
) -> Result<Value, &'static str> {
    let Some(value @ Value::String(units)) = object.get(key) else {
        return Err(CHANGED);
    };
    if !String::from_utf16(units).is_ok_and(|text| valid(&text)) {
        return Err(CHANGED);
    }
    Ok(value.clone())
}

fn same_field(object: &Object, key: &str, expected: &str) -> bool {
    matches!(object.get(key), Some(Value::String(units)) if units.iter().copied().eq(expected.encode_utf16()))
}
