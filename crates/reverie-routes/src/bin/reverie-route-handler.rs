//! The Rust route handler child. It receives frames or a single account
//! request on stdin, starts no processes and reads no environment.
use reverie_contracts::subscription_profiles_v1::{
    MAX_PLAN_REQUEST_BYTES, MAX_REQUEST_BYTES, Refusal, Response,
};
use reverie_routes::subscription_profiles::{
    read_catalogue, read_plan_bindings, read_plan_catalogue,
};
use std::io::{self, Read, Write};
use std::process::ExitCode;

fn catalogue(
    limit: usize,
    read: fn(&[u8]) -> Result<Response, Refusal>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut request = Vec::new();
    io::stdin()
        .lock()
        .take(limit as u64 + 1)
        .read_to_end(&mut request)?;
    let reply = read(&request)?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(&reply.body)?;
    stdout.flush()?;
    Ok(())
}

fn channel(generation: u64) -> Result<(), Box<dyn std::error::Error>> {
    reverie_routes::channel::serve(
        generation,
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
    )
    .map_err(|fatal| fatal.to_string().into())
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [option] if option == "--profile-catalogue" => catalogue(MAX_REQUEST_BYTES, read_catalogue),
        [option] if option == "--plan-catalogue" => catalogue(MAX_PLAN_REQUEST_BYTES, read_plan_catalogue),
        [option] if option == "--plan-bindings" => catalogue(MAX_PLAN_REQUEST_BYTES, read_plan_bindings),
        #[cfg(target_os = "linux")]
        [option] if option == "--plan-fallback" => catalogue(
            reverie_contracts::plan_fallback_v1::MAX_BYTES,
            reverie_routes::plan_fallback::assess,
        ),
        #[cfg(target_os = "linux")]
        [option] if option == "--plan-limits" => catalogue(
            reverie_contracts::plan_limits_v1::MAX_BYTES,
            reverie_routes::plan_limits::assess,
        ),
        #[cfg(target_os = "linux")]
        [option] if option == "--plan-usage-history" => catalogue(
            reverie_contracts::plan_usage_history_v1::MAX_REQUEST_BYTES,
            reverie_routes::plan_usage_history::refresh,
        ),
        #[cfg(target_os = "linux")]
        [option] if option == "--profile-mutation" => catalogue(MAX_REQUEST_BYTES, reverie_routes::subscription_profiles::change_profile),
        [option, value] if option == "--generation" => match value.parse::<u64>() {
            Ok(generation) if generation != 0 => channel(generation),
            _ => Err("invalid generation".into()),
        },
        _ => Err("usage: reverie-route-handler --generation <n> | --profile-catalogue | --plan-catalogue".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(fatal) => {
            let _ = writeln!(io::stderr(), "reverie-route-handler: {fatal}");
            ExitCode::from(2)
        }
    }
}
