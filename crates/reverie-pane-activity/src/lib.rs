//! Pure readers of agent CLI panes: work detection, start-up screens, model and capacity
//! rows, and the input rules the Office applies to a composer it typed into.
//!
//! Ported from the TypeScript session detectors for stage 4 of the sessions move to Rust
//! (`session-activity.ts`, `session-first-run-screens.ts`, `session-trust-dialog.ts`,
//! `capacity-stall.ts`, `session-display-model.ts`, the signed-out rows of
//! `employee-supervisor-policy.ts`, `office-composer-text.ts` and `submit-settle.ts`).
//! Nothing here performs IO or keeps time: callers pass captures and clocks in and carry
//! out the keys and timers a reader asks for. `tests/parity.rs` replays a corpus of pane
//! frames through these readers and the TypeScript ones and requires the same verdicts.
pub mod activity;
pub mod capacity;
pub mod cli_patterns;
pub mod display_model;
pub mod first_run;
pub use reverie_core::session_terminal::office_text;
pub mod screen_regex;
pub mod screen_text;
pub mod submit_flow;
