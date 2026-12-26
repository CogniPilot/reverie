use super::*;

#[test]
fn effective_shipped_models_keep_their_alternative_capture_groups() {
    for entry in stock_values().unwrap() {
        compile_effective(&entry).expect("effective stock entry must compile");
    }
}

#[test]
fn every_shipped_pattern_compiles() {
    let stock = load_stock().unwrap_or_else(|error| panic!("{error}"));
    for id in [
        "claude", "shell", "opencode", "codex", "gemini", "pi", "deepseek", "omp",
    ] {
        assert!(stock.iter().any(|entry| entry.id == id), "{id} is shipped");
    }
    let claude = stock
        .iter()
        .find(|entry| entry.id == "claude")
        .expect("claude");
    assert_eq!(claude.prompt_glyph.as_deref(), Some("❯"));
    assert_eq!(
        claude
            .watching
            .as_ref()
            .and_then(|rule| rule.refuse_row.as_deref()),
        Some("Artifact")
    );
}

#[test]
fn every_rewrite_still_matches_a_shipped_source() {
    let stock: Value = serde_json::from_str(STOCK_JSON).expect("stock json");
    let entries = stock["clis"].as_array().expect("entries");
    for conversion in &CONVERSIONS {
        let entry = entries
            .iter()
            .find(|entry| entry["id"] == conversion.entry)
            .expect("converted entry is shipped");
        let path: Vec<&str> = conversion.field.path().split('.').collect();
        let source = path
            .iter()
            .try_fold(entry, |node, key| node.get(key))
            .and_then(Value::as_str);
        assert_eq!(
            source,
            Some(conversion.typescript),
            "{} {}",
            conversion.entry,
            conversion.field.path()
        );
        assert!(
            ScreenRegex::user(conversion.typescript).is_err(),
            "a rewrite exists only for look-around"
        );
    }
}

#[test]
fn a_look_around_override_is_refused_naming_the_entry() {
    let file = r#"{"clis":{"codex":{"capabilities":{"workDetect":{"workingLine":"(?<!x)Esc to interrupt"}}}}}"#;
    let resolved = resolve(file).expect("resolve");
    assert_eq!(resolved.warnings.len(), 1);
    let warning = &resolved.warnings[0];
    assert!(warning.contains("CLI \"codex\""), "{warning}");
    assert!(
        warning.contains("capabilities.workDetect.workingLine"),
        "{warning}"
    );
    assert!(warning.contains("look-behind"), "{warning}");
    let codex = resolved.get("codex").expect("shipped codex kept");
    assert_eq!(
        codex.working_line.as_ref().map(ScreenRegex::source),
        Some("[Ee]sc to interrupt")
    );
}

#[test]
fn a_compatible_override_merges_field_by_field() {
    let file =
        r#"{"clis":{"claude":{"capabilities":{"workDetect":{"workingLine":"Busy \\d+s"}}}}}"#;
    let resolved = resolve(file).expect("resolve");
    assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
    let claude = resolved.get("claude").expect("claude");
    assert!(
        claude
            .working_line
            .as_ref()
            .is_some_and(|line| line.is_match("Busy 12s"))
    );
    assert_eq!(claude.prompt_glyph.as_deref(), Some("❯"));
    assert!(
        claude
            .watching
            .as_ref()
            .is_some_and(|rule| rule.refuse_row.is_some()),
        "untouched field stays shipped"
    );
}

#[test]
fn custom_entries_are_user_patterns() {
    let file = r#"{"clis":{
        "mine":{"capabilities":{"workDetect":{"promptGlyph":">","workingLine":"thinking"},
            "modelDetect":{"screenLine":"model: (\\S+)","screenLines":2}}},
        "bad":{"capabilities":{"modelDetect":{"screenLine":"(a)(b)"}}},
        "loose":{"capabilities":{"workDetect":{"promptGlyph":">","workingLine":"x","watchingLines":3}}}
    }}"#;
    let resolved = resolve(file).expect("resolve");
    let mine = resolved.get("mine").expect("custom kept");
    assert_eq!(mine.model.as_ref().map(|rule| rule.rows), Some(2));
    assert!(resolved.get("bad").is_none());
    assert!(resolved.get("loose").is_none());
    assert_eq!(resolved.warnings.len(), 2, "{:?}", resolved.warnings);
    assert!(
        resolved
            .warnings
            .iter()
            .any(|w| w.contains("\"bad\"") && w.contains("exactly one capture group"))
    );
}

#[test]
fn an_unreadable_file_falls_back_to_the_shipped_entries() {
    let resolved = resolve("{ not json").expect("resolve");
    assert_eq!(resolved.warnings.len(), 1);
    assert!(resolved.get("claude").is_some());
    let empty = resolve(r#"{"other":1}"#).expect("resolve");
    assert!(empty.warnings[0].contains("no \"clis\" object"));
}

#[test]
fn a_shipped_pattern_that_drifts_fails_loudly() {
    let shipped = serde_json::json!({"id":"x","capabilities":{"workDetect":{"promptGlyph":">","workingLine":"(?=a)b"}}});
    let error = entry::compile(&shipped, entry::Origin::Shipped).expect_err("unconverted");
    assert_eq!(error.problem, Problem::Unconverted);
    assert!(error.to_string().contains("no Rust-subset rewrite"));
}
