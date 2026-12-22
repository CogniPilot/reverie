//! What a command prints, and how: lines, the shared failure shape and the palette.
use crate::{
    api::Api,
    context::{Context, Environment},
    json::{Value, compact, object, string},
};
use std::io::{IsTerminal, Write};

/// Exit codes shared by every verb; a shell agent can branch on them.
pub(crate) mod exit {
    pub(crate) const OK: u8 = 0;
    pub(crate) const ERROR: u8 = 1;
    pub(crate) const REFUSED: u8 = 4;
}

pub(crate) trait Io {
    /// One line on standard output.
    fn out(&mut self, line: &str);
    /// One line on standard error.
    fn err(&mut self, line: &str);
}

/// The process's own streams. A closed pipe ends the output, not the command.
pub(crate) struct Console;

impl Io for Console {
    fn out(&mut self, line: &str) {
        let _ = writeln!(std::io::stdout().lock(), "{line}");
    }

    fn err(&mut self, line: &str) {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
}

/// Whether text is painted, decided as the Node client's color library decided it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Paint {
    color: bool,
}

impl Paint {
    pub(crate) fn detect(env: &Environment) -> Self {
        Self {
            color: color_level(env, std::io::stdout().is_terminal()),
        }
    }

    fn wrap(self, open: u8, close: u8, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("\u{1b}[{open}m{text}\u{1b}[{close}m")
        } else {
            text.to_owned()
        }
    }

    pub(crate) fn err(self, text: &str) -> String {
        self.wrap(31, 39, text)
    }
}

/// `FORCE_COLOR` as a level: on, off, or present without a usable level (it then only lifts the
/// terminal requirement, as `parseInt` of a word or a negative number did).
fn forced_level(value: &str) -> Option<bool> {
    match value {
        "true" | "" => Some(true),
        "false" => Some(false),
        other => {
            let text = other.trim_start();
            let digits: String = text
                .strip_prefix('+')
                .unwrap_or(text)
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            (!digits.is_empty()).then(|| digits.bytes().any(|digit| digit != b'0'))
        }
    }
}

fn color_level(env: &Environment, terminal: bool) -> bool {
    let forced = env.get("FORCE_COLOR").map(forced_level);
    if forced == Some(Some(false)) {
        return false;
    }
    if env.has("TF_BUILD") && env.has("AGENT_NAME") {
        return true;
    }
    if !terminal && forced.is_none() {
        return false;
    }
    let minimum = forced.flatten().unwrap_or(false);
    let term = env.get("TERM").unwrap_or_default();
    if term == "dumb" {
        return minimum;
    }
    if env.has("CI") {
        const KNOWN: [&str; 8] = [
            "GITHUB_ACTIONS",
            "GITEA_ACTIONS",
            "CIRCLECI",
            "TRAVIS",
            "APPVEYOR",
            "GITLAB_CI",
            "BUILDKITE",
            "DRONE",
        ];
        return KNOWN.iter().any(|key| env.has(key))
            || env.get("CI_NAME") == Some("codeship")
            || minimum;
    }
    let lower = term.to_ascii_lowercase();
    const PREFIXES: [&str; 5] = ["screen", "xterm", "vt100", "vt220", "rxvt"];
    const WORDS: [&str; 4] = ["color", "ansi", "cygwin", "linux"];
    env.get("COLORTERM").is_some()
        || env.has("TERM_PROGRAM")
        || term == "wezterm"
        || PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
        || WORDS.iter().any(|word| lower.contains(word))
        || minimum
}

/// Everything a verb needs: who calls, the office, the streams and whether to print JSON.
pub(crate) struct Deps<'a> {
    pub(crate) context: &'a Context,
    pub(crate) api: &'a mut dyn Api,
    pub(crate) io: &'a mut dyn Io,
    pub(crate) json: bool,
    pub(crate) paint: Paint,
    pub(crate) env: &'a Environment,
}

impl Deps<'_> {
    /// `{"success":false,"error":...}` on standard output, or one line on standard error.
    pub(crate) fn fail_plain(&mut self, message: &str, code: u8) -> u8 {
        if self.json {
            self.io.out(&failure_json(message));
        } else {
            self.io.err(message);
        }
        code
    }

    /// The shared failure: the JSON envelope on standard output, or the marked line on standard error.
    pub(crate) fn fail(&mut self, message: &str, code: u8) -> u8 {
        if self.json {
            self.io.out(&failure_json(message));
        } else {
            self.io.err(&self.paint.err(&format!("{FAIL} {message}")));
        }
        code
    }

    pub(crate) fn out_json(&mut self, value: &Value) {
        self.io.out(&compact(value));
    }
}

fn failure_json(message: &str) -> String {
    compact(&object([
        ("success", Value::Bool(false)),
        ("error", string(message)),
    ]))
}

/// The failure mark the client puts before a thrown error.
pub(crate) const FAIL: &str = "\u{2717}";

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::context::tests::environment;

    /// Collects what a command printed.
    #[derive(Default)]
    pub(crate) struct Captured {
        pub(crate) out: Vec<String>,
        pub(crate) err: Vec<String>,
    }

    impl Io for Captured {
        fn out(&mut self, line: &str) {
            self.out.push(line.to_owned());
        }

        fn err(&mut self, line: &str) {
            self.err.push(line.to_owned());
        }
    }

    impl Captured {
        pub(crate) fn all(&self) -> String {
            self.out.join("\n") + &self.err.join("\n")
        }
    }

    #[test]
    fn paints_only_where_the_node_client_painted() {
        for (pairs, terminal, expected) in [
            (&[("TERM", "xterm-256color")][..], true, true),
            (&[("TERM", "xterm-256color")][..], false, false),
            (&[("TERM", "dumb")][..], true, false),
            (&[("TERM", "xterm"), ("FORCE_COLOR", "0")][..], true, false),
            (&[("FORCE_COLOR", "1")][..], false, true),
            (&[("FORCE_COLOR", "")][..], false, true),
            (
                &[("FORCE_COLOR", "false"), ("TERM", "xterm")][..],
                true,
                false,
            ),
            (&[][..], true, false),
            (&[("FORCE_COLOR", "3")][..], false, true),
            (&[("FORCE_COLOR", "00")][..], true, false),
            (
                &[("FORCE_COLOR", "yes"), ("TERM", "xterm")][..],
                false,
                true,
            ),
            (&[("FORCE_COLOR", "yes")][..], false, false),
            (&[("FORCE_COLOR", "-1"), ("TERM", "dumb")][..], true, false),
            (&[("TERM", "linux")][..], true, true),
        ] {
            assert_eq!(
                color_level(&environment(pairs), terminal),
                expected,
                "{pairs:?}"
            );
        }
        assert_eq!(Paint { color: true }.err("x"), "\u{1b}[31mx\u{1b}[39m");
        assert_eq!(Paint { color: false }.err("x"), "x");
    }
}
