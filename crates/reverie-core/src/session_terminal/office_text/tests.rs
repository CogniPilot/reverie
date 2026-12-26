use super::*;

const WAKE: &str = "Reverie: 2 new. Room/message";

fn claude(composer: &str) -> String {
    format!("● Earlier.\n────────\n❯\u{a0}{composer}\n────────\n  ⏵⏵ bypass permissions on\n")
}

#[test]
fn an_unseen_line_holds_the_next_until_it_shows_or_is_lost() {
    let mut ledger = OfficeComposerText::default();
    ledger.typed(WAKE, false, 0);
    assert!(ledger.holding(1));
    ledger.observe(Some(""), true, 2);
    assert!(!ledger.holding(3), "lost under a running turn");
    assert_eq!(ledger.count(3), 1, "still matched if it shows later");
    ledger.typed("second", false, 4);
    assert!(!ledger.holding(4 + UNSEEN_HOLD_MS));
    ledger.observe(Some("x"), false, 5);
    ledger.observe(Some(""), false, 6);
    assert_eq!(
        ledger.count(6),
        0,
        "seen lines leave with an empty composer"
    );
}

#[test]
fn matches_only_a_pile_of_own_lines_in_order() {
    let mut ledger = OfficeComposerText::default();
    ledger.typed("one line", false, 0);
    ledger.typed("two", false, 1);
    assert_eq!(
        ledger.matched(Some("one line two")).as_deref(),
        Some("one linetwo")
    );
    assert_eq!(ledger.matched(Some("two")).as_deref(), Some("two"));
    assert_eq!(ledger.matched(Some("two one line")), None);
    assert_eq!(ledger.matched(Some("one line and mine")), None);
    assert_eq!(ledger.matched(Some("")), None);
    assert_eq!(ledger.count(RETAIN_MS + 1), 0, "aged out");
}

#[test]
fn keeps_the_newest_sixteen_lines() {
    let mut ledger = OfficeComposerText::default();
    for index in 0..20 {
        ledger.typed(&format!("l{index}"), true, index);
    }
    assert_eq!(ledger.count(20), MAX_LINES);
    assert_eq!(
        ledger.latest(),
        Some("l19".encode_utf16().collect::<Vec<_>>().as_slice())
    );
}

#[test]
fn keeps_unpaired_terminal_units_distinct_from_replacement_characters() {
    let mut ledger = OfficeComposerText::default();
    ledger.typed_units(vec![0xd800, 0xa0, u16::from(b'x')], false, 0);
    assert_eq!(
        ledger.matched_units(&[0xd800, u16::from(b'x')]),
        ledger.latest().map(<[u16]>::to_vec)
    );
    assert_eq!(ledger.matched_units(&[0xfffd, u16::from(b'x')]), None);
}

#[test]
fn the_sweep_doubles_up_to_its_cap_and_restarts_on_a_new_line() {
    let mut sweep = OfficeSweep::default();
    assert_eq!(sweep.next_delay(1, false), Some(OFFICE_SWEEP_MS));
    assert_eq!(sweep.next_delay(0, false), None);
    assert_eq!(sweep.next_delay(1, true), None);
    for _ in 0..10 {
        sweep.attempted();
    }
    assert_eq!(sweep.next_delay(1, false), Some(OFFICE_SWEEP_MAX_MS));
    sweep.noted();
    assert_eq!(sweep.next_delay(1, false), Some(OFFICE_SWEEP_MS));
}

#[test]
fn a_sweep_observation_consumes_one_live_ticket() {
    let mut sweep = OfficeSweep::default();
    let busy = sweep.arm(1, false).unwrap();
    assert_eq!(busy.delay_ms, OFFICE_SWEEP_MS);
    assert_eq!(sweep.arm(1, false), None);
    assert!(sweep.begin(busy.id));
    assert!(!sweep.begin(busy.id));
    assert_eq!(sweep.arm(1, false), None);
    assert!(sweep.finish(busy.id, false));

    let idle = sweep.arm(1, false).unwrap();
    assert_eq!(idle.delay_ms, OFFICE_SWEEP_MS);
    assert!(!sweep.begin(busy.id));
    assert!(sweep.begin(idle.id));
    assert!(sweep.finish(idle.id, true));
    let retry = sweep.arm(1, false).unwrap();
    assert_eq!(retry.delay_ms, 2 * OFFICE_SWEEP_MS);

    sweep.cancel();
    assert!(!sweep.begin(retry.id));
    assert_eq!(sweep.arm(1, true), None);
    assert_eq!(sweep.arm(0, false), None);
    sweep.noted();
    let replacement = sweep.arm(1, false).unwrap();
    assert_eq!(replacement.delay_ms, OFFICE_SWEEP_MS);
    assert!(sweep.begin(replacement.id));
    sweep.cancel();
    assert!(!sweep.finish(replacement.id, true));
}

fn gate(screen: &str) -> StrandedGate<'_> {
    StrandedGate {
        admitted: true,
        input_held: false,
        capacity_text_pending: false,
        check_armed: false,
        idle: true,
        screen: Some(screen),
        glyph: "❯",
    }
}

#[test]
fn a_stranded_line_is_taken_up_only_when_the_composer_is_exactly_its_own() {
    let ledger = OfficeComposerText::default();
    let screen = claude(WAKE);
    assert_eq!(
        stranded_target(WAKE, &gate(&screen), &ledger),
        Ok(WAKE.to_owned())
    );
    let mine = claude(&format!("{WAKE} please also"));
    assert_eq!(
        stranded_target(WAKE, &gate(&mine), &ledger),
        Err(StrandedRefusal::NotOwnText)
    );
    let busy = StrandedGate {
        idle: false,
        ..gate(&screen)
    };
    assert_eq!(
        stranded_target(WAKE, &busy, &ledger),
        Err(StrandedRefusal::NotIdle)
    );
    let codexless = StrandedGate {
        glyph: "┃",
        ..gate(&screen)
    };
    assert_eq!(
        stranded_target(WAKE, &codexless, &ledger),
        Err(StrandedRefusal::UnverifiedComposer)
    );
}

#[test]
fn an_outcome_clears_records_or_only_rearms() {
    let mut ledger = OfficeComposerText::default();
    let mut sweep = OfficeSweep::default();
    sweep.attempted();
    assert_eq!(
        office_outcome(&mut ledger, &mut sweep, "wake\r", false, 0),
        OfficeOutcome::Recorded
    );
    assert_eq!(sweep.next_delay(1, false), Some(OFFICE_SWEEP_MS));
    assert_eq!(
        office_outcome(&mut ledger, &mut sweep, "wake", false, 1),
        OfficeOutcome::AlreadyRecorded
    );
    assert_eq!(
        office_outcome(&mut ledger, &mut sweep, "wake", true, 2),
        OfficeOutcome::Cleared
    );
    assert_eq!(ledger.count(3), 0);
}
