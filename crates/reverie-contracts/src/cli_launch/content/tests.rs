use super::*;

fn units(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn nested(depth: usize) -> String {
    ["[".repeat(depth), "0".into(), "]".repeat(depth)].concat()
}

#[test]
fn valid_nested_configuration_keeps_the_legacy_json_contract() {
    for depth in [160, 320] {
        let json = ["{\"settings\":".to_owned(), nested(depth), "}".into()].concat();
        assert_eq!(
            ConfigContent {
                selected: Some(&units(&json)),
                ..Default::default()
            }
            .render(),
            Ok(Some(json))
        );
    }
}

#[test]
fn nested_values_are_released_when_duplicates_and_launch_preferences_replace_them() {
    let deep = nested(192);
    let configured = units(&format!(
        r#"{{"model":{deep},"model":"saved","permission":{deep},"keep":{deep}}}"#
    ));
    let selected = units(&format!(r#"{{"keep":true,"model":{deep}}}"#));
    let model = units("chosen");
    assert_eq!(
        ConfigContent {
            configured: Some(&configured),
            selected: Some(&selected),
            allow_tools: true,
            model: Some(&model),
        }
        .render(),
        Ok(Some(
            r#"{"model":"chosen","permission":{"*":"allow"},"keep":true}"#.into()
        ))
    );
}

#[test]
fn invalid_selected_content_and_non_objects_preserve_error_behavior_after_nested_values() {
    let deep = nested(192);
    let valid = units(&format!(r#"{{"settings":{deep}}}"#));
    for invalid in [
        deep.clone(),
        format!("{deep} trailing"),
        format!(r#"{{"settings":{deep},"unfinished":}}"#),
    ] {
        assert_eq!(
            ConfigContent {
                configured: Some(&valid),
                selected: Some(&units(&invalid)),
                ..Default::default()
            }
            .render(),
            Err(InvalidConfigContent)
        );
    }
}

#[test]
fn preserves_selected_account_and_explicit_launch_preferences_without_mutating_inputs() {
    let configured = units(r#"{"theme":"quiet","model":"saved","permission":"ask"}"#);
    let selected = units(
        r#"{"model":"private/default","provider":{"private":{"options":{"apiKey":"synthetic"}}}}"#,
    );
    let model = units("private/chosen");
    let content = ConfigContent {
        configured: Some(&configured),
        selected: Some(&selected),
        allow_tools: true,
        model: Some(&model),
    }
    .render()
    .unwrap()
    .unwrap();
    assert_eq!(
        content,
        r#"{"theme":"quiet","model":"private/chosen","permission":{"*":"allow"},"provider":{"private":{"options":{"apiKey":"synthetic"}}}}"#
    );
    assert_eq!(
        configured,
        units(r#"{"theme":"quiet","model":"saved","permission":"ask"}"#)
    );
    assert_eq!(
        selected,
        units(
            r#"{"model":"private/default","provider":{"private":{"options":{"apiKey":"synthetic"}}}}"#
        )
    );
}

#[test]
fn subscription_defaults_and_tool_policy_coexist_and_absent_content_stays_absent() {
    let selected = units(r#"{"model":"openai/gpt-5.4"}"#);
    assert_eq!(
        ConfigContent {
            selected: Some(&selected),
            allow_tools: true,
            ..Default::default()
        }
        .render()
        .unwrap(),
        Some(r#"{"model":"openai/gpt-5.4","permission":{"*":"allow"}}"#.into())
    );
    let model = units("unused");
    assert_eq!(
        ConfigContent {
            model: Some(&model),
            ..Default::default()
        }
        .render(),
        Ok(None)
    );
    assert_eq!(
        ConfigContent {
            configured: Some(&[]),
            selected: Some(&[]),
            ..Default::default()
        }
        .render(),
        Ok(None)
    );
}

#[test]
fn malformed_or_non_object_configuration_is_never_replaced_by_defaults() {
    for text in ["bad-json", "[]", "null", "true", "3", "\"text\""] {
        let raw = units(text);
        assert_eq!(
            ConfigContent {
                selected: Some(&raw),
                allow_tools: true,
                ..Default::default()
            }
            .render(),
            Err(InvalidConfigContent)
        );
        assert_eq!(
            ConfigContent {
                configured: Some(&raw),
                ..Default::default()
            }
            .render(),
            Err(InvalidConfigContent)
        );
    }
}

#[test]
fn preserves_json_order_numbers_duplicate_fields_and_literal_utf16() {
    let mut raw = units(r#"{"9":9,"2":2,"tag":"old","tag":""#);
    raw.push(0xd800);
    raw.extend(units(r#"","number":9007199254740993}"#));
    assert_eq!(
        ConfigContent {
            configured: Some(&raw),
            ..Default::default()
        }
        .render()
        .unwrap(),
        Some(r#"{"2":2,"9":9,"tag":"\ud800","number":9007199254740992}"#.into())
    );
}

#[test]
fn utf16_parser_keeps_json_syntax_and_depth_contracts() {
    let mut string = vec![u16::from(b'"'), 0xdc00, u16::from(b'"')];
    assert_eq!(
        js_json::parse_utf16(&string, 128),
        Ok(Value::String(vec![0xdc00]))
    );
    string.insert(1, u16::from(b'\\'));
    assert_eq!(
        js_json::parse_utf16(&string, 128),
        Err(js_json::ParseError::Syntax)
    );
    assert_eq!(
        js_json::parse_utf16(&[0xd800], 128),
        Err(js_json::ParseError::Syntax)
    );
    assert_eq!(
        js_json::parse_utf16(&units("[[]]"), 1),
        Err(js_json::ParseError::Depth)
    );
    assert_eq!(
        js_json::parse_utf16(&units(r#"{"text":"a\\b\"c","emoji":"😀"}"#), 128),
        js_json::parse(r#"{"text":"a\\b\"c","emoji":"😀"}"#, 128)
    );
}
