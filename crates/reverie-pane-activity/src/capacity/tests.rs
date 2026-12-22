use super::*;

const STALL: &str = "• Earlier answer.\n\n■ Selected model is at capacity. Please try a different model.\n\n› \n\n  gpt-5 default · ~/case\n";

fn view(screen: &str) -> CapacityView<'_> {
    CapacityView {
        stopped: false,
        working: false,
        screen: Some(screen),
        glyph: "›",
    }
}

#[test]
fn reads_only_codexs_own_error_row_above_an_empty_composer() {
    assert!(
        capacity_stall_line(Some(STALL), "›").is_some_and(|line| line.starts_with("■ Selected"))
    );
    let quoted = "• It said:\n  ■ Selected model is at capacity.\n\n› \n";
    assert_eq!(capacity_stall_line(Some(quoted), "›"), None);
    let typed = STALL.replace("› \n", "› hello\n");
    assert_eq!(capacity_stall_line(Some(&typed), "›"), None);
    assert_eq!(capacity_stall_line(Some(STALL), "❯"), None);
    let upper = STALL.replace("at capacity", "AT CAPACITY");
    assert!(capacity_stall_line(Some(&upper), "›").is_some());
}

#[test]
fn schedules_backs_off_and_gives_up_once() {
    let mut retry = CapacityRetry::new(vec![10, 20]);
    for attempt in 1..=2 {
        let event = retry.check(&view(STALL));
        assert!(matches!(event, Some(CapacityEvent::Scheduled { attempt: a, .. }) if a == attempt));
        assert_eq!(retry.check(&view(STALL)), None, "a retry is already armed");
        assert_eq!(retry.fire(&view(STALL)), Fire::Send { attempt });
        assert_eq!(
            retry.sent(attempt, true),
            Some(CapacityEvent::Retried { attempt })
        );
    }
    assert!(matches!(
        retry.check(&view(STALL)),
        Some(CapacityEvent::GaveUp { attempts: 2, .. })
    ));
    assert_eq!(retry.check(&view(STALL)), None);
    assert_eq!(retry.check(&view("› \n")), None);
    assert!(matches!(
        retry.check(&view(STALL)),
        Some(CapacityEvent::Scheduled { attempt: 1, .. })
    ));
}

#[test]
fn a_pause_holds_tries_and_its_release_looks_again() {
    let mut retry = CapacityRetry::default();
    let hold = retry.pause();
    assert_eq!(retry.check(&view(STALL)), None);
    assert!(retry.release(hold));
    assert!(!retry.release(hold), "release is idempotent");
    assert!(retry.check(&view(STALL)).is_some());
    let hold = retry.pause();
    assert_eq!(retry.fire(&view(STALL)), Fire::Skip);
    retry.release(hold);
    assert_eq!(retry.fire(&view("› \n")), Fire::Forget);
}

#[test]
fn capacity_words_in_the_stream_arm_one_check() {
    let mut retry = CapacityRetry::default();
    assert!(!retry.note_output("all good"));
    assert!(retry.note_output("server_is_overloaded"));
    assert!(!retry.note_output("overloaded again"));
    assert!(retry.check_due(&view(STALL)).is_some());
    retry.destroy();
    assert!(retry.note_output("High demand"));
    assert_eq!(retry.limit(), CAPACITY_RETRY_DELAYS_MS.len());
}
