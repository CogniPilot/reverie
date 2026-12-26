//! Encode literal arguments for the tmux configuration parser.
use std::fmt::Write as _;

pub const MAX_ARGUMENT_BYTES: usize = 96 * 1024;

pub const INVALID_ARGUMENT: &str = "Bounded exact UTF-8 tmux argument required";

pub fn encode(commands: &[Vec<String>]) -> Result<String, &'static str> {
    if !(1..=16).contains(&commands.len()) {
        return Err("Bounded tmux command batch required");
    }
    let mut output = String::new();
    let mut total = 0;
    for args in commands {
        if !(1..=64).contains(&args.len()) {
            return Err("Bounded tmux argument count required");
        }
        for (index, value) in args.iter().enumerate() {
            if value.len() > MAX_ARGUMENT_BYTES || value.contains('\0') {
                return Err(INVALID_ARGUMENT);
            }
            total += value.len();
            if total > 256 * 1024 {
                return Err("Bounded tmux batch size required");
            }
            if index > 0 {
                output.push(' ');
            }
            quote(&mut output, value);
        }
        output.push('\n');
    }
    Ok(output)
}

fn quote(output: &mut String, value: &str) {
    output.push('"');
    for ch in value.chars() {
        if !ch.is_ascii() || ch.is_ascii_alphanumeric() || "_:/.,=+ -".contains(ch) {
            output.push(ch);
        } else {
            // Octal escapes preserve literal syntax and control bytes.
            let _ = write!(output, "\\{:03o}", ch as u32);
        }
    }
    output.push('"');
}
