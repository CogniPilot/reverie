use super::*;

const NOW: f64 = 9_000_000.0;
const POLICY: Policy = Policy {
    room_five_hour: 80.0,
    room_weekly: 90.0,
    extra_usage_ms: 1200.0,
    failed_target_ms: 300.0,
};
const SELECT: Selection<'_> = Selection {
    current_id: "own",
    current_provider: "anthropic",
    last_resort: true,
};

fn plan(id: &str) -> Candidate<'_> {
    Candidate {
        id,
        provider: "anthropic",
        signed_in: true,
        unusable: false,
        five_hour: Some(20.0),
        weekly: Some(40.0),
        pay_per_use: false,
        harness: true,
        occupants: 1,
        extra_usage_at: None,
        failed_at: None,
        veto: None,
    }
}

#[test]
fn uses_provider_then_load_headroom_and_utf16_id_order() {
    let plans = [
        plan("own"),
        Candidate {
            provider: "openai",
            occupants: 0,
            ..plan("small")
        },
        Candidate {
            occupants: 2,
            ..plan("busy")
        },
        Candidate {
            weekly: Some(70.0),
            ..plan("fuller")
        },
        plan("\u{e000}"),
        plan("\u{1f680}"),
    ];
    let decision = decide(&plans, NOW, &POLICY, Some(SELECT));
    assert_eq!(
        decision.destination,
        Some(Destination {
            index: 5,
            same_provider: true,
            last_resort: false
        })
    );
    assert!(decision.refusals.iter().all(Option::is_none));
}

#[test]
fn orders_refusals_and_recovers_after_the_exact_cooldown() {
    let plans = [
        Candidate {
            pay_per_use: true,
            harness: false,
            ..plan("metered")
        },
        Candidate {
            harness: false,
            signed_in: false,
            ..plan("missing")
        },
        Candidate {
            unusable: true,
            signed_in: false,
            ..plan("unusable")
        },
        Candidate {
            signed_in: false,
            ..plan("out")
        },
        Candidate {
            extra_usage_at: Some(NOW),
            failed_at: Some(NOW),
            ..plan("extra")
        },
        Candidate {
            weekly: Some(90.0),
            failed_at: Some(NOW),
            ..plan("full")
        },
        Candidate {
            failed_at: Some(NOW - 299.0),
            ..plan("failed")
        },
        Candidate {
            failed_at: Some(NOW - 300.0),
            extra_usage_at: Some(NOW - 1200.0),
            ..plan("room")
        },
        Candidate {
            veto: Some("a recorded limit still applies"),
            ..plan("limit")
        },
    ];
    let decision = decide(&plans, NOW, &POLICY, Some(SELECT));
    assert_eq!(decision.destination.unwrap().index, 7);
    assert_eq!(
        decision.refusals,
        [
            Some(Refusal::PayPerUse),
            Some(Refusal::NoHarness),
            Some(Refusal::Unusable),
            Some(Refusal::SignedOut),
            Some(Refusal::ExtraUsage),
            Some(Refusal::NearLimit {
                five_hour: 20.0,
                weekly: 90.0
            }),
            Some(Refusal::RecentFailure),
            None,
            Some(Refusal::Veto("a recorded limit still applies")),
        ]
    );
}

#[test]
fn tries_every_read_account_before_last_resort_and_preserves_the_strict_reasons() {
    let unread = Candidate {
        five_hour: None,
        ..plan("unread")
    };
    let known = Candidate {
        provider: "openai",
        ..plan("known")
    };
    let blocked = Candidate {
        five_hour: None,
        failed_at: Some(NOW),
        ..plan("blocked")
    };
    let cases = [unread, known, blocked];
    let strict_choice = decide(&cases, NOW, &POLICY, Some(SELECT));
    assert_eq!(
        strict_choice.destination,
        Some(Destination {
            index: 1,
            same_provider: false,
            last_resort: false
        })
    );
    let fallback = [cases[0], cases[2]];
    let loose = decide(&fallback, NOW, &POLICY, Some(SELECT));
    assert_eq!(
        loose.destination,
        Some(Destination {
            index: 0,
            same_provider: true,
            last_resort: true
        })
    );
    assert_eq!(
        loose.refusals,
        [Some(Refusal::UsageUnread), Some(Refusal::UsageUnread)]
    );
    assert!(
        decide(&fallback[1..], NOW, &POLICY, Some(SELECT))
            .destination
            .is_none()
    );
    assert!(decide(&fallback, NOW, &POLICY, None).destination.is_none());
}
