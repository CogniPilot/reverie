//! The console's data cases for the group CPU ceiling and the CPU reservation.
use super::*;

const TWENTY_FOUR: &str = "2400000 100000";
const UNLIMITED: &str = "max 100000";

fn cores(value: u64) -> CpuCores {
    CpuCores::new(value).unwrap()
}

fn list(values: impl IntoIterator<Item = u16>) -> CpuList {
    CpuList::new(values.into_iter().collect()).unwrap()
}

/// A 16-core, 32-thread host whose first core is CPUs 0 and 16.
fn host() -> CpuTopology {
    CpuTopology {
        online: list(0..32),
        first_core: list([0, 16]),
    }
}

fn laptops() -> Vec<u16> {
    (0..32).filter(|cpu| *cpu != 0 && *cpu != 16).collect()
}

#[test]
fn suggests_three_quarters_of_the_pool_and_always_leaves_four_cpus_free() {
    let suggested: Vec<(u64, u16)> = [1, 2, 4, 5, 6, 8, 12, 16, 24, 32, 64, 128, 4096]
        .into_iter()
        .map(|cpus| (cpus, ceiling_default(cores(cpus)).get()))
        .collect();
    assert_eq!(
        suggested,
        [
            (1, 1),
            (2, 1),
            (4, 1),
            (5, 1),
            (6, 2),
            (8, 4),
            (12, 8),
            (16, 12),
            (24, 18),
            (32, 24),
            (64, 48),
            (128, 96),
            (4096, 3072)
        ]
    );
    for cpus in [0, 4097, u64::MAX] {
        assert_eq!(CpuCores::new(cpus), None);
    }
}

#[test]
fn maps_whole_cpus_to_exactly_one_kernel_value_and_back() {
    assert_eq!(cpu_max(Some(cores(24))), TWENTY_FOUR);
    assert_eq!(cpu_max(Some(cores(1))), "100000 100000");
    assert_eq!(cpu_max(Some(cores(4096))), "409600000 100000");
    assert_eq!(cpu_max(None), UNLIMITED);
    let observed = |raw: &str| observed_ceiling(raw).map(|seen| seen.cpu_cores);
    assert_eq!(observed(TWENTY_FOUR), Some(Some(24.0)));
    assert_eq!(observed(UNLIMITED), Some(None));
    assert_eq!(observed("150000 100000"), Some(Some(1.5)));
    assert_eq!(
        observed_ceiling(TWENTY_FOUR).unwrap().cpu_max,
        TWENTY_FOUR.to_owned()
    );
    for raw in [
        "",
        "max",
        "0 100000",
        "24",
        "max 0",
        " 2400000 100000",
        "2400000 100000\n",
        "2400000  100000",
        "2400000 100000 1",
        "02400000 100000",
        "+24 100000",
        "12345678901234567 100000",
        "100000 1234567890",
    ] {
        assert_eq!(observed_ceiling(raw), None, "{raw:?}");
    }
}

#[test]
fn classifies_a_fresh_observation_without_ever_inventing_enforcement() {
    let earlier = |values: &[&str]| -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    };
    let state = |approved: Option<&str>, earlier: &[String], effective: Option<&str>| {
        ceiling_state(approved, earlier, effective).as_str()
    };
    let approved = Some(TWENTY_FOUR);
    let recent = earlier(&[TWENTY_FOUR]);
    assert_eq!(state(None, &[], None), "unobserved");
    assert_eq!(state(approved, &recent, None), "unobserved");
    assert_eq!(state(None, &[], Some(UNLIMITED)), "unapproved");
    assert_eq!(state(None, &[], Some(TWENTY_FOUR)), "drifted");
    assert_eq!(state(approved, &recent, Some(TWENTY_FOUR)), "applied");
    assert_eq!(state(approved, &recent, Some(UNLIMITED)), "pending");
    let both = earlier(&["1600000 100000", TWENTY_FOUR]);
    assert_eq!(state(approved, &both, Some("1600000 100000")), "pending");
    assert_eq!(state(approved, &recent, Some("800000 100000")), "drifted");
    // The owner removed the ceiling; the kernel still shows the earlier approved one.
    assert_eq!(
        state(Some(UNLIMITED), &recent, Some(TWENTY_FOUR)),
        "pending"
    );
    assert_eq!(state(Some(UNLIMITED), &recent, Some(UNLIMITED)), "applied");
}

#[test]
fn reads_kernel_cpu_lists_exactly_and_writes_them_back_compactly() {
    assert_eq!(parse_kernel_cpu_list("0-15\n"), Some(list(0..16)));
    assert_eq!(parse_kernel_cpu_list("0,16"), Some(list([0, 16])));
    assert_eq!(parse_kernel_cpu_list("4095"), Some(list([4095])));
    assert_eq!(format_kernel_cpu_list(&laptops()), "1-15,17-31");
    let parsed = parse_kernel_cpu_list("1-15,17-31").unwrap();
    assert_eq!(format_kernel_cpu_list(parsed.as_slice()), "1-15,17-31");
    assert_eq!(format_kernel_cpu_list(&[0, 1, 2, 16]), "0-2,16");
    assert_eq!(format_kernel_cpu_list(&[]), "");
    for bad in [
        "", "\n", "3-1", "1,1", "2,1", "a", "0-4096", "01", "4096", "1-", "-1", "1,,2", "1 2",
        "0-1-2", "0x1", "0-256",
    ] {
        assert_eq!(parse_kernel_cpu_list(bad), None, "{bad:?}");
    }
    assert!(parse_kernel_cpu_list(&format!("0{}", " ".repeat(4096))).is_some());
    assert_eq!(parse_kernel_cpu_list(&"1,".repeat(2049)), None);
}

#[test]
fn a_cpu_list_is_sorted_unique_and_bounded() {
    assert!(CpuList::new(Vec::new()).is_some());
    assert!(CpuList::new((0..256).collect()).is_some());
    assert_eq!(CpuList::new((0..257).collect()), None);
    assert_eq!(CpuList::new(vec![16, 0]), None);
    assert_eq!(CpuList::new(vec![0, 0]), None);
    assert_eq!(CpuList::new(vec![4096]), None);
    let cpus = list([0, 16]);
    assert!(cpus.contains(16) && !cpus.contains(1));
    assert_eq!((cpus.len(), cpus.is_empty()), (2, false));
}

#[test]
fn defaults_to_the_first_physical_core_never_every_cpu() {
    let topology = |online: CpuList, first_core: CpuList| CpuTopology { online, first_core };
    assert_eq!(reservation_default(&host()), list([0, 16]));
    assert_eq!(
        reservation_default(&topology(list(0..4), list([0]))),
        list([0])
    );
    // A sibling that is offline is not reserved; a host that IS one core reserves nothing.
    assert_eq!(
        reservation_default(&topology(list(0..3), list([0, 16]))),
        list([0])
    );
    assert_eq!(
        reservation_default(&topology(list(0..2), list([0, 1]))),
        list([])
    );
}

#[test]
fn takes_the_reserved_cpus_off_a_laptop_and_gives_them_back_when_the_reservation_shrinks() {
    let pool = list(0..32);
    let first_core = Reservation {
        reserved: &[0, 16],
        ever_reserved: &[0, 16],
    };
    let narrowed = reserved_cpus(&pool, &pool, first_core).unwrap();
    assert_eq!(narrowed.as_slice(), laptops());
    // Idempotent, so applying the default to an already reserved policy changes nothing.
    assert_eq!(
        reserved_cpus(&narrowed, &pool, first_core),
        Some(narrowed.clone())
    );
    let under = |reserved: &[u16], ever_reserved: &[u16], allowed: &CpuList| {
        let reservation = Reservation {
            reserved,
            ever_reserved,
        };
        reserved_cpus(allowed, &pool, reservation)
    };
    assert_eq!(under(&[], &[0, 16], &narrowed), Some(pool.clone()));
    assert_eq!(under(&[0], &[0, 16], &narrowed), Some(list(1..32)));
    // A laptop the owner deliberately limited is never widened.
    let deliberate = list([8, 9, 10, 11]);
    assert_eq!(
        under(&[0, 16], &[0, 16], &deliberate),
        Some(deliberate.clone())
    );
    assert_eq!(
        under(&[8], &[0, 8, 16], &deliberate),
        Some(list([9, 10, 11]))
    );
    assert_eq!(under(&[0, 16], &[0, 16], &list([0, 16])), None);
}

#[test]
fn refuses_an_owner_reservation_of_offline_cpus_or_of_every_cpu() {
    let all: Vec<u16> = (0..32).collect();
    assert_eq!(reservation_refusal(&[0, 16], &host()), None);
    assert_eq!(reservation_refusal(&[], &host()), None);
    assert_eq!(
        reservation_refusal(&[32], &host()),
        Some(ReservationRefusal::CpuOffline)
    );
    assert_eq!(
        reservation_refusal(&all, &host()),
        Some(ReservationRefusal::LeavesNoCpu)
    );
}
