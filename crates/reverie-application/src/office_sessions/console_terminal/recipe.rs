//! Decode the exact acknowledged direct-terminal recipe.
use reverie_contracts::js_json::{self, Value};
use reverie_core::worker_launch::TerminalSize;
use reverie_host::terminal_pty::DirectPtyLaunch;

pub fn prepare_launch(wire: &str) -> Option<DirectPtyLaunch> {
    let Value::Object(recipe) = js_json::parse(wire, 8).ok()? else {
        return None;
    };
    if text(recipe.get("kind")?)? != "pty" {
        return None;
    }
    let Value::Array(command) = js_json::parse(&text(recipe.get("command")?)?, 4).ok()? else {
        return None;
    };
    let [binary, Value::Array(args)] = <[Value; 2]>::try_from(command).ok()? else {
        return None;
    };
    let Value::Object(environment) = recipe.get("environment")? else {
        return None;
    };
    Some(DirectPtyLaunch {
        binary: text(&binary)?.into(),
        args: args
            .iter()
            .map(|arg| text(arg).map(Into::into))
            .collect::<Option<_>>()?,
        cwd: text(recipe.get("cwd")?)?.into(),
        environment: environment
            .entries()
            .iter()
            .map(|(key, value)| Some((String::from_utf16_lossy(key).into(), text(value)?.into())))
            .collect::<Option<_>>()?,
        size: TerminalSize::try_new(120, 40).ok()?,
    })
}

// Match Node's OS conversion, including lone UTF-16 code units.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(units) => Some(String::from_utf16_lossy(units)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn direct_terminal_uses_the_acknowledged_arguments_directory_and_environment() {
        let wire = r#"{"kind":"pty","command":"[\"/synthetic/claude\",[\"one two\",\"\\ud800\"]]","cwd":"/synthetic/case","environment":{"LAUNCH_MARKER":"value with spaces"}}"#;
        let launch = prepare_launch(wire).unwrap();
        assert_eq!(launch.binary, "/synthetic/claude");
        assert_eq!(
            launch.args,
            [OsString::from("one two"), OsString::from("\u{fffd}")]
        );
        assert_eq!(launch.cwd, std::path::Path::new("/synthetic/case"));
        assert_eq!(
            launch.environment,
            [(
                OsString::from("LAUNCH_MARKER"),
                OsString::from("value with spaces")
            )]
        );
        assert_eq!((launch.size.cols(), launch.size.rows()), (120, 40));
        assert!(prepare_launch(&wire.replace("\"pty\"", "\"mux\"")).is_none());
        assert!(prepare_launch(&wire.replace("\"value with spaces\"", "true")).is_none());
    }
}
