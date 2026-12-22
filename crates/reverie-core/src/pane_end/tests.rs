use super::*;

const SERVER: i32 = 100;
const OWN: Own = Own {
    pid: 50,
    pgid: Some(50),
};

fn stat(ppid: i32, pgid: i32, start_time: u64) -> ProcStat {
    ProcStat {
        ppid,
        pgid,
        start_time,
        exited: false,
    }
}

fn table(rows: &[(i32, ProcStat)]) -> impl Fn(i32) -> Option<ProcStat> + '_ {
    move |pid| {
        rows.iter()
            .find(|(id, _)| *id == pid)
            .map(|(_, stat)| *stat)
    }
}

#[test]
fn reads_the_fields_after_the_last_parenthesis() {
    let raw = "4242 (a (b) c) S 100 4242 4242 0 -1 4194560 1 0 0 0 0 0 0 0 20 0 1 0 987654 1 2\n";
    assert_eq!(
        ProcStat::parse(raw),
        Some(ProcStat {
            ppid: 100,
            pgid: 4242,
            start_time: 987_654,
            exited: false,
        })
    );
    let zombie = raw.replace(") S ", ") Z ");
    assert!(ProcStat::parse(&zombie).unwrap().exited);
    assert_eq!(ProcStat::parse("4242 (cut) S 100"), None);
    assert_eq!(ProcStat::parse("no parenthesis"), None);
}

#[test]
fn only_a_live_child_of_the_server_is_a_target() {
    let rows = [
        (200, stat(SERVER, 200, 7)),
        (201, stat(SERVER, SERVER, 8)),
        (202, stat(1, 202, 9)),
        (OWN.pid, stat(SERVER, OWN.pid, 1)),
    ];
    let target = verify_target(200, Some(SERVER), OWN, table(&rows));
    assert_eq!(
        target,
        Some(PaneTarget {
            pid: 200,
            start_time: 7,
            own_group: true,
        })
    );
    // The pane in the server's group is a target, but its group is not.
    assert_eq!(
        verify_target(201, Some(SERVER), OWN, table(&rows)).map(|target| target.own_group),
        Some(false)
    );
    for (pid, server) in [
        (202, Some(SERVER)),
        (OWN.pid, Some(SERVER)),
        (SERVER, Some(SERVER)),
        (200, None),
        (200, Some(1)),
        (1, Some(SERVER)),
        (999, Some(SERVER)),
    ] {
        assert_eq!(verify_target(pid, server, OWN, table(&rows)), None, "{pid}");
    }
    let mut exited = stat(SERVER, 200, 7);
    exited.exited = true;
    assert_eq!(
        verify_target(200, Some(SERVER), OWN, table(&[(200, exited)])),
        None
    );
}

#[test]
fn walks_descendants_nearest_first_within_its_bounds() {
    let children = HashMap::from([(1, vec![2, 3]), (2, vec![4]), (4, vec![1, 5])]);
    assert_eq!(descendants(1, &children), vec![2, 3, 4, 5]);
    let chain: HashMap<_, _> = (0..20).map(|pid| (pid, vec![pid + 1])).collect();
    assert_eq!(descendants(0, &chain).len(), MAX_DEPTH);
    let wide = HashMap::from([(0, (1..=MAX_NODES as i32 + 10).collect::<Vec<_>>())]);
    assert_eq!(descendants(0, &wide).len(), MAX_NODES);
}

#[test]
fn signals_only_descendants_whose_whole_chain_is_unchanged() {
    let root = PaneTarget {
        pid: 200,
        start_time: 7,
        own_group: true,
    };
    let rows = [
        (200, stat(SERVER, 200, 7)),
        (300, stat(200, 200, 10)),
        (301, stat(300, 200, 11)),
        // Reparented away from the pane since the walk.
        (302, stat(1, 302, 12)),
        (OWN.pid, stat(200, OWN.pid, 13)),
    ];
    let mut sent = Vec::new();
    let result = signal_descendants(
        &root,
        &[300, 301, 302, OWN.pid, 999],
        OWN,
        table(&rows),
        |pid| {
            sent.push(pid);
            true
        },
    );
    assert_eq!(sent, vec![301, 300]);
    assert_eq!(result.bound, vec![300, 301]);
    assert_eq!(result.signalled, vec![301, 300]);
    assert_eq!(result.skipped, 3);
}

#[test]
fn signals_nothing_once_the_pane_is_another_process() {
    let root = PaneTarget {
        pid: 200,
        start_time: 7,
        own_group: false,
    };
    let bound = [(200, stat(SERVER, 200, 7)), (300, stat(200, 200, 10))];
    let replaced = [(200, stat(SERVER, 200, 8)), (300, stat(200, 200, 10))];
    let reads = std::cell::Cell::new(0);
    let stat = |pid| {
        reads.set(reads.get() + 1);
        // Bound against the original pane, verified against its successor.
        let rows: &[(i32, ProcStat)] = if reads.get() <= 1 { &bound } else { &replaced };
        rows.iter()
            .find(|(id, _)| *id == pid)
            .map(|(_, stat)| *stat)
    };
    let result = signal_descendants(&root, &[300], OWN, stat, |_| true);
    assert_eq!(result.bound, vec![300]);
    assert!(result.signalled.is_empty());
    assert_eq!(result.skipped, 1);
    assert!(!same_process(&root, table(&replaced)));
    assert!(same_process(&root, table(&bound)));
}
