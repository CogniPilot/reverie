//! The command paths this client has ("agent credentials list", "plans show", ...), so that it
//! can be compared with the client built from the office's own source. A version cannot show the
//! difference: a stale build can report the same version and lack commands the office documents.
use crate::json::{Lookup, Value, parse};

/// `native`: the paths this crate runs. `console`: the paths the bundled Node client still runs.
/// Each side's tests hold its own list to its command tree.
const PATHS: &str = include_str!("../command-paths.json");

fn listed(key: &str) -> Vec<String> {
    parse(PATHS)
        .as_ref()
        .field(key)
        .items()
        .unwrap_or_default()
        .iter()
        .filter_map(Lookup::text)
        .collect()
}

/// The paths this crate runs, sorted.
pub(crate) fn native() -> Vec<String> {
    listed("native")
}

/// What the server's client has and this one lacks. An unknown server list reports nothing.
pub(crate) fn missing(server: Option<&Value>) -> Vec<String> {
    let mut local = native();
    local.extend(listed("console"));
    server
        .items()
        .unwrap_or_default()
        .iter()
        .filter(|path| path.units().is_some_and(|units| units.len() <= 200))
        .filter_map(Lookup::text)
        .filter(|path| !local.contains(path))
        .take(100)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_only_what_the_server_has_and_this_client_lacks() {
        let server = parse(&format!(
            r#"["agent credentials list","agent brand-new","plans",7,"{}"]"#,
            "x".repeat(201)
        ))
        .unwrap();
        assert_eq!(missing(Some(&server)), ["agent brand-new"]);
        assert!(missing(None).is_empty());
        assert!(missing(Some(&Value::Null)).is_empty());
    }

    #[test]
    fn the_two_lists_are_sorted_and_disjoint() {
        let native = native();
        let console = listed("console");
        assert!(!native.is_empty() && !console.is_empty());
        for list in [&native, &console] {
            assert!(
                list.windows(2).all(|pair| pair[0] < pair[1]),
                "sorted, no repeat"
            );
        }
        assert!(native.iter().all(|path| !console.contains(path)));
    }
}
