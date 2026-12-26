//! Pure rules for the owner's box-wide CPU decisions: the ceiling on the CPU time every employee
//! laptop uses together, and the CPUs kept free of every laptop.
//!
//! These values are data. Nothing here observes a kernel, writes one or grants a launch: the fixed
//! helper performs a write and a fresh native observation reports what is enforced.
#[cfg(test)]
mod tests;

/// The bandwidth period the fixed helper always writes, in microseconds.
pub const CPU_PERIOD_MICROS: u64 = 100_000;
const MAX_CORES: u64 = 4096;
const MAX_CPU: u16 = 4095;
const MAX_LIST: usize = 256;
const MAX_LIST_TEXT: usize = 4096;

/// Whole CPUs, the unit the fixed helper accepts: 1 to 4096.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CpuCores(u16);

impl CpuCores {
    pub fn new(value: u64) -> Option<Self> {
        let cores = u16::try_from(value).ok()?;
        (1..=MAX_CORES).contains(&value).then_some(Self(cores))
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

/// The exact kernel `cpu.max` value for a ceiling. `None` is "no ceiling".
pub fn cpu_max(cores: Option<CpuCores>) -> String {
    match cores {
        None => format!("max {CPU_PERIOD_MICROS}"),
        Some(cores) => format!(
            "{} {CPU_PERIOD_MICROS}",
            u64::from(cores.get()) * CPU_PERIOD_MICROS
        ),
    }
}

/// Suggested ceiling for a pool of this many CPUs: three quarters of them, always leaving at
/// least four for the office and the owner's desktop, and never less than one. A suggestion is
/// not an approval.
pub fn ceiling_default(pool_cpus: CpuCores) -> CpuCores {
    let cpus = pool_cpus.get();
    CpuCores((cpus * 3 / 4).min(cpus.saturating_sub(4)).max(1))
}

/// What a kernel `cpu.max` value means in CPUs.
#[derive(Clone, Debug, PartialEq)]
pub struct ObservedCeiling {
    pub cpu_max: String,
    /// `None` is "no ceiling". A quota the helper did not write need not be whole CPUs.
    pub cpu_cores: Option<f64>,
}

/// Reads a kernel `cpu.max` value exactly: `max` or a quota, one space, and the period.
pub fn observed_ceiling(cpu_max: &str) -> Option<ObservedCeiling> {
    let (quota, period) = cpu_max.split_once(' ')?;
    let period = decimal(period, 9)?;
    let cpu_cores = match quota {
        "max" => None,
        quota => Some(decimal(quota, 16)? / period),
    };
    Some(ObservedCeiling {
        cpu_max: cpu_max.to_owned(),
        cpu_cores,
    })
}

fn decimal(text: &str, digits: usize) -> Option<f64> {
    let bytes = text.as_bytes();
    let canonical = matches!(bytes.first(), Some(b'1'..=b'9'))
        && bytes.len() <= digits
        && bytes.iter().all(u8::is_ascii_digit);
    if !canonical {
        return None;
    }
    text.parse().ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CeilingState {
    /// No ceiling approved and none enforced.
    Unapproved,
    /// The approved ceiling is what the kernel enforces.
    Applied,
    /// A ceiling is approved; the kernel still shows none or an earlier approved one.
    Pending,
    /// The kernel enforces a ceiling the owner never approved.
    Drifted,
    /// The pool could not be observed. Nothing is known about enforcement.
    Unobserved,
}

impl CeilingState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unapproved => "unapproved",
            Self::Applied => "applied",
            Self::Pending => "pending",
            Self::Drifted => "drifted",
            Self::Unobserved => "unobserved",
        }
    }
}

/// Classifies a fresh observation against the owner's approvals. `approved` is the kernel value
/// of the current approval, `earlier` those of the recent approvals, `effective` what the kernel
/// shows.
pub fn ceiling_state(
    approved: Option<&str>,
    earlier: &[String],
    effective: Option<&str>,
) -> CeilingState {
    let Some(effective) = effective else {
        return CeilingState::Unobserved;
    };
    let unlimited = effective == cpu_max(None);
    match approved {
        None if unlimited => CeilingState::Unapproved,
        None => CeilingState::Drifted,
        Some(approved) if approved == effective => CeilingState::Applied,
        Some(_) if unlimited || earlier.iter().any(|value| value == effective) => {
            CeilingState::Pending
        }
        Some(_) => CeilingState::Drifted,
    }
}

/// Sorted, unique logical CPU numbers, as in the employee resource policy: at most 256 of them,
/// none above 4095.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CpuList(Vec<u16>);

impl CpuList {
    pub fn new(values: Vec<u16>) -> Option<Self> {
        let ascending = values.windows(2).all(|pair| pair[0] < pair[1]);
        let bounded = values.len() <= MAX_LIST && values.last().is_none_or(|cpu| *cpu <= MAX_CPU);
        (ascending && bounded).then_some(Self(values))
    }

    pub fn as_slice(&self) -> &[u16] {
        &self.0
    }

    pub fn contains(&self, cpu: u16) -> bool {
        self.0.binary_search(&cpu).is_ok()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The white space ECMAScript `String.prototype.trim` removes.
fn script_space(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn cpu_number(text: &str) -> Option<u16> {
    let bytes = text.as_bytes();
    let canonical = (1..=4).contains(&bytes.len())
        && bytes.iter().all(u8::is_ascii_digit)
        && (bytes.len() == 1 || bytes[0] != b'0');
    if !canonical {
        return None;
    }
    text.parse().ok()
}

/// Parses a kernel CPU list such as `0-15,17,20-31` (a trailing newline is allowed).
pub fn parse_kernel_cpu_list(raw: &str) -> Option<CpuList> {
    let text = raw.trim_matches(script_space);
    if text.is_empty() || text.len() > MAX_LIST_TEXT {
        return None;
    }
    let mut result: Vec<u16> = Vec::new();
    for segment in text.split(',') {
        let (first, last) = match segment.split_once('-') {
            Some((first, last)) => (cpu_number(first)?, cpu_number(last)?),
            None => {
                let cpu = cpu_number(segment)?;
                (cpu, cpu)
            }
        };
        let follows = result.last().is_none_or(|previous| *previous < first);
        if last < first || last > MAX_CPU || !follows {
            return None;
        }
        result.extend(first..=last);
        if result.len() > MAX_LIST {
            return None;
        }
    }
    CpuList::new(result)
}

/// The kernel's compact form of a CPU list: `[0, 1, 2, 16]` gives `0-2,16`.
pub fn format_kernel_cpu_list(values: &[u16]) -> String {
    let mut ranges: Vec<String> = Vec::new();
    let mut index = 0;
    while index < values.len() {
        let first = values[index];
        let mut last = first;
        while values.get(index + 1) == Some(&(last + 1)) {
            index += 1;
            last = values[index];
        }
        ranges.push(if first == last {
            first.to_string()
        } else {
            format!("{first}-{last}")
        });
        index += 1;
    }
    ranges.join(",")
}

/// What the kernel says about the host CPUs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CpuTopology {
    /// `/sys/devices/system/cpu/online`.
    pub online: CpuList,
    /// CPU 0 and its SMT siblings: `cpu0/topology/thread_siblings_list`.
    pub first_core: CpuList,
}

fn without(values: &[u16], removed: &[u16]) -> Vec<u16> {
    values
        .iter()
        .copied()
        .filter(|cpu| !removed.contains(cpu))
        .collect()
}

/// Default reservation: the first physical core, while that leaves CPUs for the laptops. A host
/// whose only core is the first one reserves nothing.
pub fn reservation_default(topology: &CpuTopology) -> CpuList {
    let reserved: Vec<u16> = topology
        .first_core
        .as_slice()
        .iter()
        .copied()
        .filter(|cpu| topology.online.contains(*cpu))
        .collect();
    if without(topology.online.as_slice(), &reserved).is_empty() {
        CpuList::default()
    } else {
        CpuList(reserved)
    }
}

/// The reservation a laptop CPU set is computed under.
#[derive(Clone, Copy, Debug)]
pub struct Reservation<'a> {
    /// CPUs no laptop may run on.
    pub reserved: &'a [u16],
    /// Every CPU a reservation ever held back. Only these can be given back to a laptop when a
    /// reservation shrinks.
    pub ever_reserved: &'a [u16],
}

/// Laptop CPU set under a reservation, or `None` when it would leave the laptop no CPU.
///
/// A laptop that may use the whole pool CPU set (apart from CPUs only a reservation ever held
/// back) gets the whole pool CPU set minus the reservation, so shrinking a reservation gives CPUs
/// back. A laptop the owner deliberately limited to fewer CPUs keeps its own set minus the
/// reservation. The pool CPU set is never changed. Idempotent.
pub fn reserved_cpus(
    allowed: &CpuList,
    pool: &CpuList,
    reservation: Reservation<'_>,
) -> Option<CpuList> {
    let pool_wide = pool
        .as_slice()
        .iter()
        .all(|cpu| allowed.contains(*cpu) || reservation.ever_reserved.contains(cpu));
    let base = if pool_wide { pool } else { allowed };
    let next = without(base.as_slice(), reservation.reserved);
    (!next.is_empty()).then_some(CpuList(next))
}

/// Why an owner's reservation is refused against the live topology.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReservationRefusal {
    CpuOffline,
    LeavesNoCpu,
}

/// Owner input checks that need the live topology.
pub fn reservation_refusal(reserved: &[u16], topology: &CpuTopology) -> Option<ReservationRefusal> {
    if reserved.iter().any(|cpu| !topology.online.contains(*cpu)) {
        return Some(ReservationRefusal::CpuOffline);
    }
    without(topology.online.as_slice(), reserved)
        .is_empty()
        .then_some(ReservationRefusal::LeavesNoCpu)
}
