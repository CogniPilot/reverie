//! Read the Office's local viewer process without acquiring signal authority.
use std::io;

pub fn local_viewer_exited(pid: Option<f64>) -> io::Result<bool> {
    if !cfg!(target_os = "linux") {
        return Err(io::Error::other(
            "The old viewer process namespace is unavailable",
        ));
    }
    require_local_namespace()?;
    let pid = pid
        .filter(|pid| (1.0..=f64::from(i32::MAX)).contains(pid) && pid.fract() == 0.0)
        .ok_or_else(|| io::Error::other("The old viewer process identity is unavailable"))?;
    let observation = crate::proc_stat::read_checked(pid as i32);
    require_local_namespace()?;
    match observation {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(_) => Err(io::Error::other(
            "The old viewer process state is unconfirmed",
        )),
    }
}

fn require_local_namespace() -> io::Result<()> {
    let pid = std::process::id().to_string();
    if std::fs::read_link("/proc/self").is_ok_and(|path| path == std::path::Path::new(&pid)) {
        return Ok(());
    }
    Err(io::Error::other(
        "The old viewer process namespace is unconfirmed",
    ))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_pid_proves_local_viewer_exit() {
        assert!(!local_viewer_exited(Some(f64::from(std::process::id()))).unwrap());
        assert!(local_viewer_exited(Some(f64::from(i32::MAX))).unwrap());
        assert!(local_viewer_exited(None).is_err());
        assert!(local_viewer_exited(Some(1.25)).is_err());
    }
}
