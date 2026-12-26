use super::{
    INVALID, Object, Result, Value, fields_equal, integer, items, kept, phase, require, same,
    same_object, text,
};

const ATTEMPT_LIMIT: u64 = 9;

pub(super) fn validate(before: &Object, after: &Object) -> Result<()> {
    let before = rows(before)?;
    let after = rows(after)?;
    for prior in &before {
        let next = after
            .iter()
            .find(|next| fields_equal(prior, next, &["role"]));
        require(
            next.is_some_and(|next| same_object(prior, next, &[]) || allowed(Some(prior), next)),
            "Docker plan native task changed",
        )?;
    }
    for next in after {
        require(
            phase(next) == "create-issued"
                || before
                    .iter()
                    .any(|prior| fields_equal(prior, next, &["role"])),
            "Docker plan native task requires its original intent",
        )?;
    }
    Ok(())
}

fn rows(row: &Object) -> Result<Vec<&Object>> {
    items(row, "tasks")?
        .iter()
        .map(|value| match value {
            Value::Object(value) => Ok(value),
            _ => Err(INVALID),
        })
        .collect()
}

pub(super) fn allowed(before: Option<&Object>, after: &Object) -> bool {
    let next = phase(after);
    let Some(before) = before else {
        return next == "create-issued" && after.get("attempt").is_none();
    };
    if !fields_equal(before, after, &["role"]) {
        return false;
    }
    let old = phase(before);
    let role = text(before, "role");
    if old == "failed" {
        return next == "create-issued" && next_attempt(before, after, &role);
    }
    if !same_attempt(before, after, &next) || (next == "failed" && !may_fail(&role)) {
        return false;
    }
    matches!(
        (old.as_str(), next.as_str()),
        ("create-issued", "created")
            | ("created", "start-issued" | "running")
            | ("start-issued", "running" | "completed" | "failed")
            | ("running", "completed" | "failed")
    )
}

fn same_attempt(before: &Object, after: &Object, phase: &str) -> bool {
    let old_attempt = before.get("attempt");
    let next_attempt = after.get("attempt");
    fields_equal(before, after, &["name", "imageId", "configurationDigest"])
        && kept(before, after, "containerId")
        && if phase == "completed" {
            next_attempt.is_none()
        } else {
            same(old_attempt, next_attempt)
        }
}

fn next_attempt(before: &Object, after: &Object, role: &str) -> bool {
    let failure = text(before, "failure");
    let attempt = integer(before, "attempt").unwrap_or(1) + 1;
    may_fail(role)
        && (matches!(failure.as_str(), "lost-process" | "deadline")
            || (role == "pool-helper" && failure == "refused"))
        && attempt <= ATTEMPT_LIMIT
        && integer(after, "attempt") == Some(attempt)
        && !fields_equal(before, after, &["name"])
}

fn may_fail(role: &str) -> bool {
    matches!(role, "leaf-helper" | "pool-helper")
}

#[cfg(test)]
mod tests {
    use super::super::{task_allowed, validate};
    use super::ATTEMPT_LIMIT;
    use serde_json::{Value, json};

    fn task(phase: &str) -> Value {
        let mut task = json!({
            "role":"leaf-helper", "name":"reverie-boxed-leaf-helper-a", "imageId":"sha256:a",
            "configurationDigest":"a", "phase":phase,
        });
        if phase != "create-issued" {
            task["containerId"] = json!("original-container");
        }
        if phase == "failed" {
            task["failure"] = json!("lost-process");
            task["exitCode"] = json!(1);
        }
        task
    }

    fn next_attempt(attempt: u64) -> Value {
        let mut next = task("create-issued");
        next["name"] = json!("reverie-boxed-leaf-helper-next");
        next["configurationDigest"] = json!("next");
        next["attempt"] = json!(attempt);
        next
    }

    fn allowed(before: Option<&Value>, after: &Value) -> bool {
        task_allowed(before.map(Value::to_string).as_deref(), &after.to_string())
    }

    #[test]
    fn allows_only_the_original_helper_phase_edges() {
        let phases = [
            "create-issued",
            "created",
            "start-issued",
            "running",
            "completed",
            "failed",
        ];
        let accepted = [
            ("create-issued", "created"),
            ("created", "start-issued"),
            ("created", "running"),
            ("start-issued", "running"),
            ("start-issued", "completed"),
            ("start-issued", "failed"),
            ("running", "completed"),
            ("running", "failed"),
        ];
        for next in phases {
            assert_eq!(
                allowed(None, &task(next)),
                next == "create-issued",
                "fresh {next}"
            );
            for before in phases {
                assert_eq!(
                    allowed(Some(&task(before)), &task(next)),
                    accepted.contains(&(before, next)),
                    "{before} -> {next}"
                );
            }
        }
    }

    #[test]
    fn a_helper_attempt_cannot_change_scope_or_be_acknowledged_with_a_retry_index() {
        let started = task("start-issued");
        for key in [
            "role",
            "name",
            "imageId",
            "containerId",
            "configurationDigest",
        ] {
            let mut done = task("completed");
            done[key] = json!("other");
            assert!(!allowed(Some(&started), &done), "{key}");
        }
        let mut retry = started;
        retry["attempt"] = json!(2);
        let mut running = task("running");
        assert!(!allowed(Some(&retry), &running));
        running["attempt"] = json!(3);
        assert!(!allowed(Some(&retry), &running));
        running["attempt"] = json!(2);
        assert!(allowed(Some(&retry), &running));
        let mut done = task("completed");
        assert!(allowed(Some(&retry), &done));
        done["attempt"] = json!(2);
        assert!(!allowed(Some(&retry), &done));
    }

    #[test]
    fn retries_only_eligible_failures_under_the_next_index_and_a_fresh_name() {
        for role in [
            "leaf-helper",
            "pool-helper",
            "anchor",
            "storage-holder",
            "identity-helper",
        ] {
            for failure in [
                "lost-process",
                "deadline",
                "refused",
                "close-unconfirmed",
                "unknown",
            ] {
                let mut before = task("failed");
                before["role"] = json!(role);
                before["failure"] = json!(failure);
                let mut after = next_attempt(2);
                after["role"] = json!(role);
                let retryable = match role {
                    "leaf-helper" => matches!(failure, "lost-process" | "deadline"),
                    "pool-helper" => matches!(failure, "lost-process" | "deadline" | "refused"),
                    _ => false,
                };
                assert_eq!(
                    allowed(Some(&before), &after),
                    retryable,
                    "{role} {failure}"
                );
            }
        }
        let mut before = task("failed");
        assert!(!allowed(Some(&before), &next_attempt(3)));
        let mut same_name = next_attempt(2);
        same_name["name"] = before["name"].clone();
        assert!(!allowed(Some(&before), &same_name));
        before["attempt"] = json!(2);
        assert!(allowed(Some(&before), &next_attempt(3)));
        before["attempt"] = json!(ATTEMPT_LIMIT);
        assert!(!allowed(Some(&before), &next_attempt(ATTEMPT_LIMIT + 1)));
    }

    #[test]
    fn plan_move_cannot_bypass_the_helper_transition_rules() {
        let wrap = |task: Value| {
            json!({
                "seed":{}, "epoch":"active", "material":{},
                "work":{"phase":"resources-issued", "tasks":[task]},
            })
            .to_string()
        };
        let old = wrap(task("start-issued"));
        let lost = wrap(task("failed"));
        let next = wrap(next_attempt(2));
        let mut refused = task("failed");
        refused["failure"] = json!("refused");
        assert_eq!(validate(&old, &lost), Ok(()));
        assert_eq!(validate(&lost, &next), Ok(()));
        for (before, after) in [(&old, &next), (&wrap(refused), &next), (&lost, &old)] {
            assert_eq!(
                validate(before, after),
                Err("Docker plan native task changed")
            );
        }
    }
}
