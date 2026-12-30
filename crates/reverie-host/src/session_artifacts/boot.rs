//! Estimate the start of this PID namespace for reboot recovery.
use std::time::SystemTime;

/// An Office container can restart while the host stays up. Use the host
/// uptime only when the namespace observation is unavailable.
pub fn session_boot_time(host_uptime_seconds: f64) -> Option<f64> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    boot_millis(now, namespace_age(), host_uptime_seconds)
}

fn boot_millis(now: f64, namespace: Option<f64>, host: f64) -> Option<f64> {
    let age = namespace.or_else(|| (host.is_finite() && host > 0.0).then_some(host))?;
    (age <= now).then_some(((now - age) * 1000.0).floor())
}

#[cfg(target_os = "linux")]
fn namespace_age() -> Option<f64> {
    let init = crate::proc_stat::read(1)?;
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    init_age(init, &uptime, rustix::param::clock_ticks_per_second())
}

#[cfg(not(target_os = "linux"))]
fn namespace_age() -> Option<f64> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn init_age(init: reverie_core::pane_end::ProcStat, uptime: &str, ticks: u64) -> Option<f64> {
    if ticks == 0 || init.exited {
        return None;
    }
    let seconds: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    let start = init.start_time as f64 / ticks as f64;
    (seconds.is_finite() && seconds > 0.0 && start <= seconds).then_some(seconds - start)
}

#[cfg(test)]
mod tests {
    use super::{boot_millis, init_age};
    use reverie_core::pane_end::ProcStat;

    #[test]
    fn a_container_start_takes_precedence_over_an_older_host_boot() {
        let stat = "1 (init (container) x) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 150000 0";
        let init = ProcStat::parse(stat).unwrap();
        let age = init_age(init, "1600.00 9999.00", 100);
        assert_eq!(boot_millis(2000.0, age, 1600.0), Some(1_900_000.0));
        assert_eq!(init_age(init, "1600.00 9999.00", 250), Some(1000.0));
        assert_eq!(boot_millis(2000.0, None, 1600.0), Some(400_000.0));
    }

    #[test]
    fn invalid_or_future_starts_do_not_indicate_a_recent_restart() {
        assert!(ProcStat::parse("garbage").is_none());
        let init = ProcStat {
            ppid: 0,
            pgid: 1,
            start_time: 150_000,
            exited: false,
        };
        for uptime in ["1400.00 9999.00", "NaN", "inf", "-5", "", "not-a-number"] {
            assert!(init_age(init, uptime, 100).is_none());
        }
        assert!(init_age(init, "1600.00", 0).is_none());
        for host in [0.0, -1.0, f64::NAN, f64::INFINITY, 3000.0] {
            assert!(boot_millis(2000.0, None, host).is_none());
        }
    }
}
