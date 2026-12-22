use super::*;

const TEXT: &str = "Reverie: 1 new.";

fn claude(composer: &str) -> String {
    format!("● Earlier.\n────────\n❯\u{a0}{composer}\n────────\n  ⏵⏵ bypass permissions on\n")
}

fn signals() -> TurnSignals {
    TurnSignals {
        glyph: Some("❯".to_owned()),
        working_line: None,
    }
}

/// Drive a flow against scripted screens: `screens` answers every read in order, the gate
/// answers `gate_open` throughout. Returns the finish and the effects seen.
fn drive(flow: &mut SubmitFlow, screens: &[&str], gate_open: bool) -> (Finish, Vec<Effect>) {
    let mut effects = Vec::new();
    let mut reads = screens.iter();
    let mut last = screens.last().copied();
    let mut effect = flow.resume(Input::Begin).expect("begin");
    loop {
        effects.push(effect.clone());
        let input = match &effect {
            Effect::Capture | Effect::Watch => {
                let screen = reads.next().copied().or(last);
                last = screen;
                Input::Screen(screen)
            }
            Effect::CheckGate => Input::Gate(gate_open),
            Effect::TypeText => Input::Typed(true),
            Effect::Sleep(_) => Input::Slept,
            Effect::PressEnter => Input::EnterSent,
            Effect::Done(finish) => return (finish.clone(), effects),
        };
        effect = flow.resume(input).expect("expected input");
    }
}

#[test]
fn a_composer_that_empties_after_enter_started_a_turn() {
    let empty = claude("");
    let holding = claude(TEXT);
    let mut flow = SubmitFlow::new(TEXT, signals(), false, WriteGate::default());
    let (finish, effects) = drive(&mut flow, &[&empty, &holding, &empty], true);
    assert_eq!(finish.outcome, SubmitOutcome::Started);
    assert_eq!(
        effects.iter().filter(|e| **e == Effect::PressEnter).count(),
        1
    );
    assert!(
        flow.take_logs()
            .iter()
            .any(|log| log.starts_with("submit started"))
    );
}

#[test]
fn a_composer_that_keeps_the_text_gets_exactly_one_more_enter() {
    let empty = claude("");
    let holding = claude(TEXT);
    let mut flow = SubmitFlow::new(TEXT, signals(), false, WriteGate::default());
    let (finish, effects) = drive(&mut flow, &[&empty, &holding], true);
    assert_eq!(finish.outcome, SubmitOutcome::NotStarted);
    assert_eq!(
        effects.iter().filter(|e| **e == Effect::PressEnter).count(),
        2
    );
}

#[test]
fn an_owned_write_refuses_a_non_empty_composer_and_withholds_enter_for_unseen_text() {
    let wake = WriteGate {
        still_idle: true,
        gated: false,
    };
    let draft = claude("a person's draft");
    let mut refused = SubmitFlow::new(TEXT, signals(), true, wake);
    let (finish, effects) = drive(&mut refused, &[&draft], true);
    assert_eq!(finish.outcome, SubmitOutcome::NotWritten);
    assert!(!effects.contains(&Effect::TypeText));
    let empty = claude("");
    let mut unseen = SubmitFlow::new(TEXT, signals(), true, wake);
    let (finish, effects) = drive(&mut unseen, &[&empty], true);
    assert_eq!(
        (finish.outcome, finish.typed_unsent, finish.typed_seen),
        (SubmitOutcome::Unverified, true, false)
    );
    assert!(!effects.contains(&Effect::PressEnter));
}

#[test]
fn a_gate_closing_while_the_text_settles_leaves_it_unsent() {
    let empty = claude("");
    let mut flow = SubmitFlow::new(
        TEXT,
        signals(),
        true,
        WriteGate {
            still_idle: false,
            gated: true,
        },
    );
    let mut effect = flow.resume(Input::Begin).expect("begin");
    assert_eq!(effect, Effect::Capture);
    effect = flow.resume(Input::Screen(Some(&empty))).expect("screen");
    assert_eq!(effect, Effect::CheckGate);
    assert_eq!(flow.resume(Input::Gate(true)), Ok(Effect::TypeText));
    assert_eq!(
        flow.resume(Input::Typed(true)),
        Ok(Effect::Sleep(SHORT_SETTLE_MS))
    );
    assert_eq!(flow.resume(Input::Slept), Ok(Effect::CheckGate));
    let Ok(Effect::Done(finish)) = flow.resume(Input::Gate(false)) else {
        panic!("finished");
    };
    assert_eq!(
        (finish.outcome, finish.typed_unsent),
        (SubmitOutcome::NotWritten, true)
    );
    assert_eq!(flow.resume(Input::Slept), Err(UnexpectedInput));
}

#[test]
fn a_long_paste_waits_for_two_equal_reads() {
    let text = "x".repeat(400);
    let mut flow = SubmitFlow::new(&text, TurnSignals::default(), false, WriteGate::default());
    let (_, effects) = drive(&mut flow, &["a", "a", "b", "b", "b"], true);
    let sleeps: Vec<u64> = effects
        .iter()
        .filter_map(|effect| {
            if let Effect::Sleep(ms) = effect {
                Some(*ms)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        &sleeps[..3],
        &[SETTLE_MIN_MS, SETTLE_POLL_MS, SETTLE_POLL_MS]
    );
    assert_eq!(settle_budget_ms(400, SHORT_SETTLE_MS), 350);
    assert_eq!(settle_budget_ms(401, SHORT_SETTLE_MS), 351);
    assert_eq!(settle_budget_ms(10_000, SHORT_SETTLE_MS), SETTLE_MAX_MS);
}

#[test]
fn a_busy_line_is_no_evidence_on_a_readable_composer() {
    let busy = format!("✻ Working… (3s)\n{}", claude(TEXT));
    assert_eq!(
        turn_started(Some(&busy), TEXT, &signals(), true, true),
        Some(false)
    );
    let working = TurnSignals {
        glyph: None,
        working_line: crate::screen_regex::ScreenRegex::user("esc to interrupt").ok(),
    };
    assert_eq!(
        turn_started(Some("esc to interrupt"), TEXT, &working, false, false),
        Some(true)
    );
    assert_eq!(
        turn_started(Some("idle"), TEXT, &working, false, false),
        Some(false)
    );
    assert_eq!(turn_started(None, TEXT, &working, false, false), None);
    assert!(pastes_instead_of_keys(Some(3), "abcd"));
    assert!(!pastes_instead_of_keys(Some(3), "ab\ncd"));
    assert!(!pastes_instead_of_keys(None, "abcd"));
}
