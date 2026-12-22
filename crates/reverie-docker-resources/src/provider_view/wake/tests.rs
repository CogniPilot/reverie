use super::*;
use crate::provider_view::Selection;
use std::os::unix::process::ExitStatusExt;

const EMPTY: &str = "› \n\nGPT-6-Astra default · /reverie_workspace\n  ? for shortcuts\n";
const OBSERVED: &str = "10|$0|@1|%2|30|0|1|1|0|2|0|120|24|codex\n";
const PROMPT: &str =
    "Reverie: new chat messages are waiting. Read them with reverie agent chat read.";

fn pane() -> Pane {
    Pane {
        selection: Selection {
            pane: "%2".into(),
            pid: 30,
            hooks: None,
        },
        start: 77,
    }
}

fn frame(screen: impl Into<String>) -> Frame {
    Frame {
        guard: CaptureGuard::parse(OBSERVED, &pane(), |command| command == "codex").unwrap(),
        screen: screen.into(),
    }
}

#[test]
fn the_guard_binds_focus_and_rejects_inactive_windows_and_other_programs() {
    let pane = pane();
    let snapshot = CaptureGuard::parse(OBSERVED, &pane, |command| command == "codex").unwrap();
    assert!(snapshot.condition().contains("#{==:#{pane_id},%2}"));
    assert!(snapshot.condition().contains("#{==:#{cursor_x},2}"));
    for unexpected in [
        OBSERVED.replace("codex", "bash"),
        OBSERVED.replace("|@1|%2|", "|@1|%3|"),
        OBSERVED.replace("|@1|%2|", "|@1,1|%2|"),
        OBSERVED.replace("|30|0|1|1|0|", "|30|0|1|0|0|"),
        OBSERVED.replace("|30|0|1|1|0|", "|30|0|1|1|1|"),
        OBSERVED.replace("|2|0|120|24|", "|120|0|120|24|"),
    ] {
        assert!(CaptureGuard::parse(&unexpected, &pane, |command| command == "codex").is_err());
    }
}

#[test]
fn staging_and_enter_require_different_composer_facts() {
    let prompt = WakePrompt::parse(PROMPT).unwrap();
    let glyph = Provider::Codex.glyph().unwrap();
    assert_eq!(
        frame(EMPTY).evidence(prompt.as_str(), glyph),
        Key::Stage.required()
    );
    let staged = EMPTY.replacen("› ", &format!("› {PROMPT}"), 1);
    assert_eq!(
        frame(&staged).evidence(prompt.as_str(), glyph),
        Key::Enter.required()
    );
    let edited = staged.replacen("Reverie:", "Something else:", 1);
    assert_eq!(
        frame(edited).evidence(prompt.as_str(), glyph),
        PromptEvidence::Unverified
    );
    assert!(ready_for_wake(EMPTY, glyph));
    assert!(ready_for_wake(
        &format!("{EMPTY}{}", "\n".repeat(30)),
        glyph
    ));
    assert!(!ready_for_wake(
        &format!("working (Esc to interrupt)\n{EMPTY}"),
        glyph
    ));
    assert!(!ready_for_wake(
        "› \nGPT-6-Astra default · /reverie_workspace",
        glyph
    ));
}

#[test]
fn plan_activity_requires_the_focused_empty_composer_and_idle_chrome() {
    let glyph = Provider::Codex.glyph().unwrap();
    assert_eq!(frame(EMPTY).plan_activity(glyph), PlanActivity::Idle);
    for screen in [
        format!("Working (Esc to interrupt)\n{EMPTY}"),
        EMPTY.replacen("› ", "› unsent draft", 1),
        format!("\n{EMPTY}"),
        "› \n".to_owned(),
    ] {
        assert_eq!(
            frame(screen).plan_activity(glyph),
            PlanActivity::Unconfirmed
        );
    }
}

#[test]
fn incomplete_effect_replies_remain_uncertain() {
    let response = |status, stdout: &str| super::super::command::Output {
        status: std::process::ExitStatus::from_raw(status),
        stdout: stdout.to_owned(),
        stderr: String::new(),
    };
    assert_eq!(
        effect_outcome(Ok(response(0, "reverie-wake-applied\n"))),
        "issued"
    );
    assert_eq!(
        effect_outcome(Ok(response(0, "reverie-wake-refused\n"))),
        "refused"
    );
    assert_eq!(effect_outcome(Ok(response(0, ""))), "uncertain");
    assert_eq!(
        effect_outcome(Ok(response(256, "reverie-wake-refused\n"))),
        "uncertain"
    );
    assert_eq!(effect_outcome(Err(REFUSED)), "uncertain");
}

#[test]
fn goal_observation_requires_an_idle_composer_and_the_provider_status_row() {
    use reverie_core::assignment_goal::Indicator;

    let rule = "────────────";
    let status = "             ◎ /goal active (3h)";
    let view = |row: &str, composer: &str, footer: &str| Frame {
        guard: CaptureGuard::parse(
            &OBSERVED.replace("|2|0|120|24|codex", "|2|3|120|24|claude"),
            &pane(),
            |command| command == "claude",
        )
        .unwrap(),
        screen: format!(
            "{}\n{row}\n{rule} Ada ─\n❯ {composer}\n{rule}\n  Opus 5.5\n{footer}\n",
            status
        ),
    };
    let footer = "  ⏵⏵ shift+tab to cycle";
    let active = Indicator::Active {
        max_age_ms: Some(14_400_000.0),
    };
    assert_eq!(
        view(status, "", footer)
            .goal(false, false)
            .unwrap()
            .indicator(),
        Some(active)
    );
    let shell = "  ⏵⏵ bypass permissions on · 1 shell · ↓ to manage";
    let compact = format!("  2% until auto-compact · {}", status.trim());
    assert_eq!(
        view(&compact, "", shell)
            .goal(false, false)
            .unwrap()
            .indicator(),
        Some(active)
    );
    let idle = view(status, "", footer).goal(false, true).unwrap();
    assert!(!idle.idle().unwrap().background());
    let mut later = view("  ◎ /goal active (4h)", "", footer);
    assert_eq!(later.goal(false, true).unwrap().idle(), idle.idle());
    later.screen = later.screen.replacen(status, "● New output", 1);
    assert_ne!(later.goal(false, true).unwrap().idle(), idle.idle());
    assert!(
        view(&compact, "", shell)
            .goal(false, true)
            .unwrap()
            .idle()
            .unwrap()
            .background()
    );
    let mut busy = view(&compact, "", shell);
    busy.screen = busy
        .screen
        .replacen(status, "✻ Actualizing… (3s · ↓ 66 tokens)", 1);
    assert!(busy.goal(false, false).is_none());
    busy.screen.push_str("Extra usage\n");
    let money = busy.goal(true, false).unwrap();
    assert!(money.indicator().is_none());
    assert_eq!(
        money.usage(),
        Some(reverie_contracts::provider_usage::ScreenUsage::ExtraUsage)
    );
    assert_eq!(
        view("", "", footer).goal(false, false).unwrap().indicator(),
        Some(Indicator::Absent)
    );
    assert!(
        view(&format!("● Quoted: {}", status.trim()), "", footer)
            .goal(false, false)
            .is_none()
    );
    assert!(
        view(status, "a real draft", footer)
            .goal(false, false)
            .is_none()
    );
    assert!(
        view(status, "", "✻ Working… (3s · Esc to interrupt)")
            .goal(false, false)
            .is_none()
    );
    let mut missing_rule = view(status, "", footer);
    missing_rule.screen = missing_rule.screen.replace(rule, "historical output");
    assert!(missing_rule.goal(false, false).is_none());
    let mut dialog = view(status, "", footer);
    dialog.screen.push_str("Esc to cancel · Enter to confirm\n");
    assert!(dialog.goal(false, false).is_none());
}
