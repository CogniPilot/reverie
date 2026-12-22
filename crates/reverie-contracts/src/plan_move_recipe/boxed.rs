use super::*;
use crate::docker_worker_source::projected_recipe_digest;

pub(super) fn render(request: &Request<'_>, input: &Object, boxed: &Object) -> Result<Value> {
    let launch = request.launch(input, false)?;
    let target = prepare(request, input, boxed, &launch)?;
    require(
        boxed.get("expectedTemplateDigest").is_none()
            || is(boxed, "expectedTemplateDigest", &target.digest),
        "The selected target recipe changed",
    )?;
    let mut result = Object::default();
    result.set("saved", Value::Object(target.saved));
    result.set("recipe", target.recipe);
    result.set("templateDigest", string(&target.digest));
    Ok(Value::Object(result))
}

pub(super) fn reservation(
    request: &Request<'_>,
    input: &Object,
    boxed: &Object,
) -> Result<ReservationTemplate> {
    let launch = request.launch(input, false)?;
    require(
        stock_thread(request.registry, "targetThread", launch.provider).is_some(),
        "A qualified stock target protocol is required",
    )?;
    let target = prepare(request, input, boxed, &launch)?;
    Ok(ReservationTemplate {
        digest: target.digest,
        model: launch.provider.model(&target.saved).cloned(),
    })
}

struct Target {
    saved: Object,
    recipe: Value,
    digest: String,
}

fn prepare(
    request: &Request<'_>,
    input: &Object,
    boxed: &Object,
    launch: &Launch,
) -> Result<Target> {
    let profile = stock_thread(request.registry, "targetThread", launch.provider);
    let context = child(boxed, "context")?;
    let native = conversation(request, input, launch, context)?;
    let saved = saved_target(request, boxed, launch, profile, native)?;
    let recipe = runtime_recipe(&saved)?;
    let digest = projected_recipe_digest(recipe.clone(), profile);
    Ok(Target {
        saved,
        recipe,
        digest,
    })
}

fn conversation<'a>(
    request: &Request<'a>,
    input: &Object,
    launch: &Launch,
    context: &'a Object,
) -> Result<Option<&'a Value>> {
    let force = present(input, "forceBusy");
    match scalar(context, "kind").as_deref() {
        Some("resolved") => {
            let raw = context.get("nativeId").ok_or(INVALID)?;
            require(
                launch.same_provider || *raw == Value::Null,
                "A different provider cannot inherit a native identifier",
            )?;
            let native = Some(raw).filter(|value| truthy(value));
            require(
                !launch.same_provider || native.is_some() || force,
                "The closed source conversation is unconfirmed",
            )?;
            Ok(native)
        }
        Some("template") => {
            require(
                is(context, "sourceState", "running") || is(context, "sourceState", "stopped"),
                INVALID,
            )?;
            if !launch.same_provider {
                return Ok(None);
            }
            let native = stock_thread(request.registry, "sourceThread", launch.provider)
                .and_then(|profile| profile.read_from(request.source))
                .filter(|value| truthy(value));
            require(
                !is(context, "sourceState", "stopped") || native.is_some() || force,
                "The stopped source native conversation is unconfirmed",
            )?;
            Ok(native)
        }
        _ => Err(INVALID.into()),
    }
}

fn saved_target(
    request: &Request<'_>,
    boxed: &Object,
    launch: &Launch,
    thread: Option<Profile>,
    native: Option<&Value>,
) -> Result<Object> {
    let mut saved = Object::default();
    let id = boxed
        .get("sessionId")
        .filter(|value| matches!(value, Value::String(_)))
        .ok_or(INVALID)?;
    let at = boxed
        .get("at")
        .filter(|value| matches!(value, Value::Number(n) if n.is_finite()))
        .ok_or(INVALID)?;
    saved.set("id", id.clone());
    saved.set("pid", Value::Null);
    saved.set("status", string("stopped"));
    saved.set("currentTaskId", Value::Null);
    saved.set("createdAt", at.clone());
    saved.set("lastActivityAt", at.clone());
    copy(&mut saved, boxed, &["owner"]);
    copy(
        &mut saved,
        &launch.data,
        &[
            "workingDir",
            "name",
            "mode",
            "model",
            "effort",
            "advisorModel",
            "codexConfig",
        ],
    );
    if present(&launch.data, "subscriptionProfileId") {
        let profile = child(request.account, "profile")?;
        require(
            matches!(profile.get("id"), Some(Value::String(_)))
                && matches!(profile.get("label"), Some(Value::String(_))),
            INVALID,
        )?;
        let mut selected = Object::default();
        copy(&mut selected, profile, &["id", "label"]);
        selected.set("provider", string(launch.provider.name()));
        saved.set("subscriptionProfile", Value::Object(selected));
    }
    match launch.provider {
        Provider::Claude => {
            copy(&mut saved, request.policy, &["claudeMode", "allowedTools"]);
            if thread == Some(Profile::ConversationChain)
                && let Some(native) = native
            {
                saved.set("resumeSessionId", native.clone());
            }
        }
        Provider::Codex => update_codex(&mut saved, request.policy, thread, native)?,
    }
    if let Some(env) = launch.data.get("envOverrides") {
        saved.set("__envOverrides", env.clone());
    }
    Ok(saved)
}

fn update_codex(
    saved: &mut Object,
    policy: &Object,
    thread: Option<Profile>,
    native: Option<&Value>,
) -> Result<()> {
    let Some(Value::Object(config)) = saved.get_mut("codexConfig") else {
        return Err(INVALID.into());
    };
    if thread == Some(Profile::NestedResume)
        && let Some(native) = native
    {
        config.set("resumeSessionId", native.clone());
    }
    if config.get("dangerouslyBypassApprovals").is_none()
        && is(policy, "claudeMode", "dangerously-skip-permissions")
    {
        config.set("dangerouslyBypassApprovals", Value::Bool(true));
    }
    Ok(())
}

fn stock_thread(registry: &Object, key: &str, provider: Provider) -> Option<Profile> {
    Profile::from_name(&scalar(registry, key)?).filter(|profile| *profile == provider.thread())
}

fn runtime_recipe(saved: &Object) -> Result<Value> {
    require(present(saved, "workingDir"), INVALID)?;
    let mut recipe = Object::default();
    copy(
        &mut recipe,
        saved,
        &[
            "mode",
            "workingDir",
            "model",
            "effort",
            "subscriptionProfile",
        ],
    );
    let mut configs = Object::default();
    if let Some(config) = saved.get("codexConfig").and_then(object) {
        let mut public = Object::default();
        // The private launch can retain other supported runtime or UI options.
        copy(
            &mut public,
            config,
            &[
                "model",
                "reasoningEffort",
                "resumeSessionId",
                "dangerouslyBypassApprovals",
            ],
        );
        configs.set("codexConfig", Value::Object(public));
    }
    recipe.set("configs", Value::Object(configs));
    Ok(Value::Object(recipe))
}
