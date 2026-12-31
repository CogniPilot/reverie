use super::*;

const TRUST_ON_NO: &str = "Quick safety check: Is this a project you created or one you trust?\n\n ❯ 1. No, exit\n   2. Yes, I trust this folder\n\n Enter to confirm · Esc to cancel\n";
const TRUST_ON_YES: &str = "Quick safety check: Is this a project you created or one you trust?\n\n   1. No, exit\n ❯ 2. Yes, I trust this folder\n\n Enter to confirm · Esc to cancel\n";
const RESUME: &str = "This session belongs to another account.\n\n ❯ 1. Exit Claude Code\n   2. Change login\n   3. Copy to new account and continue\n";
const OAUTH: &str = "Browser didn't open? Use the url below to sign in\n\nhttps://claude.example/oauth\n\n Paste code here if prompted > ";

const CODEX_LOGIN: &str = "Choose how you want to use Codex.\n  1. Sign in with ChatGPT\n> 2. Sign in with Device Code\n  3. Sign in another way\nPress enter to continue";
const TIMEOUT: &str = "device auth timed out after 15 minutes";

#[test]
fn codex_device_login_remains_a_credential_screen_after_timeout() {
    let options = ScreenReadOptions::default();
    for frame in [CODEX_LOGIN.to_owned(), format!("{CODEX_LOGIN}\n{TIMEOUT}")] {
        let reading = read_provider_screen(&frame, &options).expect("sign-in menu");
        assert_eq!(reading.screen.id, "codex-sign-in");
        assert_eq!(reading.key, None);
        let status = startup_screen_status(&reading, false, false);
        assert_eq!(status.kind, ScreenKind::Credential);
        assert_eq!(status.shown, ScreenProof::Widget);
    }
}

#[test]
fn a_quoted_device_timeout_is_not_a_live_sign_in_prompt() {
    let options = ScreenReadOptions::default();
    assert!(read_provider_screen(TIMEOUT, &options).is_none());
    let menu = CODEX_LOGIN.replace("> 2.", "  2.");
    for text in [
        format!("{menu}\n{TIMEOUT}"),
        format!("{CODEX_LOGIN}\n{TIMEOUT}\n› restored draft"),
        format!("{CODEX_LOGIN}\n{TIMEOUT}\nOther output"),
    ] {
        assert!(!read_provider_screen(&text, &options).is_some_and(|reading| reading.live));
    }
}

fn copy() -> ScreenReadOptions<'static> {
    ScreenReadOptions {
        composer_mark: Some("shift+tab"),
        composer_glyph: Some("❯"),
        cross_account: CrossAccountPolicy::Copy,
    }
}

#[test]
fn steers_the_trust_dialog_one_key_per_frame() {
    assert_eq!(trust_dialog_next_key(TRUST_ON_NO), Some(ScreenKey::Down));
    assert_eq!(
        trust_dialog_next_key(TRUST_ON_YES),
        Some(ScreenKey::Confirm)
    );
    assert!(is_trust_dialog_screen(TRUST_ON_NO));
    let reading = read_provider_screen(TRUST_ON_NO, &copy()).expect("trust");
    assert_eq!(
        (reading.screen.id, reading.key, reading.live),
        ("claude-workspace-trust", Some(ScreenKey::Down), true)
    );
}

#[test]
fn a_composer_under_a_quoted_dialog_is_no_dialog() {
    let quoted = format!(
        "{TRUST_ON_NO}\n● It asked about trust.\n────────\n❯ \n────────\n  ⏵⏵ shift+tab to cycle"
    );
    assert_eq!(read_provider_screen(&quoted, &copy()), None);
    assert!(shows_composer(&quoted, Some("shift+tab")));
    assert!(shows_composer_row(&quoted, Some("❯")));
    assert!(!shows_composer_row(TRUST_ON_NO, Some("❯")));
}

#[test]
fn a_frame_returning_after_the_launch_window_cannot_authorize_a_key() {
    let mut scan = FirstRunScan::default();
    scan.arm(0);
    assert!(scan.due(FIRST_RUN_WINDOW_MS));
    assert_eq!(
        scan.read(FIRST_RUN_WINDOW_MS + 1, TRUST_ON_YES, &copy()),
        FirstRunScanStep::Ended {
            reason: FirstRunScanEnd::Window,
            screen: None
        }
    );
}

#[test]
fn cross_account_screens_follow_the_owners_standing_answer() {
    let reading = read_provider_screen(RESUME, &copy()).expect("resume");
    assert_eq!(reading.key, Some(ScreenKey::Down));
    let ask = ScreenReadOptions {
        cross_account: CrossAccountPolicy::Ask,
        ..copy()
    };
    let reported = read_provider_screen(RESUME, &ask).expect("resume");
    assert_eq!(reported.key, None);
    assert!(reported.live);
    let status = startup_screen_status(&reported, true, false);
    assert_eq!(
        (status.kind, status.answering, status.shown),
        (ScreenKind::Decision, false, ScreenProof::Widget)
    );
    let on_copy = RESUME
        .replace(" ❯ 1. Exit", "   1. Exit")
        .replace("   3. Copy", " ❯ 3. Copy");
    assert_eq!(
        read_provider_screen(&on_copy, &copy()).and_then(|r| r.key),
        Some(ScreenKey::Confirm)
    );
}

#[test]
fn the_login_code_prompt_is_a_credential_never_typed_into() {
    let reading = read_provider_screen(OAUTH, &copy()).expect("oauth");
    assert_eq!(
        (reading.screen.id, reading.key, reading.live),
        ("claude-sign-in-code", None, true)
    );
    let typed = format!("{OAUTH}abc");
    assert!(
        !read_provider_screen(&typed, &copy())
            .expect("still named")
            .live
    );
    let text = describe_startup_screen(
        "A new session",
        &startup_screen_status(&reading, true, true),
    );
    assert!(text.contains("never answers a sign-in prompt"));
}

struct Closed;

impl StartupScanView for Closed {
    fn active(&self) -> bool {
        false
    }
    fn end_reason(&self) -> Option<FirstRunScanEnd> {
        Some(FirstRunScanEnd::Window)
    }
    fn short_of_composer(&self) -> bool {
        true
    }
    fn answering(&self, _: &str, _: u64) -> bool {
        false
    }
}

#[test]
fn an_unnamed_screen_is_reported_only_on_launch_evidence() {
    let status = read_startup_screen("Some new welcome page\n Continue", &Closed, 0, &copy())
        .expect("unknown");
    assert_eq!(status.id, "unknown-startup-screen");
    assert_eq!(read_startup_screen("", &Closed, 0, &copy()), None);
    let no_glyph = ScreenReadOptions {
        composer_glyph: None,
        ..copy()
    };
    assert_eq!(
        read_startup_screen("Some page", &Closed, 0, &no_glyph),
        None
    );
}

#[test]
fn the_scan_ends_at_the_composer_and_spends_one_budget_per_screen() {
    let limits = FirstRunScanLimits {
        max_attempts: 2,
        ..FIRST_RUN_LIMITS
    };
    let mut scan = FirstRunScan::new(limits);
    assert!(!scan.due(0));
    scan.arm(1_000);
    assert!(scan.due(1_000));
    assert!(!scan.due(1_100));
    let first = scan.read(1_000, TRUST_ON_NO, &copy());
    assert!(matches!(
        first,
        FirstRunScanStep::Press {
            key: ScreenKey::Down,
            attempt: 1,
            ..
        }
    ));
    scan.refund("claude-workspace-trust");
    assert!(matches!(
        scan.read(2_600, TRUST_ON_NO, &copy()),
        FirstRunScanStep::Press { attempt: 1, .. }
    ));
    assert!(matches!(
        scan.read(4_200, TRUST_ON_NO, &copy()),
        FirstRunScanStep::Press { attempt: 2, .. }
    ));
    assert!(matches!(
        scan.read(5_800, TRUST_ON_NO, &copy()),
        FirstRunScanStep::Ended {
            reason: FirstRunScanEnd::Attempts,
            ..
        }
    ));
    scan.arm(10_000);
    let composer = "────────\n❯ \n────────\n  ⏵⏵ shift+tab to cycle";
    assert!(matches!(
        scan.read(10_000, composer, &copy()),
        FirstRunScanStep::Ended {
            reason: FirstRunScanEnd::Composer,
            ..
        }
    ));
    assert!(!scan.short_of_composer());
    assert!(!scan.carried());
}

#[test]
fn the_window_closes_and_an_answered_screen_extends_it_once() {
    let mut scan = FirstRunScan::default();
    scan.arm(0);
    scan.read(80_000, TRUST_ON_NO, &copy());
    assert!(scan.due(130_000), "extended by a newly answered screen");
    assert!(!scan.due(FIRST_RUN_EXTENSION_MS + 80_001));
    assert_eq!(scan.end_reason(), Some(FirstRunScanEnd::Window));
    assert!(scan.claim_shape("x"));
    assert!(!scan.claim_shape("x"));
}

#[test]
fn shapes_hide_links_paths_and_tokens() {
    let shape = screen_shape(
        "Visit https://example.org/x?y=1\nKey sk-ant-abc123 in /home/someone/work\nid 0123456789abcdef0123\n\n",
    );
    assert_eq!(shape, "Visit <link> | Key <key> in <path> | id <token>");
}

#[test]
fn automated_input_never_exits_a_decision_screen() {
    let refused = |text: &str, input: &str| decision_input_refusal(text, input, &copy());
    assert_eq!(refused(RESUME, "\x1b"), Some(DecisionRefusal::Escape));
    assert_eq!(
        refused(RESUME, "\r"),
        Some(DecisionRefusal::EnterOffAccepted)
    );
    assert_eq!(refused(RESUME, ScreenKey::Down.bytes()), None);
    assert_eq!(refused(RESUME, "copy"), Some(DecisionRefusal::OtherInput));
    let on_copy = RESUME
        .replace(" ❯ 1. Exit", "   1. Exit")
        .replace("   3. Copy", " ❯ 3. Copy");
    assert_eq!(refused(&on_copy, "\r"), None);
    let confirm = "Copy this session to the new account?\n\n   1. Continue\n ❯ 2. Go Back\n";
    assert_eq!(refused(confirm, "\x1b"), Some(DecisionRefusal::Escape));
    assert_eq!(
        refused(confirm, "\r"),
        Some(DecisionRefusal::EnterOffAccepted)
    );
    assert_eq!(
        refused(TRUST_ON_NO, "\x1b"),
        None,
        "only decision screens are judged"
    );
    assert!(!decision_hold_expired(0, DECISION_FRESH_AFTER_MS - 1));
    assert!(decision_hold_expired(0, DECISION_FRESH_AFTER_MS));
}

#[test]
fn copy_steps_identify_the_selected_option_and_never_confirm_exit_or_go_back() {
    let on_login = RESUME
        .replace(" ❯ 1. Exit", "   1. Exit")
        .replace("   2. Change", " ❯ 2. Change");
    let on_copy = RESUME
        .replace(" ❯ 1. Exit", "   1. Exit")
        .replace("   3. Copy", " ❯ 3. Copy");
    let confirm = "Copy this session to the new account?\n\n   1. Continue\n ❯ 2. Go Back\n";
    let on_continue = confirm.replace(" ❯ 2.", "   2.").replace("   1.", " ❯ 1.");
    for (frame, selection, key) in [
        (RESUME, "exitclaudecode", ScreenKey::Down),
        (&on_login, "changelogin", ScreenKey::Down),
        (&on_copy, "copyto", ScreenKey::Confirm),
        (confirm, "goback", ScreenKey::Up),
        (&on_continue, "continue", ScreenKey::Confirm),
    ] {
        let step = cross_account_copy_step(frame, &copy()).expect("expected a live Copy step");
        assert_eq!((step.selection, step.key), (selection, key));
    }
    assert!(cross_account_copy_step(&format!("{RESUME}\n  shift+tab to cycle"), &copy()).is_none());
    assert!(cross_account_copy_step(&RESUME.replace('❯', " "), &copy()).is_none());
}

#[test]
fn a_decision_expires_after_continuous_reads_of_the_same_provider_widget() {
    let mut hold = CrossAccountHold::<String>::default();
    let step = cross_account_copy_step(RESUME, &copy());
    for minute in 0..15 {
        let read = hold.observe(Some("provider".into()), minute * 60_000, step);
        assert_eq!(
            read,
            Some(DecisionAge {
                held_ms: minute * 60_000,
                expired: false,
            })
        );
    }
    assert_eq!(
        hold.observe(Some("provider".into()), DECISION_FRESH_AFTER_MS, step),
        Some(DecisionAge {
            held_ms: DECISION_FRESH_AFTER_MS,
            expired: true,
        })
    );
}

#[test]
fn missing_reads_changed_binding_and_selections_reset_decision_age() {
    let mut hold = CrossAccountHold::default();
    let exit = cross_account_copy_step(RESUME, &copy());
    let selection = RESUME.replace(" ❯ 1.", "   1.").replace("   3.", " ❯ 3.");
    let copy_selected = cross_account_copy_step(&selection, &copy());
    let age = |hold: &mut CrossAccountHold, scope: &str, now, step| {
        hold.observe(Some(scope.into()), now, step)
            .map(|reading| reading.held_ms)
    };

    assert_ne!(exit, copy_selected);
    assert_eq!(age(&mut hold, "first", 0, exit), Some(0));
    assert_eq!(age(&mut hold, "first", 60_000, exit), Some(60_000));
    assert_eq!(age(&mut hold, "first", 400_000, exit), Some(0));
    assert_eq!(age(&mut hold, "first", 430_000, copy_selected), Some(0));
    assert_eq!(age(&mut hold, "second", 460_000, copy_selected), Some(0));
    assert_eq!(age(&mut hold, "second", 480_000, None), None);
    assert_eq!(age(&mut hold, "second", 450_000, copy_selected), None);
    assert_eq!(age(&mut hold, "second", 500_000, copy_selected), Some(0));
}
