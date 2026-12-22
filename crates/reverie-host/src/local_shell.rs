//! Select a local login shell for both Office listeners.
use nix::unistd::{AccessFlags, User, access, getuid};
use std::{env, path::Path};

const FALLBACKS: [&str; 3] = ["/bin/bash", "/bin/zsh", "/bin/sh"];

pub fn resolve(configured: Option<&str>) -> String {
    if let Some(shell) = configured.map(str::trim).filter(|path| usable(path)) {
        return shell.into();
    }
    let passwd = User::from_uid(getuid()).ok().flatten();
    if let Some(shell) = passwd.as_ref().and_then(|user| user.shell.to_str()) {
        let shell = shell.trim();
        if usable(shell) {
            return shell.into();
        }
    }
    if let Some(shell) = FALLBACKS.into_iter().find(|path| usable(path)) {
        return shell.into();
    }
    env::var_os("PATH")
        .and_then(|paths| {
            env::split_paths(&paths)
                .map(|dir| dir.join("sh"))
                .find_map(|path| path.to_str().filter(|path| usable(path)).map(str::to_owned))
        })
        .unwrap_or_else(|| "/bin/sh".into())
}

fn usable(candidate: &str) -> bool {
    let path = Path::new(candidate);
    path.is_absolute()
        && !matches!(basename(candidate), "nologin" | "false" | "true" | "sync")
        && path.is_file()
        && access(path, AccessFlags::X_OK).is_ok()
}

pub fn login_args(shell: &str) -> &'static [&'static str] {
    match basename(shell) {
        "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh" | "ksh93" | "mksh" | "pdksh" | "fish" => {
            &["-i", "-l"]
        }
        _ => &[],
    }
}

pub struct Program(Vec<String>);

impl Program {
    pub async fn installed() -> Option<Self> {
        tokio::task::spawn_blocking(|| {
            let shell = resolve(env::var("SHELL").ok().as_deref());
            let flags = login_args(&shell);
            Self(
                std::iter::once(shell)
                    .chain(flags.iter().map(|flag| (*flag).into()))
                    .collect(),
            )
        })
        .await
        .ok()
    }

    pub fn argv(&self) -> &[String] {
        &self.0
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}
