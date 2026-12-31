//! The screens a provider CLI shows before its composer, which of them the Office answers,
//! and the one key that answers each (`session-first-run-screens.ts`,
//! `session-trust-dialog.ts`).
//!
//! The screens are data ([`PROVIDER_SCREENS`]). A row is answered (`Choose`: Enter only once
//! the selection sits on an accepted option, an arrow while it sits on a declined one;
//! `Continue`: Enter only while its prompt ends the screen) or only reported (`Report`: a
//! sign-in, which no key ever answers, or a decision that is the owner's). The rules that
//! keep the Office from typing into a conversation: match the compacted screen, never the
//! stream; two independent markers per screen; the live widget, not words about it; and one
//! key per frame.
mod decision;
mod read;
mod scan;
mod status;
#[cfg(test)]
mod tests;

pub use decision::{
    CrossAccountCopyStep, CrossAccountHold, DECISION_FRESH_AFTER_MS, DecisionAge, DecisionRefusal,
    cross_account_copy_step, decision_hold_expired, decision_input_refusal,
};
pub use read::{
    choose_next_key, has_screen_markers, name_provider_screen, read_provider_screen,
    shows_composer, shows_composer_row,
};
pub use scan::{
    FIRST_RUN_EXTENSION_MS, FIRST_RUN_LIMITS, FIRST_RUN_MAX_ATTEMPTS, FIRST_RUN_MAX_MS,
    FIRST_RUN_RETRY_MS, FIRST_RUN_SCAN_BYTES, FIRST_RUN_WINDOW_MS, FirstRunScan, FirstRunScanEnd,
    FirstRunScanLimits, FirstRunScanStep,
};
pub use status::{
    CROSS_ACCOUNT_OWNER_ACTION, ScreenKind, ScreenProof, StartupScanView, StartupScreenStatus,
    describe_startup_screen, read_startup_screen, screen_shape, startup_screen_status,
};

/// Ink's selection marker.
pub const SELECTION_MARK: &str = "❯";

/// The single key that moves a screen forward.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenKey {
    Down,
    Up,
    Confirm,
}

impl ScreenKey {
    /// The literal bytes, as `send-keys -l` carries them.
    pub fn bytes(self) -> &'static str {
        match self {
            Self::Down => "\x1b[B",
            Self::Up => "\x1b[A",
            Self::Confirm => "\r",
        }
    }
}

/// Why a reported screen is never answered by the table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReportReason {
    Credential,
    Decision,
}

/// The live-widget proof of a reported screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Liveness {
    /// The last selection mark sits on one of these options.
    Selection(&'static [&'static str]),
    /// This prompt is the last thing on the screen.
    Prompt(&'static str),
    /// Codex can append a device login timeout below the active sign-in menu.
    CodexSignIn,
}

/// A menu the Office answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Choose {
    /// The glyph that marks the selected option, when it is not [`SELECTION_MARK`].
    pub mark: Option<&'static str>,
    pub accept: &'static [&'static str],
    pub decline: &'static [&'static str],
}

impl Choose {
    pub fn mark(&self) -> &'static str {
        self.mark.unwrap_or(SELECTION_MARK)
    }
}

/// How a recognised screen is dealt with. Every phrase is compacted and lowercased.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenAnswer {
    Choose(Choose),
    Continue {
        anchor: &'static str,
    },
    Report {
        reason: ReportReason,
        live: Liveness,
    },
}

/// One row of the table.
#[derive(Debug, Eq, PartialEq)]
pub struct ProviderScreen {
    pub id: &'static str,
    pub label: &'static str,
    /// The screen must carry at least one phrase of each group.
    pub markers: [&'static [&'static str]; 2],
    pub answer: ScreenAnswer,
}

/// The owner's standing answer to a Claude conversation started under another account.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CrossAccountPolicy {
    /// Answer nothing; the screen is reported as the owner's decision.
    Ask,
    /// Copy the conversation to the new account and continue (the default).
    #[default]
    Copy,
}

/// What the reader is told about the CLI whose pane it reads.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScreenReadOptions<'a> {
    /// `capabilities.composerReadyMark`: a screen showing it is at its composer.
    pub composer_mark: Option<&'a str>,
    /// `capabilities.workDetect.promptGlyph`, a second sign of a conversation.
    pub composer_glyph: Option<&'a str>,
    pub cross_account: CrossAccountPolicy,
}

/// A recognised screen, as the standing answers make it, and the key that answers it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScreenReading {
    pub screen: &'static ProviderScreen,
    pub answer: ScreenAnswer,
    /// `None` for a reported screen, or a menu with nothing to steer onto.
    pub key: Option<ScreenKey>,
    /// The frame shows the screen's own widget, not only its words.
    pub live: bool,
}

const CROSS_ACCOUNT_RESUME: &str = "claude-cross-account-resume";
const CROSS_ACCOUNT_COPY: &str = "claude-cross-account-copy";

/// The workspace-trust dialog.
pub const WORKSPACE_TRUST_SCREEN: ProviderScreen = ProviderScreen {
    id: "claude-workspace-trust",
    label: "Claude's workspace trust question",
    markers: [
        &["trustthisfolder", "trustthefiles", "oneyoutrust"],
        &["entertoconfirm", "esctocancel", "2.no,exit"],
    ],
    answer: ScreenAnswer::Choose(Choose {
        mark: None,
        accept: &["yes,itrustthisfolder"],
        decline: &["no,exit"],
    }),
};

/// Every screen the Office knows. When several fit, the one whose markers sit latest wins.
pub static PROVIDER_SCREENS: [ProviderScreen; 11] = [
    ProviderScreen {
        id: "claude-theme",
        label: "Claude's theme chooser",
        markers: [
            &["choosethetextstylethatlooksbestwithyourterminal"],
            &["darkmode", "lightmode"],
        ],
        answer: ScreenAnswer::Choose(Choose {
            mark: None,
            accept: &["auto(matchterminal)", "darkmode", "lightmode"],
            decline: &[],
        }),
    },
    ProviderScreen {
        id: "claude-security-notes",
        label: "Claude's security notes",
        markers: [&["securitynotes:"], &["pressentertocontinue"]],
        answer: ScreenAnswer::Continue {
            anchor: "pressentertocontinue",
        },
    },
    WORKSPACE_TRUST_SCREEN,
    ProviderScreen {
        id: "codex-workspace-trust",
        label: "Codex's folder trust question",
        markers: [&["trustthisfolder?"], &["backtoagentcommandcenter"]],
        answer: ScreenAnswer::Choose(Choose {
            mark: Some("›"),
            accept: &["trustandcontinue"],
            decline: &["backtoagentcommandcenter"],
        }),
    },
    ProviderScreen {
        id: "claude-bypass-permissions",
        label: "Claude's Bypass Permissions warning",
        markers: [&["bypasspermissionsmode"], &["yes,iaccept"]],
        answer: ScreenAnswer::Choose(Choose {
            mark: None,
            accept: &["yes,iaccept"],
            decline: &["no,exit"],
        }),
    },
    ProviderScreen {
        id: "claude-api-key",
        label: "Claude's API key question",
        markers: [
            &["doyouwanttousethisapikey"],
            &["no(recommended)", "customapikey"],
        ],
        answer: ScreenAnswer::Choose(Choose {
            mark: None,
            accept: &["no(recommended)"],
            decline: &["yes"],
        }),
    },
    ProviderScreen {
        id: "claude-sign-in",
        label: "Claude's sign-in screen",
        markers: [
            &["selectloginmethod"],
            &["claudeaccountwithsubscription", "anthropicconsoleaccount"],
        ],
        answer: ScreenAnswer::Report {
            reason: ReportReason::Credential,
            live: Liveness::Selection(&[
                "claudeaccountwithsubscription",
                "anthropicconsoleaccount",
            ]),
        },
    },
    ProviderScreen {
        id: "claude-sign-in-code",
        label: "Claude's sign-in screen",
        markers: [&["pastecodehere"], &["signin", "login", "browser"]],
        answer: ScreenAnswer::Report {
            reason: ReportReason::Credential,
            live: Liveness::Prompt("pastecodehereifprompted>"),
        },
    },
    ProviderScreen {
        id: CROSS_ACCOUNT_RESUME,
        label: "Claude's question about a conversation from another account",
        markers: [
            &[
                "thissessionbelongstoanotheraccount",
                "startedasanotheraccount",
            ],
            &["copyto", "changelogin", "exitclaudecode"],
        ],
        answer: ScreenAnswer::Report {
            reason: ReportReason::Decision,
            live: Liveness::Selection(&["exitclaudecode", "changelogin", "copyto"]),
        },
    },
    ProviderScreen {
        id: CROSS_ACCOUNT_COPY,
        label: "Claude's question about copying a conversation to another account",
        markers: [&["copythissessionto"], &["goback"]],
        answer: ScreenAnswer::Report {
            reason: ReportReason::Decision,
            live: Liveness::Selection(&["continue", "goback"]),
        },
    },
    ProviderScreen {
        id: "codex-sign-in",
        label: "Codex's sign-in screen",
        markers: [
            &["welcometocodex", "choosehowyouwanttousecodex"],
            &["signinwithchatgpt"],
        ],
        answer: ScreenAnswer::Report {
            reason: ReportReason::Credential,
            live: Liveness::CodexSignIn,
        },
    },
];

/// The owner's `copy` answer to each cross-account screen: down past Exit and Change login
/// to Copy, and up from Go Back to Continue. Exit and Go Back are never confirmed.
pub fn cross_account_copy(id: &str) -> Option<Choose> {
    match id {
        CROSS_ACCOUNT_RESUME => Some(Choose {
            mark: None,
            accept: &["copyto"],
            decline: &["exitclaudecode", "changelogin"],
        }),
        CROSS_ACCOUNT_COPY => Some(Choose {
            mark: None,
            accept: &["continue"],
            decline: &["goback"],
        }),
        _ => None,
    }
}

/// The row as the owner's standing answer makes it.
pub fn standing_answer(screen: &ProviderScreen, policy: CrossAccountPolicy) -> ScreenAnswer {
    match (policy, cross_account_copy(screen.id)) {
        (CrossAccountPolicy::Copy, Some(copy)) => ScreenAnswer::Choose(copy),
        _ => screen.answer,
    }
}

/// `session-trust-dialog.ts`: the workspace-trust row's words are on screen.
pub fn is_trust_dialog_screen(text: &str) -> bool {
    has_screen_markers(text, &WORKSPACE_TRUST_SCREEN)
}

/// `session-trust-dialog.ts`: the key that moves the trust dialog toward "Yes".
pub fn trust_dialog_next_key(text: &str) -> Option<ScreenKey> {
    match &WORKSPACE_TRUST_SCREEN.answer {
        ScreenAnswer::Choose(choose) => choose_next_key(text, choose),
        _ => None,
    }
}
