use super::{REFUSED, Result, custody::TMUX};
use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    poll::{PollFd, PollFlags, PollTimeout, poll},
};
use std::{
    io::{self, Read},
    os::fd::{AsFd, BorrowedFd},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

pub(super) fn tmux() -> Command {
    let term = std::env::var("TERM").ok().filter(|value| {
        (1..=128).contains(&value.len())
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    });
    let mut process = Command::new(TMUX);
    process
        .env_clear()
        .env("HOME", "/home/agent")
        .env("PATH", "/opt/reverie-worker-client/bin:/bin")
        .env("TERM", term.as_deref().unwrap_or("xterm-256color"))
        .env("TMUX_TMPDIR", "/tmp")
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("TERMINFO", "/opt/reverie-worker-tools/share/terminfo")
        .env("TERMINFO_DIRS", "/opt/reverie-worker-tools/share/terminfo")
        .env(
            "LOCALE_ARCHIVE",
            "/opt/reverie-worker-tools/share/locale/locale-archive",
        );
    process
}

pub(super) struct Output {
    pub(super) status: ExitStatus,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

pub(super) fn read(args: &mut Command, limit: usize) -> Result<Output> {
    let mut child = args
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let until = Instant::now() + Duration::from_secs(3);
    let answer = collect(&mut child, until, limit);
    if answer.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    answer
}

fn collect(child: &mut Child, until: Instant, limit: usize) -> Result<Output> {
    let mut stdout = Pipe::new(child.stdout.take().ok_or(REFUSED)?)?;
    let mut stderr = Pipe::new(child.stderr.take().ok_or(REFUSED)?)?;
    while !stdout.closed || !stderr.closed {
        let handles = [stdout.descriptor(), stderr.descriptor()];
        let events = readable(handles, until)?;
        if events[0] {
            stdout.read(limit)?;
        }
        if events[1] {
            stderr.read(limit)?;
        }
    }
    loop {
        if let Some(status) = child.try_wait()? {
            if status.code().is_none() {
                return Err(REFUSED);
            }
            return Ok(Output {
                status,
                stdout: String::from_utf8_lossy(&stdout.bytes).into_owned(),
                stderr: String::from_utf8_lossy(&stderr.bytes).into_owned(),
            });
        }
        let remaining = until
            .checked_duration_since(Instant::now())
            .ok_or(REFUSED)?;
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

fn readable(fds: [Option<BorrowedFd<'_>>; 2], until: Instant) -> Result<[bool; 2]> {
    let remaining = until
        .checked_duration_since(Instant::now())
        .ok_or(REFUSED)?;
    let timeout = PollTimeout::try_from(remaining.as_millis().max(1)).map_err(|_| REFUSED)?;
    let mut pending: Vec<_> = fds
        .into_iter()
        .flatten()
        .map(|fd| PollFd::new(fd, PollFlags::POLLIN))
        .collect();
    match poll(&mut pending, timeout) {
        Ok(_) | Err(nix::errno::Errno::EINTR) => {}
        Err(error) => return Err(io::Error::from(error).into()),
    }
    let mut results = [false; 2];
    let mut events = pending.iter();
    for (index, fd) in fds.iter().enumerate() {
        if fd.is_some() {
            results[index] = events
                .next()
                .and_then(PollFd::revents)
                .is_some_and(|event| !event.is_empty());
        }
    }
    Ok(results)
}

struct Pipe<R> {
    reader: R,
    bytes: Vec<u8>,
    closed: bool,
}

impl<R: AsFd + Read> Pipe<R> {
    fn new(reader: R) -> Result<Self> {
        let flags = fcntl(&reader, FcntlArg::F_GETFL).map_err(io::Error::from)?;
        fcntl(
            &reader,
            FcntlArg::F_SETFL(OFlag::from_bits_retain(flags) | OFlag::O_NONBLOCK),
        )
        .map_err(io::Error::from)?;
        Ok(Self {
            reader,
            bytes: Vec::new(),
            closed: false,
        })
    }

    fn descriptor(&self) -> Option<BorrowedFd<'_>> {
        (!self.closed).then(|| self.reader.as_fd())
    }

    fn read(&mut self, limit: usize) -> Result<()> {
        let mut buffer = [0; 8192];
        match self.reader.read(&mut buffer) {
            Ok(0) => self.closed = true,
            Ok(count) if self.bytes.len() + count <= limit => {
                self.bytes.extend_from_slice(&buffer[..count])
            }
            Ok(_) => return Err(REFUSED),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}
