use super::{
    Object, Value, entry, fields_equal, integer, items, kept, phase, same_array, same_object,
};

pub(super) fn allowed(before: Option<&Object>, after: &Object) -> bool {
    transition(before, after).unwrap_or(false)
}

fn transition(before: Option<&Object>, after: &Object) -> super::Result<bool> {
    let prior = before
        .map(|before| items(before, "attempts"))
        .transpose()?
        .unwrap_or(&[]);
    let next = items(after, "attempts")?;
    let old = before
        .map(|before| entry(before, "continuation"))
        .transpose()?
        .flatten();
    let new = entry(after, "continuation")?;
    Ok(if old.is_some() || new.is_some() {
        discover(prior, next) && new.is_some_and(|new| continuation(old, new))
    } else {
        attempts(prior, next)
    })
}

fn discover(before: &[Value], after: &[Value]) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(before, after)| {
            let (Value::Object(before), Value::Object(after)) = (before, after) else {
                return false;
            };
            same_object(before, after, &[])
                || (phase(before) == "create-issued"
                    && phase(after) == "create-issued"
                    && before.get("containerId").is_none()
                    && after.get("containerId").is_some()
                    && same_object(before, after, &["containerId"]))
        })
}

fn continuation(before: Option<&Object>, after: &Object) -> bool {
    let (new, Some(invocation)) = (phase(after), integer(after, "invocation")) else {
        return false;
    };
    let early = matches!(new.as_str(), "create-issued" | "created");
    let Some(before) = before else {
        return invocation == 33 && early;
    };
    let Some(previous) = integer(before, "invocation") else {
        return false;
    };
    if !fields_equal(before, after, &["attemptOrdinal"]) || !kept(before, after, "containerId") {
        return false;
    }
    if invocation == previous + 1 {
        return early;
    }
    invocation == previous && (same_object(before, after, &[]) || advances(before, after))
}

fn attempts(before: &[Value], after: &[Value]) -> bool {
    if discover(before, after) {
        return true;
    }
    let Some((Value::Object(new), prior_after)) = after.split_last() else {
        return false;
    };
    if prior_after.len() == before.len() {
        return same_array(before, prior_after)
            && phase(new) == "create-issued"
            && integer(new, "ordinal") == Some(after.len() as u64);
    }
    let Some((Value::Object(old), prior_before)) = before.split_last() else {
        return false;
    };
    same_array(prior_before, prior_after)
        && kept(old, new, "containerId")
        && same_object(old, new, &["phase", "containerId", "ack"])
        && advances(old, new)
}

fn advances(before: &Object, after: &Object) -> bool {
    matches!(
        (phase(before).as_str(), phase(after).as_str()),
        ("create-issued", "created") | ("created", "start-issued") | ("start-issued", "completed")
    )
}

#[cfg(test)]
mod tests {
    use super::super::ephemeral_allowed;
    use serde_json::{Value, json};

    fn allowed(before: Option<&Value>, after: &Value) -> bool {
        ephemeral_allowed(before.map(Value::to_string).as_deref(), &after.to_string())
    }

    #[test]
    fn an_attempt_can_discover_its_container_but_cannot_replace_its_configuration() {
        let first = json!({"ordinal":1,"phase":"create-issued","configurationDigest":"first"});
        let before = json!({"attempts":[first]});
        assert!(allowed(None, &before));
        let mut after = before.clone();
        after["attempts"][0]["configurationDigest"] = json!("replacement");
        assert!(!allowed(Some(&before), &after));
        after["attempts"][0] = first;
        after["attempts"][0]["containerId"] = json!("found");
        assert!(allowed(Some(&before), &after));
        assert!(!allowed(Some(&after), &before));
        let mut started = after.clone();
        started["attempts"][0]["phase"] = json!("start-issued");
        assert!(!allowed(Some(&after), &started));
        after["attempts"][0]["phase"] = json!("created");
        assert!(allowed(Some(&before), &after));
        assert!(allowed(Some(&after), &started));
    }

    #[test]
    fn a_new_continuation_cannot_skip_a_counter_or_change_its_container() {
        let before = json!({
            "attempts":[{"ordinal":1,"phase":"start-issued","containerId":"original"}],
            "continuation":{"phase":"start-issued","attemptOrdinal":1,"invocation":33,"containerId":"original"},
        });
        let mut after = before.clone();
        after["continuation"]["phase"] = json!("created");
        after["continuation"]["invocation"] = json!(35);
        assert!(!allowed(Some(&before), &after));
        after["continuation"]["invocation"] = json!(34);
        assert!(allowed(Some(&before), &after));
        after["continuation"]["containerId"] = json!("other");
        assert!(!allowed(Some(&before), &after));
    }
}
