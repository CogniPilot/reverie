use super::*;

#[tokio::test]
async fn all_original_receivers_get_the_first_verdict_even_after_sender_retirement() {
    let mut replies = ProbeReplies::default();
    replies.start(7).unwrap();
    assert!(replies.start(7).is_err());
    let first = replies.subscribe(7);
    let second = replies.subscribe(7);
    replies.settle(
        7,
        ProbeResult::Observed {
            working: Some(false),
        },
    );
    replies.settle(7, ProbeResult::Rejected);
    replies.release(7);
    let expected = ProbePoll::Complete {
        result: ProbeResult::Observed {
            working: Some(false),
        },
    };
    assert_eq!(poll(first).await, expected);
    assert_eq!(poll(second).await, expected);
}

#[tokio::test(start_paused = true)]
async fn pending_poll_does_not_discard_the_original_and_release_wakes_a_canceled_reader() {
    let mut replies = ProbeReplies::default();
    replies.start(7).unwrap();
    assert_eq!(poll(replies.subscribe(7)).await, ProbePoll::Pending);
    let pending = replies.subscribe(7);
    replies.release(7);
    assert_eq!(
        poll(pending).await,
        ProbePoll::Complete {
            result: ProbeResult::Unknown
        }
    );
}
