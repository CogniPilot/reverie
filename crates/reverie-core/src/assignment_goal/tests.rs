use super::*;

const NOW: f64 = 24.0 * 60.0 * MINUTE;

fn observation() -> Observation<'static> {
    Observation {
        desired: None,
        record: None,
        indicator: Indicator::Absent,
        now: NOW,
        new_conversation_at: 0.0,
        seen_set_at: None,
        lost_to_sign_in: false,
    }
}

fn record(state: State) -> Record<'static> {
    Record {
        goal: Shown {
            text: &[0xd800],
            items: &[&[b'i' as u16]],
            at: NOW - 30.0 * MINUTE,
            key: None,
        },
        state,
        previous: None,
    }
}

#[test]
fn prompt_keeps_board_order_and_membership_when_titles_exceed_the_budget() {
    let ids: Vec<Vec<u16>> = ["i-3", "i-2", "i-1"]
        .map(|id| id.encode_utf16().collect())
        .into();
    let title: Vec<u16> = format!("token=example-secret “{}”", "😀".repeat(26))
        .encode_utf16()
        .collect();
    let cards = ids
        .iter()
        .enumerate()
        .map(|(index, id)| prompt::Card {
            id,
            title: &title,
            status: if index == 0 { "doing" } else { "todo" },
        })
        .collect::<Vec<_>>();
    let assembled = prompt::assemble(&cards).unwrap();
    let text = String::from_utf16_lossy(&assembled.text);
    assert!(assembled.text.len() <= prompt::MAX_GOAL_UNITS);
    assert_eq!(assembled.items, [&ids[0][..], &ids[1][..]]);
    assert_eq!(assembled.total, 3);
    assert_eq!(
        String::from_utf16(&assembled.key).unwrap(),
        "i-1:todo,i-2:todo,i-3:doing"
    );
    assert!(text.contains("i-3 \"token=[redacted] '"));
    assert!(text.contains("and 1 more (reverie board show --mine --status doing,todo)"));
    assert!(text.ends_with("Report the dependency once (reverie agent chat say --room reverie)."));
}

#[test]
fn paid_usage_override_keeps_subscription_and_per_use_admission() {
    use billing::{Billing, ExtraUsage, Screen};

    let mut facts = Billing {
        subscription: true,
        readable: true,
        pay_per_use: false,
        extra_usage: ExtraUsage::Unknown,
        limit_at: Some(NOW),
    };
    assert_eq!(
        facts.refusal(NOW, false, Screen::ExtraUsage),
        Some("the office cannot tell whether extra (paid) usage was seen on its plan")
    );
    assert_eq!(facts.refusal(NOW, true, Screen::Limit), None);
    facts.pay_per_use = true;
    assert_eq!(
        facts.refusal(NOW, true, Screen::Limit),
        Some("its plan bills per use")
    );
    facts.readable = false;
    assert_eq!(
        facts.refusal(NOW, true, Screen::Limit),
        Some("the office cannot read how its plan bills")
    );
    facts.subscription = false;
    assert_eq!(
        facts.refusal(NOW, true, Screen::Limit),
        Some("it runs on an API key or an endpoint of its own, which bills per use")
    );
}

#[test]
fn billing_holds_expire_at_their_boundaries() {
    use billing::{Billing, ExtraUsage, Screen};

    let now = 14.0 * NOW;
    let facts = Billing {
        subscription: true,
        readable: true,
        pay_per_use: false,
        extra_usage: ExtraUsage::ObservedAt(now - 7.0 * NOW),
        limit_at: Some(now - 5.0 * 60.0 * MINUTE),
    };
    assert_eq!(facts.refusal(now, false, Screen::NoWarning), None);
    assert_eq!(
        facts.refusal(now, false, Screen::Limit),
        Some("its plan is at a usage limit")
    );
    assert_eq!(
        facts.refusal(now - 1.0, false, Screen::NoWarning),
        Some("extra (paid) usage was seen on its plan this week")
    );
    let facts = Billing {
        extra_usage: ExtraUsage::NeverObserved,
        ..facts
    };
    assert_eq!(
        facts.refusal(now - 1.0, false, Screen::NoWarning),
        Some("its plan reached a usage limit in the last five hours")
    );
}

#[test]
fn current_screen_requires_proof_before_clearing() {
    let active = Indicator::Active { max_age_ms: None };
    let known = record(State::Set);
    assert_eq!(
        (Observation {
            record: Some(known),
            indicator: active,
            ..observation()
        })
        .plan(),
        Plan::Clear,
    );
    assert!(matches!(
        (Observation {
            record: Some(known),
            indicator: active,
            seen_set_at: Some(NOW - MINUTE),
            ..observation()
        })
        .plan(),
        Plan::Leave {
            update: Some(Update {
                state: State::Superseded,
                ..
            }),
            ..
        },
    ));
}

#[test]
fn clearing_requires_an_active_indicator_whose_age_covers_the_original_start() {
    let now = 100_000;
    let matching = Indicator::Active {
        max_age_ms: Some(30_000.0),
    };
    let replacement = Indicator::Active {
        max_age_ms: Some(3_000.0),
    };
    assert!(matching.covers_start(now, 70_000));
    assert!(replacement.covers_start(now, 94_000));
    assert!(!matching.covers_start(now, now + 1));
    assert!(!replacement.covers_start(now, 70_000));
    assert!(!Indicator::Absent.covers_start(now, 70_000));
    assert!(!Indicator::Active { max_age_ms: None }.covers_start(now, 70_000));
}

#[test]
fn stopped_goal_retries_only_after_new_context_or_repaired_sign_in() {
    let known = record(State::Set);
    let mut input = Observation {
        desired: Some(Desired {
            text: &[],
            items: known.goal.items,
            total: 1,
            key: &[],
        }),
        record: Some(known),
        ..observation()
    };
    assert!(matches!(
        (Observation { ..input }).plan(),
        Plan::Wait {
            update: Some(Update {
                state: State::Ended,
                ..
            }),
            ..
        },
    ));
    input.lost_to_sign_in = true;
    assert_eq!(
        (Observation { ..input }).plan(),
        Plan::Set {
            shown: None,
            after_sign_in: true
        }
    );
    input.new_conversation_at = NOW;
    assert_eq!(
        input.plan(),
        Plan::Set {
            shown: None,
            after_sign_in: false
        }
    );
}

#[test]
fn open_goal_keeps_latest_pane_event_and_read_window() {
    let active = "\x1b[32m◎\u{a0}/GOAL PAUSED (3 H)\x1b[0m";
    assert_eq!(
        indicator(active),
        Indicator::Active {
            max_age_ms: Some(240.0 * MINUTE)
        }
    );
    assert_eq!(
        indicator(&format!("{active}{}", "\n".repeat(15))),
        Indicator::Absent
    );
    let failure = "Goal cleared after an\n unrecoverable error (authentication failed)";
    assert!(lost_to_sign_in(&format!("Goal set: earlier\n{failure}")));
    assert!(!lost_to_sign_in(&format!("{failure}\nGoal set: later")));
}

#[test]
fn resumes_use_wait_for_activity_and_forget_old_attempts() {
    let mut stall = Stall {
        idle_since: NOW - 120.0 * MINUTE,
        background: true,
        now: NOW,
        resumed: Some(Resume {
            count: 2,
            last_at: NOW - 15.0 * MINUTE,
        }),
    };
    assert_eq!(stall.due_at(), Some(NOW + 45.0 * MINUTE));
    stall.resumed = Some(Resume {
        count: 5,
        last_at: NOW - FORGET_RESUMES,
    });
    assert_eq!(stall.due_at(), Some(NOW + 30.0 * MINUTE));
    let sent = Resume::sent(NOW, NOW + 2.0, stall.resumed);
    assert_eq!((sent.count, sent.last_at), (1, NOW + 2.0));
}
