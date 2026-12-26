//! The paired Office reads requested pane frames and issues only the keys selected by the Rust scan.
use super::deadline::OfficePaneDeadline;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::boxed_provider::DecisionSelection;
use reverie_core::terminal_composer::MAX_SCREEN_UNITS;
use reverie_pane_activity::first_run::{
    CrossAccountHold, CrossAccountPolicy, FIRST_RUN_SCAN_BYTES, FirstRunScan, FirstRunScanEnd,
    FirstRunScanLimits, FirstRunScanStep, ProviderScreen, ScreenReadOptions, StartupScanView,
    StartupScreenStatus, cross_account_copy_step, decision_input_refusal, name_provider_screen,
    read_startup_screen, screen_shape, shows_composer, startup_screen_status,
};

mod reads;
use reads::FirstRunReads;

#[napi(object)]
pub struct OfficeScanLimits {
    pub window_ms: u32,
    pub extension_ms: u32,
    pub max_ms: u32,
    pub retry_ms: u32,
    pub max_attempts: u32,
}

#[napi(object)]
pub struct OfficeScreenOptions {
    pub composer_mark: Option<String>,
    pub composer_glyph: Option<String>,
    pub ask_cross_account: bool,
}

impl OfficeScreenOptions {
    fn options(&self) -> ScreenReadOptions<'_> {
        ScreenReadOptions {
            composer_mark: self.composer_mark.as_deref(),
            composer_glyph: self.composer_glyph.as_deref(),
            cross_account: if self.ask_cross_account {
                CrossAccountPolicy::Ask
            } else {
                CrossAccountPolicy::Copy
            },
        }
    }
}

#[napi(object)]
pub struct OfficeScanScreen {
    pub id: String,
    pub label: String,
}

impl From<&ProviderScreen> for OfficeScanScreen {
    fn from(screen: &ProviderScreen) -> Self {
        Self {
            id: screen.id.into(),
            label: screen.label.into(),
        }
    }
}

#[napi(object)]
pub struct OfficeScanStep {
    pub action: String,
    pub screen: Option<OfficeScanScreen>,
    pub attempt: Option<u32>,
    pub key: Option<String>,
    pub reason: Option<String>,
}

impl From<FirstRunScanStep> for OfficeScanStep {
    fn from(step: FirstRunScanStep) -> Self {
        let (action, screen, attempt, key, reason) = match step {
            FirstRunScanStep::Nothing(screen) => ("none", screen, None, None, None),
            FirstRunScanStep::Ended { screen, reason } => {
                ("ended", screen, None, None, Some(reason.code()))
            }
            FirstRunScanStep::Press {
                screen,
                attempt,
                key,
            } => (
                "press",
                Some(screen),
                Some(attempt),
                Some(key.bytes()),
                None,
            ),
        };
        Self {
            action: action.into(),
            screen: screen.map(Into::into),
            attempt,
            key: key.map(Into::into),
            reason: reason.map(Into::into),
        }
    }
}

#[napi(object)]
pub struct OfficeStartupStatus {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub answering: bool,
    pub shown: String,
    pub reset_at: Option<f64>,
}

impl From<StartupScreenStatus> for OfficeStartupStatus {
    fn from(status: StartupScreenStatus) -> Self {
        Self {
            id: status.id.into(),
            label: status.label.into(),
            kind: status.kind.code().into(),
            answering: status.answering,
            shown: status.shown.code().into(),
            reset_at: status.reset_at,
        }
    }
}

fn milliseconds(now: f64) -> u64 {
    // Keep a browser clock within exact integer range, with room for the deadline.
    now.clamp(0.0, 9_007_199_254_740_991.0) as u64
}

#[napi]
pub fn office_named_startup_screen(
    screen: Utf16String,
    options: OfficeScreenOptions,
) -> Option<OfficeStartupStatus> {
    let text = super::terminal_composer::decode(&screen, MAX_SCREEN_UNITS)?;
    let reading = name_provider_screen(&text, &options.options())?;
    Some(startup_screen_status(&reading, false, false).into())
}

#[napi]
pub fn office_startup_screen_shape(screen: Utf16String) -> String {
    super::terminal_composer::decode(&screen, MAX_SCREEN_UNITS)
        .map(|text| screen_shape(&text))
        .unwrap_or_default()
}

#[napi]
pub fn office_decision_input_refused(screen: Utf16String, input: String, glyph: String) -> bool {
    let Some(screen) = super::terminal_composer::decode(&screen, MAX_SCREEN_UNITS) else {
        return true;
    };
    let options = ScreenReadOptions {
        composer_glyph: Some(&glyph),
        ..ScreenReadOptions::default()
    };
    decision_input_refusal(&screen, &input, &options).is_some()
}

#[napi(object, object_from_js = false)]
pub struct OfficeCrossAccountCopyStep {
    pub screen: String,
    pub label: String,
    pub selection: String,
    pub key: String,
}

#[napi]
pub fn office_cross_account_copy_step(
    screen: Utf16String,
    options: OfficeScreenOptions,
) -> Option<OfficeCrossAccountCopyStep> {
    let text = super::terminal_composer::decode(&screen, MAX_SCREEN_UNITS)?;
    let step = cross_account_copy_step(&text, &options.options())?;
    Some(OfficeCrossAccountCopyStep {
        screen: step.screen.id.to_owned(),
        label: step.screen.label.to_owned(),
        selection: step.selection.to_owned(),
        key: step.key.bytes().to_owned(),
    })
}

#[napi]
pub struct OfficeFirstRunScan {
    scan: FirstRunScan,
    decision: CrossAccountHold,
    reads: FirstRunReads,
}

#[napi(object, object_from_js = false)]
pub struct OfficeDecisionAge {
    pub held_ms: f64,
    pub expired: bool,
}

#[napi]
impl OfficeFirstRunScan {
    #[napi(constructor)]
    pub fn new(limits: Option<OfficeScanLimits>) -> Self {
        let scan = limits.map_or_else(FirstRunScan::default, |limits| {
            FirstRunScan::new(FirstRunScanLimits {
                window_ms: u64::from(limits.window_ms),
                extension_ms: u64::from(limits.extension_ms),
                max_ms: u64::from(limits.max_ms),
                retry_ms: u64::from(limits.retry_ms),
                max_attempts: limits.max_attempts,
            })
        });
        Self {
            scan,
            decision: CrossAccountHold::default(),
            reads: FirstRunReads::default(),
        }
    }

    #[napi(getter)]
    pub fn retry_delay_ms(&self) -> f64 {
        self.scan.retry_delay_ms() as f64
    }

    #[napi(getter)]
    pub fn capture_units(&self) -> u32 {
        FIRST_RUN_SCAN_BYTES as u32
    }

    #[napi]
    pub fn arm(&mut self, now: f64) {
        self.reads.stop();
        self.decision.clear();
        self.scan.arm(milliseconds(now));
    }

    #[napi]
    pub fn attached(&mut self) {
        self.reads.receipts.clear();
        self.decision.clear();
        self.scan.attached();
    }

    #[napi]
    pub fn carried(&mut self) -> bool {
        self.scan.carried()
    }

    #[napi(getter)]
    pub fn short_of_composer(&self) -> bool {
        self.scan.short_of_composer()
    }

    #[napi]
    pub fn composer_seen(&mut self) {
        self.reads.stop();
        self.decision.clear();
        self.scan.composer_seen();
    }

    #[napi]
    pub fn claim_shape(&mut self, id: String) -> bool {
        self.scan.claim_shape(&id)
    }

    #[napi(getter)]
    pub fn active(&self) -> bool {
        self.scan.active()
    }

    #[napi(getter)]
    pub fn end_reason(&self) -> Option<&'static str> {
        self.scan.end_reason().map(FirstRunScanEnd::code)
    }

    #[napi]
    pub fn disarm(&mut self) {
        self.reads.stop();
        self.decision.clear();
        self.scan.disarm();
    }

    #[napi]
    pub fn due(&mut self, now: f64) -> bool {
        let due = self.scan.due(milliseconds(now));
        if !self.scan.active() {
            self.reads.stop();
        }
        due
    }

    #[napi]
    pub fn next_retry(&mut self) -> Option<OfficePaneDeadline> {
        if !self.scan.active() {
            return None;
        }
        self.reads.schedule(self.scan.retry_delay_ms())
    }

    #[napi]
    pub fn claim_read(&mut self, now: f64, input_held: bool, retry: Option<u32>) -> Option<u32> {
        if retry.is_some_and(|id| !self.reads.finish_retry(id)) || input_held || !self.due(now) {
            return None;
        }
        self.reads.claim()
    }

    #[napi]
    pub fn discard_read(&mut self, claim: u32) {
        self.reads.receipts.discard_read(claim);
    }

    #[napi]
    pub fn answering(&self, id: String, now: f64) -> bool {
        self.scan.answering(&id, milliseconds(now))
    }

    #[napi]
    pub fn read(
        &mut self,
        now: f64,
        screen: Utf16String,
        options: OfficeScreenOptions,
    ) -> OfficeScanStep {
        self.read_frame(now, screen, options).into()
    }

    #[napi]
    pub fn read_claimed(
        &mut self,
        claim: u32,
        now: f64,
        screen: Utf16String,
        options: OfficeScreenOptions,
    ) -> OfficeScanStep {
        if !self.reads.receipts.read_current(claim) {
            return FirstRunScanStep::Nothing(None).into();
        }
        let step = self.read_frame(now, screen, options);
        if let FirstRunScanStep::Press { screen, .. } = step {
            if !self.reads.receipts.select_key(claim, screen.id) {
                return FirstRunScanStep::Nothing(None).into();
            }
        } else {
            self.reads.receipts.discard_read(claim);
        }
        step.into()
    }

    #[napi]
    pub fn claim_key(&mut self, claim: u32) -> bool {
        self.reads.receipts.claim_key(claim)
    }

    #[napi]
    pub fn key_current(&self, claim: u32) -> bool {
        self.reads.receipts.key_current(claim)
    }

    fn read_frame(
        &mut self,
        now: f64,
        screen: Utf16String,
        options: OfficeScreenOptions,
    ) -> FirstRunScanStep {
        let Some(screen) = super::terminal_composer::decode(&screen, MAX_SCREEN_UNITS) else {
            return FirstRunScanStep::Nothing(None);
        };
        let step = self
            .scan
            .read(milliseconds(now), &screen, &options.options());
        if !self.scan.active() {
            self.reads.stop();
        }
        step
    }

    #[napi]
    pub fn startup(
        &mut self,
        now: f64,
        screen: Utf16String,
        options: OfficeScreenOptions,
    ) -> Option<OfficeStartupStatus> {
        let screen = super::terminal_composer::decode(&screen, MAX_SCREEN_UNITS)?;
        let options = options.options();
        if shows_composer(&screen, options.composer_mark) {
            self.composer_seen();
        }
        read_startup_screen(&screen, &self.scan, milliseconds(now), &options).map(Into::into)
    }

    #[napi]
    pub fn observe_decision(
        &mut self,
        now: f64,
        scope: Option<String>,
        screen: Option<Utf16String>,
        options: OfficeScreenOptions,
        boxed_report: Option<String>,
    ) -> Option<OfficeDecisionAge> {
        let reported_selection = boxed_report.as_deref().and_then(DecisionSelection::decode);
        let step = screen
            .filter(|_| options.ask_cross_account && scope.is_some())
            .and_then(|text| super::terminal_composer::decode(&text, MAX_SCREEN_UNITS))
            .and_then(|text| cross_account_copy_step(&text, &options.options()))
            .filter(|step| {
                let observed_selection =
                    DecisionSelection::from_widget(step.screen.id, step.selection);
                boxed_report.is_none()
                    || (reported_selection.is_some() && reported_selection == observed_selection)
            });
        let age = self.decision.observe(scope, milliseconds(now), step)?;
        Some(OfficeDecisionAge {
            held_ms: age.held_ms as f64,
            expired: age.expired,
        })
    }

    #[napi]
    pub fn refund(&mut self, id: String) {
        self.scan.refund(&id);
    }

    #[napi]
    pub fn settle_key(&mut self, claim: u32, confirmed_refused: bool) {
        if let Some(screen) = self
            .reads
            .receipts
            .finish_key(claim)
            .filter(|_| confirmed_refused)
        {
            self.scan.refund(screen);
        }
    }
}
