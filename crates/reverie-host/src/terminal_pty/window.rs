//! Change the window of a local console attachment using the original devpts slave.
use super::native;
use reverie_core::worker_launch::TerminalSize;
use rustix::termios::tcgetwinsize;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::fd::AsFd,
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
};

#[derive(PartialEq, Eq)]
struct Client {
    birth: u64,
    device: u64,
}

impl Client {
    fn read(pid: u32) -> io::Result<Self> {
        let stat = bounded(&format!("/proc/{pid}/stat"))?;
        let (head, tail) = stat.rsplit_once(") ").ok_or_else(changed)?;
        if head.split_once(" (").and_then(|(id, _)| id.parse().ok()) != Some(pid) {
            return Err(changed());
        }
        let mut fields = tail.split_ascii_whitespace();
        let parent = fields.nth(1).and_then(|value| value.parse::<u32>().ok());
        let tty = fields.nth(2).and_then(|value| value.parse::<i32>().ok());
        let birth = fields.nth(14).and_then(|value| value.parse().ok());
        match (parent, tty, birth) {
            (Some(parent), Some(tty), Some(birth)) if parent == std::process::id() && tty != 0 => {
                Ok(Self {
                    birth,
                    device: u64::from(tty as u32),
                })
            }
            _ => Err(changed()),
        }
    }
}

fn bounded(path: &str) -> io::Result<String> {
    let mut text = String::new();
    File::open(path)?.take(4097).read_to_string(&mut text)?;
    if text.len() > 4096 {
        return Err(changed());
    }
    Ok(text)
}

fn master_index(master: u32) -> io::Result<u32> {
    let facts = bounded(&format!("/proc/self/fdinfo/{master}"))?;
    facts
        .lines()
        .find_map(|line| line.strip_prefix("tty-index:"))
        .and_then(|index| index.trim().parse().ok())
        .ok_or_else(changed)
}

fn changed() -> io::Error {
    io::Error::other("The attached terminal could not be confirmed")
}

/// The private console supplies the original PTY master descriptor number and child PID.
/// This operation never accepts an arbitrary path or takes ownership of the console's master.
pub fn resize_console_client(
    master: u32,
    pid: u32,
    size: TerminalSize,
) -> io::Result<TerminalSize> {
    let (terminal, _, _) = owned_slave(master, pid)?;
    native::resize(terminal.as_fd(), size)?;
    let actual = tcgetwinsize(&terminal)?;
    TerminalSize::try_new(actual.ws_col, actual.ws_row).map_err(|_| changed())
}

/// Check that the owned master and the current child's stdin still name the
/// original devpts slave. The registered server and pane are checked separately.
pub(super) fn confirms_client(master: u32, pid: u32, tty: &std::path::Path) -> io::Result<()> {
    let (terminal, client, index) = owned_slave(master, pid)?;
    let input = format!("/proc/{pid}/fd/0");
    if tty != std::path::Path::new(&format!("/dev/pts/{index}")) || fs::read_link(&input)? != tty {
        return Err(changed());
    }
    let known = terminal.metadata()?;
    let seen = fs::metadata(input)?;
    if (known.dev(), known.ino(), known.rdev()) != (seen.dev(), seen.ino(), seen.rdev())
        || Client::read(pid)? != client
        || master_index(master)? != index
    {
        return Err(changed());
    }
    Ok(())
}

fn owned_slave(master: u32, pid: u32) -> io::Result<(File, Client, u32)> {
    if master < 3 || pid <= 1 {
        return Err(changed());
    }
    let client = Client::read(pid)?;
    let index = master_index(master)?;
    let terminal = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOCTTY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(format!("/dev/pts/{index}"))?;
    let device = terminal.metadata()?;
    if !device.file_type().is_char_device()
        || device.uid() != crate::native::uid()
        || device.rdev() != client.device
        || nix::sys::statfs::fstatfs(&terminal)?.filesystem_type()
            != nix::sys::statfs::DEVPTS_SUPER_MAGIC
        || master_index(master)? != index
        || Client::read(pid)? != client
    {
        return Err(changed());
    }
    Ok((terminal, client, index))
}
