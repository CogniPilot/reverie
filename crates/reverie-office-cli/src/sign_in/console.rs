//! Ask a person for sign-in details without placing them in arguments or the environment.
use super::flow::Refusal;
use nix::sys::termios::{LocalFlags, SetArg, Termios, tcgetattr, tcsetattr};
use std::io::{self, BufRead, IsTerminal, Read};
use zeroize::Zeroizing;

/// The Office reads at most this much of a password.
const LIMIT: usize = 1024;

pub(super) trait Console {
    /// Whether a person is answering. A pipe supplies each answer on its own line.
    fn interactive(&self) -> bool;
    fn line(&mut self, label: &str) -> Result<String, Refusal>;
    /// An answer the terminal must not show.
    fn secret(&mut self, label: &str) -> Result<Zeroizing<String>, Refusal>;
    fn note(&mut self, text: &str);
}

/// Standard input, with prompts on standard error when it is a terminal.
pub(super) struct Terminal {
    interactive: bool,
}

impl Terminal {
    pub(super) fn open() -> Self {
        Self {
            interactive: io::stdin().is_terminal(),
        }
    }

    fn ask(&self, label: &str, hidden: bool) -> Result<Zeroizing<String>, Refusal> {
        if self.interactive {
            eprint!("{label}: ");
        }
        let quiet = (hidden && self.interactive)
            .then(Quiet::begin)
            .transpose()?;
        let answer = read_answer(&mut io::stdin().lock());
        if quiet.is_some() {
            drop(quiet);
            eprintln!();
        }
        answer
    }
}

impl Console for Terminal {
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn line(&mut self, label: &str) -> Result<String, Refusal> {
        self.ask(label, false)
            .map(|answer| answer.as_str().to_owned())
    }

    fn secret(&mut self, label: &str) -> Result<Zeroizing<String>, Refusal> {
        self.ask(label, true)
    }

    fn note(&mut self, text: &str) {
        eprintln!("{text}");
    }
}

fn input_refusal(message: &str) -> Refusal {
    Refusal::new("invalid_input", message, 2)
}

/// One line without its terminator. The end of input is never an empty answer.
fn read_answer(input: &mut impl BufRead) -> Result<Zeroizing<String>, Refusal> {
    let mut text = Zeroizing::new(String::with_capacity(LIMIT + 2));
    let read = input.take(LIMIT as u64 + 2).read_line(&mut text);
    if !matches!(read, Ok(size) if size > 0) {
        return Err(input_refusal(
            "Sign-in needs a username and a password. Run reverie login in a terminal, or pipe each on its own line",
        ));
    }
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    if text.len() > LIMIT || text.chars().any(char::is_control) {
        return Err(input_refusal(
            "A sign-in answer is one line of at most 1024 bytes",
        ));
    }
    Ok(text)
}

/// Stop the terminal from showing typed characters until dropped.
struct Quiet(Termios);

impl Quiet {
    fn begin() -> Result<Self, Refusal> {
        let hidden = || input_refusal("This terminal cannot hide the password. Pipe it instead");
        let shown = tcgetattr(io::stdin()).map_err(|_| hidden())?;
        let mut silent = shown.clone();
        silent.local_flags.remove(LocalFlags::ECHO);
        tcsetattr(io::stdin(), SetArg::TCSAFLUSH, &silent).map_err(|_| hidden())?;
        Ok(Self(shown))
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin(), SetArg::TCSADRAIN, &self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_single_bounded_lines_and_the_end_of_input_is_refused() {
        let mut input = "owner\r\ncorrect horse\nlast".as_bytes();
        for expected in ["owner", "correct horse", "last"] {
            assert_eq!(read_answer(&mut input).unwrap().as_str(), expected);
        }
        assert_eq!(read_answer(&mut input).unwrap_err().code, "invalid_input");
        assert_eq!(read_answer(&mut "\nnext".as_bytes()).unwrap().as_str(), "");
        let exact = format!("{}\n", "p".repeat(LIMIT));
        assert_eq!(read_answer(&mut exact.as_bytes()).unwrap().len(), LIMIT);
        let long = format!("{}\n", "p".repeat(LIMIT + 1));
        assert!(read_answer(&mut long.as_bytes()).is_err());
        assert!(read_answer(&mut "a\u{1b}[31m\n".as_bytes()).is_err());
    }
}
