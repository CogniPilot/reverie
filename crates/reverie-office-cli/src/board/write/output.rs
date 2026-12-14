use super::write_error;
use crate::{Origin, ReadError, connection};
use serde_json::json;
use std::{
    io::{self, Write},
    process::ExitCode,
};

pub(crate) struct Output {
    pub(crate) data: String,
    pub(crate) text: String,
    pub(crate) warning: Option<String>,
}

pub(crate) fn entry(
    json: bool,
    human: bool,
    origin: Origin<'_>,
    run: impl FnOnce(&str, Vec<(&'static str, String)>, bool) -> Result<Output, String>,
) -> ExitCode {
    let result = connection(human, origin)
        .map_err(message)
        .and_then(|(base, credentials)| {
            run(&base, credentials.headers, credentials.session.is_some())
        });
    match result {
        Ok(Output {
            data,
            text,
            warning,
        }) => {
            if writeln!(io::stdout().lock(), "{}", if json { data } else { text }).is_err() {
                return ExitCode::from(4);
            }
            if let Some(warning) = warning {
                if !json {
                    eprintln!("reverie: {warning}");
                }
                return ExitCode::from(4);
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            if json {
                let _ = writeln!(
                    io::stdout().lock(),
                    "{}",
                    json!({"success":false,"error":error})
                );
            } else {
                eprintln!("reverie: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn refusal(error: ReadError) -> String {
    match error {
        ReadError::Api(_, detail) => detail,
        error => message(write_error(error)),
    }
}

pub(crate) fn message((_, message): (&'static str, &'static str)) -> String {
    message.into()
}
