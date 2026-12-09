//! Fixed Engine transport for the boxed Goal scan, under the office's existing UID and Docker group.
use nix::{
    fcntl::{FcntlArg, FdFlag, OFlag, fcntl, open},
    sys::{
        socket::{getsockopt, sockopt::PeerCredentials},
        stat::Mode,
        statfs::{PROC_SUPER_MAGIC, statfs},
        statvfs::{FsFlags, fstatvfs},
    },
};
use std::{
    ffi::OsString,
    fs::{File, Metadata},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::Path,
    process::{Command, ExitCode},
};

pub(super) const MODE: &str = "--observe-engine-peer";
pub(super) const USE_MODE: &str = "--use-goal-engine";
const ENDPOINT: &str = "/run/reverie-engine/docker.sock";
type Stamp = (u64, u64);

fn socket_stamp(info: &Metadata, uid: u32) -> io::Result<(u64, u64)> {
    if !info.file_type().is_socket()
        || info.uid() != uid
        || info.nlink() != 1
        || !matches!(info.mode() & 0o7777, 0o600 | 0o660)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "socket custody",
        ));
    }
    Ok((info.dev(), info.ino()))
}

struct EngineSocket {
    file: File,
    stamp: Stamp,
}

impl EngineSocket {
    fn fixed() -> io::Result<Self> {
        let socket = Self::authenticated(Path::new(ENDPOINT), 0)?;
        if !fstatvfs(&socket.file)?.flags().contains(FsFlags::ST_RDONLY) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "writable socket bind",
            ));
        }
        Ok(socket)
    }

    fn authenticated(path: &Path, uid: u32) -> io::Result<Self> {
        let file = File::from(open(
            path,
            OFlag::O_PATH | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )?);
        let stamp = socket_stamp(&file.metadata()?, uid)?;
        let socket = Self { file, stamp };
        socket.require_peer(uid)?;
        if socket_stamp(&path.symlink_metadata()?, uid)? != stamp {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "socket changed",
            ));
        }
        Ok(socket)
    }

    fn fd_path(&self) -> String {
        format!("/proc/self/fd/{}", self.file.as_raw_fd())
    }

    fn require_peer(&self, uid: u32) -> io::Result<()> {
        if statfs("/proc/self/fd")?.filesystem_type() != PROC_SUPER_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "process descriptors",
            ));
        }
        let stream = UnixStream::connect(self.fd_path())?;
        if getsockopt(&stream, PeerCredentials)?.uid() != uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "socket peer",
            ));
        }
        Ok(())
    }

    fn cli_endpoint(&self, stamp: Stamp) -> io::Result<String> {
        if self.stamp != stamp {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "socket differs from scan",
            ));
        }
        // This single-threaded launcher immediately replaces itself with Docker.
        // The CLI can only connect to the held inode, including during API negotiation.
        fcntl(&self.file, FcntlArg::F_SETFD(FdFlag::empty()))?;
        Ok(format!("unix://{}", self.fd_path()))
    }
}

fn fixed_command(arguments: &[OsString]) -> bool {
    let [group, name, rest @ ..] = arguments else {
        return false;
    };
    matches!(
        (group.to_str(), name.to_str()),
        (Some("container"), Some("ls" | "inspect" | "exec" | "run"))
            | (Some("image"), Some("inspect"))
    ) && rest.iter().all(|argument| {
        argument.to_str().is_some_and(|argument| {
            if let Some(long) = argument.strip_prefix("--") {
                let flag = long.split('=').next().unwrap_or_default();
                return !matches!(flag, "host" | "context" | "config");
            }
            !argument.starts_with('-')
        })
    })
}

fn launch(arguments: impl IntoIterator<Item = OsString>) -> io::Result<()> {
    let mut arguments = arguments.into_iter();
    let parse = |entry: Option<OsString>| {
        entry
            .and_then(|entry| entry.to_str()?.parse::<u64>().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket stamp"))
    };
    let stamp = (parse(arguments.next())?, parse(arguments.next())?);
    let arguments: Vec<_> = arguments.collect();
    if !fixed_command(&arguments) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Goal Engine command",
        ));
    }
    let socket = EngineSocket::fixed()?;
    let endpoint = socket.cli_endpoint(stamp)?;
    Err(Command::new("/bin/docker")
        .env_clear()
        .arg("--host")
        .arg(endpoint)
        .args(arguments)
        .exec())
}

fn run(action: impl FnOnce() -> io::Result<()>) -> ExitCode {
    if action().is_err() {
        eprintln!("reverie-start: fixed Engine peer custody unavailable");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

pub(super) fn use_engine(arguments: impl IntoIterator<Item = OsString>) -> ExitCode {
    run(|| launch(arguments))
}

pub(super) fn observe() -> ExitCode {
    run(|| {
        let EngineSocket {
            stamp: (device, inode),
            ..
        } = EngineSocket::fixed()?;
        writeln!(
            io::stdout().lock(),
            r#"{{"device":"{device}","inode":"{inode}"}}"#
        )
    })
}

#[cfg(test)]
mod tests;
