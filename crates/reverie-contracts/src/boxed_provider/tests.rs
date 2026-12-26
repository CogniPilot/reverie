use super::{HookMode, Observation, OtherWork, PlanActivity};

const LIVE: &str = r#"{"paneId":"%1","panePid":932,"paneStartTicks":"18446744073709551615","hooks":{"kind":"generation","generation":"first-launch"}}"#;

#[test]
fn plan_activity_only_accepts_its_bounded_versioned_verdict() {
    let wire = PlanActivity::Idle.encode().unwrap();
    assert_eq!(PlanActivity::decode(&wire), Some(PlanActivity::Idle));
    assert!(PlanActivity::decode(&wire.replace("boxed-plan", "boxed-wake")).is_none());
    assert!(PlanActivity::decode(&wire.replace("\"version\":1", "\"version\":2")).is_none());
    assert!(PlanActivity::decode(&wire.replacen('{', r#"{"screen":"private","#, 1)).is_none());
    assert!(PlanActivity::decode(&format!("{wire}{}", " ".repeat(1024))).is_none());
}

#[test]
fn live_reports_are_bound_to_the_exact_pane_process_and_hook_generation() {
    let first = Observation::decode(LIVE, HookMode::Generation).unwrap();
    let reordered = r#"{"panePid":932.0,"paneStartTicks":"18446744073709551615","hooks":{"generation":"first-launch","kind":"generation"},"paneId":"%1"}"#;
    assert!(first.same_presence(&Observation::decode(reordered, HookMode::Generation).unwrap()));
    for (old, new) in [
        ("%1", "%2"),
        ("932", "933"),
        ("18446744073709551615", "18446744073709551616"),
        ("first-launch", "next-launch"),
    ] {
        let changed = Observation::decode(&LIVE.replace(old, new), HookMode::Generation).unwrap();
        assert!(!first.same_presence(&changed));
    }
    assert!(Observation::decode(LIVE, HookMode::None).is_err());
    assert!(
        Observation::decode(
            &LIVE.replace("first-launch", "two words"),
            HookMode::Generation
        )
        .is_err()
    );
    assert!(Observation::decode(&LIVE.replace("932", "2147483648"), HookMode::Generation).is_err());
}

#[test]
fn absent_and_retained_exits_have_no_live_provider() {
    let exit = Observation::decode(
        "EXITED {\"status\":1,\"signal\":null,\"lines\":[\"api_key\\u00a0=\\u00a0test-token\",\"\\ud800\"]}\n",
        HookMode::Generation,
    )
    .unwrap();
    let absent = Observation::decode("ABSENT\n", HookMode::Generation).unwrap();
    let missing = Observation::decode("NO-TOOLS\n", HookMode::Generation).unwrap();
    assert!(exit.same_presence(&absent));
    assert!(!missing.same_presence(&absent));
    assert!(!missing.same_presence(&missing));
    let Observation::Exited(exit) = exit else {
        panic!("expected an exit observation");
    };
    assert_eq!(exit.status, Some(1));
    assert_eq!(exit.lines, ["api_key\u{00a0}=\u{00a0}[redacted]", "�"]);
    assert!(
        Observation::decode(
            "EXITED {\"status\":null,\"signal\":null,\"lines\":[]}\n",
            HookMode::None
        )
        .is_err()
    );
}

#[test]
fn other_work_projects_only_an_exact_bounded_report() {
    let valid = r#"{"version":1,"purpose":"reverie-laptop-other-work-v1","agent":true,"others":2,"names":["cargo","git"],"cpuUsec":"12345"}"#;
    let work = OtherWork::decode(valid).unwrap();
    assert_eq!(work.processes, 2.0);
    assert_eq!(work.names, ["cargo", "git"]);
    assert_eq!(work.cpu_used_ms, Some(12.0));
    let high = valid.replace("12345", "99999999999999999999");
    assert_eq!(OtherWork::decode(&high).unwrap().cpu_used_ms, None);
    assert!(OtherWork::decode(&valid.replace("cargo", "two words")).is_err());
    assert!(OtherWork::decode(&valid.replace(":2", ":4194305")).is_err());
}
