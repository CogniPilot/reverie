//! Rust-subset rewrites of the shipped patterns that use look-around.
//!
//! Each row is pinned to the exact TypeScript source it replaces; the parity corpus proves the
//! pair reads every recorded and synthetic frame alike. Where a look-around has no regular
//! equivalent, the rewrite names what it refused as data (`refuse`), which the reader applies:
//! a watching row containing the text, or a model field starting with it.
//!
//! - Claude's watching row refused a row with an Artifact comment monitor through a leading
//!   negative look-ahead; the rewrite drops it and refuses rows containing `Artifact`.
//! - opencode's model row used `(?! )` inside the field, `(?!No provider )` before it and
//!   `(?![\s\S]*\n *╹)` to take the last edge. The field becomes two alternatives (with and
//!   without a trailing single space before the newline), the placeholder a refused prefix,
//!   and the last edge a tail of rows none of which starts with an edge.
//! - pi's model row looked ahead for ` •`/` →` when no extra spaces right-align the model;
//!   that branch now consumes the separator, and the end look-ahead is consumed too.
//! - dsh's model row consumed its end look-ahead, which nothing follows.
use super::Field;

/// One rewrite.
#[derive(Clone, Copy, Debug)]
pub struct Conversion {
    pub entry: &'static str,
    pub field: Field,
    /// The shipped TypeScript source, exactly.
    pub typescript: &'static str,
    /// The Rust-subset source read in its place.
    pub rust: &'static str,
    pub refuse: Option<&'static str>,
}

pub const CONVERSIONS: [Conversion; 4] = [
    Conversion {
        entry: "claude",
        field: Field::WatchingLine,
        typescript: r"^(?!.*Artifact).*?·\s*(\d+ (?:monitors?|shells?|teams?|local agents?|cloud sessions?|MCP tasks?|background tasks?|(?:background|remote) dynamic workflows?))",
        rust: r"^.*?·\s*(\d+ (?:monitors?|shells?|teams?|local agents?|cloud sessions?|MCP tasks?|background tasks?|(?:background|remote) dynamic workflows?))",
        refuse: Some("Artifact"),
    },
    Conversion {
        entry: "opencode",
        field: Field::ScreenLine,
        typescript: r"┃ {2}[^\s·]+ {2}(?!No provider )([^ \n](?:[^ \n]| (?! ))*)(?: {2}.*)?\n *╹(?![\s\S]*\n *╹)",
        rust: r"┃ {2}[^\s·]+ {2}(?:([^ \n](?:[^ \n]| [^ \n])* )\n|([^ \n](?:[^ \n]| [^ \n])*)(?: {2}.*)?\n) *╹[^\n]*(?:\n *(?:[^ ╹\n][^\n]*)?)*$",
        refuse: Some("No provider "),
    },
    Conversion {
        entry: "pi",
        field: Field::ScreenLine,
        typescript: r"[%?]/[\d.]+[kKM]?(?: \(auto\))?(?: • xp)? {2}(?: +|(?=(?:\(\S{1,40}\) )?\S{1,80} [•→]))(?:\([\w.@-]{1,40}\) )?([A-Za-z0-9][\w.:/@+-]{0,79})(?= [•→]|\n|$)",
        rust: r"[%?]/[\d.]+[kKM]?(?: \(auto\))?(?: • xp)? {2}(?: +(?:\([\w.@-]{1,40}\) )?([A-Za-z0-9][\w.:/@+-]{0,79})(?: [•→]|\n|$)|(?:\([\w.@-]{1,40}\) )?([A-Za-z0-9][\w.:/@+-]{0,79}) [•→])",
        refuse: None,
    },
    Conversion {
        entry: "deepseek",
        field: Field::ScreenLine,
        typescript: r"╰─+╯\n ?([A-Za-z0-9][\w.:/@+-]{0,79})(?= · |\n|$)",
        rust: r"╰─+╯\n ?([A-Za-z0-9][\w.:/@+-]{0,79})(?: · |\n|$)",
        refuse: None,
    },
];

pub(super) fn find(field: Field, typescript: &str) -> Option<&'static Conversion> {
    CONVERSIONS
        .iter()
        .find(|conversion| conversion.field == field && conversion.typescript == typescript)
}
