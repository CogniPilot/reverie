use super::{BUFFER_MS, Capture, LimitResume, MIN_DELAY_MS, RETRY_MS, ResumeStart};
use crate::provider_usage::Reset;

const NOW: f64 = 1_700_000_000_000.0;

#[test]
fn a_replaced_reset_cannot_start_or_clear_the_current_schedule() {
    let mut resume = LimitResume {
        enabled: true,
        ..LimitResume::default()
    };
    let later = resume.observe(NOW + 600_000.0, NOW).expect("initial reset");
    let earlier = resume.observe(NOW + 400_000.0, NOW).expect("earlier reset");
    assert_eq!(resume.scheduled_at(), Some(NOW + 400_000.0 + BUFFER_MS));
    assert!(resume.begin(later.generation, true).is_none());
    assert_eq!(resume.scheduled_at(), Some(earlier.at));
    assert!(resume.observe(NOW - 1.0, NOW).is_none());
    assert!(matches!(
        resume.begin(earlier.generation, true),
        Some(ResumeStart::AlreadyWorking)
    ));
    assert_eq!(resume.scheduled_at(), None);
}

#[test]
fn a_restored_resume_admits_one_dismissal_and_one_followup() {
    let mut resume = LimitResume::default();
    let schedule = resume
        .restore(true, Some(NOW - 1.0), NOW)
        .expect("restored reset");
    let id = schedule.generation;
    assert_eq!(schedule.at, NOW + MIN_DELAY_MS);
    assert!(matches!(
        resume.begin(id, false),
        Some(ResumeStart::Dismiss)
    ));
    assert!(resume.begin(id, false).is_none());
    assert!(resume.observe(NOW - 1.0, NOW).is_none());
    assert!(!resume.finish(id));
    assert!(resume.dismissed(id));
    assert!(!resume.dismissed(id));
    assert!(!resume.dismissal_current(id));
    assert!(resume.finish(id));
    assert!(!resume.finish(id));
    assert!(resume.continue_current(id));
    assert_eq!(resume.settle(id), Some(1));
    assert!(!resume.continue_current(id));
    assert_eq!(resume.settle(id), None);
    let retry = resume
        .observe(NOW - 1.0, NOW)
        .expect("retry for a redetected limit");
    assert_eq!(retry.at, NOW + RETRY_MS);
}

#[test]
fn retiring_an_obsolete_transport_leaves_the_replacement_schedule_armed() {
    let mut resume = LimitResume::default();
    let first = resume.restore(true, Some(NOW), NOW).unwrap();
    assert!(matches!(
        resume.begin(first.generation, false),
        Some(ResumeStart::Dismiss)
    ));
    assert!(resume.dismissal_current(first.generation));
    let replacement = resume.restore(true, Some(NOW + 10_000.0), NOW).unwrap();
    resume.retire(first.generation);
    assert!(!resume.dismissal_current(first.generation));
    assert_eq!(resume.scheduled_at(), Some(replacement.at));
    resume.retire(replacement.generation);
    assert_eq!(resume.scheduled_at(), None);
}

#[test]
fn disabling_during_dismissal_invalidates_the_followup() {
    let mut resume = LimitResume::default();
    let schedule = resume.restore(true, Some(NOW), NOW).expect("initial reset");
    assert!(matches!(
        resume.begin(schedule.generation, false),
        Some(ResumeStart::Dismiss)
    ));
    assert!(resume.restore(false, None, NOW).is_none());
    let next = resume
        .restore(true, Some(NOW), NOW)
        .expect("replacement reset");
    assert!(!resume.dismissed(schedule.generation));
    resume.abandon_dismissal(schedule.generation);
    assert!(!resume.finish(schedule.generation));
    assert_eq!(resume.scheduled_at(), Some(next.at));
}

#[test]
fn scrollback_must_still_be_current_and_a_new_schedule_invalidates_an_old_report() {
    let screen = "\x1b[33mlimit\x1b[0m".encode_utf16().collect::<Vec<_>>();
    let expected = "limit".encode_utf16().collect::<Vec<_>>();
    let mut resume = LimitResume::default();
    resume.configure(true);
    let past = (NOW - 1000.0) as i64;
    assert!(
        resume
            .observe_capture(Capture::Scrollback(&screen), NOW, |clean, now| {
                assert_eq!(clean, expected);
                assert_eq!(now, NOW);
                Some(Reset {
                    at: past,
                    matched: clean,
                })
            })
            .is_none()
    );
    let live = resume
        .observe_capture(Capture::Output(&expected), NOW, |clean, _| {
            Some(Reset {
                at: past,
                matched: clean,
            })
        })
        .unwrap();
    let id = live.schedule.generation;
    assert_eq!(live.schedule.at, NOW + RETRY_MS);
    assert!(matches!(
        resume.begin(id, false),
        Some(ResumeStart::Dismiss)
    ));
    assert!(resume.dismissed(id));
    assert!(resume.finish(id));
    let next = resume.observe(NOW + 500_000.0, NOW).unwrap();
    assert_eq!(resume.settle(id), None);
    assert_eq!(resume.scheduled_at(), Some(next.at));
}
