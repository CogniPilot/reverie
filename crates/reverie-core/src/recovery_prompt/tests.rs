use super::*;
use std::{
    future::ready,
    pin::pin,
    task::{Context, Poll, Waker},
};

fn run<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("fixture effects complete immediately"),
    }
}

fn composer(text: &str) -> Composer {
    Composer {
        contents: text.encode_utf16().collect(),
        working: false,
        dialog_open: false,
    }
}

fn wire(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn readiness_requires_visible_text_and_complete_terminal_controls() {
    let marker = wire("? for shortcuts");
    for control in ["\x1b(B", "\x1b[1 q", "\x1b]0;title\x07", "\x1bPdata\x1b\\"] {
        assert!(composer(&format!("?{control} for shortcuts")).ready(&marker));
    }
    for text in [
        "?\x1b[31 for shortcuts",
        "? for shortcuts\x1b[31",
        "? for shortcuts\x1bPdata",
        "\x1b]0;? for shortcuts\x07",
        "\x1b]0;title\x1b[31m? for shortcuts",
    ] {
        assert!(!composer(text).ready(&marker));
    }
    assert!(
        !Composer {
            working: true,
            ..composer("? for shortcuts")
        }
        .ready(&marker)
    );
    assert!(
        !Composer {
            dialog_open: true,
            ..composer("? for shortcuts")
        }
        .ready(&marker)
    );
}

#[test]
fn prepares_the_original_utf16_prompt_once_and_accepts_the_last_confirmation() {
    let mut sleeps = 0;
    let mut submissions = 0;
    let input = [0xd834, 10, 13, 10, u16::from(b'x')];
    let result = run(deliver(&input, Some(&wire("ready")), |effect| {
        ready(Ok::<_, ()>(match effect {
            Effect::ObserveComposer if sleeps == 0 => Evidence::Composer(composer("startup")),
            Effect::ObserveComposer => Evidence::Composer(composer("ready")),
            Effect::Submit(text) => {
                assert_eq!(text, [0xd834, 32, u16::from(b'x'), 13]);
                submissions += 1;
                Evidence::Accepted
            }
            Effect::Sleep(interval) => {
                assert_eq!(interval, 1000);
                sleeps += 1;
                Evidence::Elapsed
            }
            Effect::ObserveSubmission { check_admission } if !check_admission => {
                Evidence::Submitted
            }
            Effect::ObserveSubmission { .. } => Evidence::Pending,
        }))
    }));
    assert_eq!(result, Ok(()));
    assert_eq!(sleeps, 76);
    assert_eq!(submissions, 1);
}

#[test]
fn does_not_dispatch_after_composer_admission_is_lost() {
    let result = run(deliver(&wire("restore"), Some(&wire("ready")), |effect| {
        assert!(matches!(effect, Effect::ObserveComposer));
        ready(Ok::<_, ()>(Evidence::Unavailable))
    }));
    assert_eq!(result, Err(Failure::Canceled));
}

#[test]
fn an_unconfirmed_write_is_never_replayed() {
    let mut first = true;
    let result = run(deliver(&wire("restore"), None, |effect| {
        let evidence = if std::mem::take(&mut first) {
            assert!(matches!(effect, Effect::Submit(_)));
            Evidence::Accepted
        } else {
            assert!(matches!(effect, Effect::ObserveSubmission { .. }));
            Evidence::Unconfirmed
        };
        ready(Ok::<_, ()>(evidence))
    }));
    assert_eq!(result, Err(Failure::SubmissionUnconfirmed));
}
