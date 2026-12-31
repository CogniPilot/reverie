# SPEC_0013: First, do no harm

## Status

ACCEPTED

## Summary

A user who wants only a web terminal must be able to stop there. Opening,
leaving, updating or disabling Reverie must preserve the work already in
progress. An agent working outside Reverie can stay there indefinitely.

## Specification

### The minimum useful product

| Rule | Owner/Where | Brief justification |
| --- | --- | --- |
| Give an authorized user a direct path to a plain shell and back to each existing terminal | Web GUI and terminal API | A terminal is a primary workspace |
| Allow typing, Enter, interrupts, paste, copy, scrollback, resize and reconnect on desktop and mobile | Browser and terminal transport | Work continues across devices and networks |
| Require only authentication, the terminal grant and a reachable runtime for this path | Access and runtime owners | A model, subscription, board or chat room is optional |
| Keep input and output available when chat, presence, automation, diagnostics or a provider is slow or unavailable | Browser, front and supervisor | An unrelated outage must stay isolated |
| Keep access checks, user isolation, resource limits and durable input safeguards in force in plain terminal mode | Application services | Simplicity must preserve protection |

### User control and continuity

| Rule | Owner/Where | Brief justification |
| --- | --- | --- |
| Offer optional integrations separately, explain effects before enabling them and make them reversible | Product GUI and API | Users can adopt one capability at a time |
| Require explicit selection and scoped authority to attach to or manage existing work | Session owner | Discovery, viewing and management are different permissions |
| Leave external processes, accounts, files, configuration, hooks and provider choices untouched without that authority | Runtime adapters | Trying Reverie must be safe |
| Distinguish disconnecting a viewer from stopping, restarting or replacing a process | Session and viewer owners | Closing a tab must never kill a job |
| Reject ambiguous stop requests and preserve the saved session on repeated detach | Session API | A retry must never expand the original request |
| Reconnect to the original live pane, checking current access and binding before effects | Terminal owner | A reused name or ID cannot identify a process |
| On uncertain delivery, reconcile the original receipt automatically and preserve output and drafts | Input owner | Replaying Enter can duplicate expensive work |
| Scope any input hold to the affected operation and terminal, explain it and restore typing when safe | Input owner and GUI | Other work should continue |
| Preserve existing opt-ins and standing recovery choices across upgrades | Migration owner | A release cannot grant itself new authority |

If the original process has exited, say so. Offer a separate, authorized start.
Automatic recovery follows the existing owner policy in
[SPEC_0012](SPEC_0012_RESILIENCE_AND_SELF_HEALING.md). A viewer reconnect alone
never grants permission to start a replacement. Existing data and uncertain
operations remain governed by [SPEC_0007](SPEC_0007_DATA_COMPATIBILITY.md).

### Responsiveness

| Rule | Owner/Where | Brief justification |
| --- | --- | --- |
| Target visible feedback within one second for every action and immediate feedback while typing | GUI and front | The user can tell whether input registered |
| Show real progress or a pending state for longer operations and measure completion separately | Operation owner and GUI | An acknowledgment cannot stand in for completion |
| Measure input queueing, delivery, output and display separately under representative load | Terminal and performance tests | Find the cause of stalls |
| Record sample count, median, P95, maximum and every one-second miss | Performance report | Averages hide disruptive pauses |
| Pursue 10× reductions against matched workloads and publish both measurements and their scope | Change author | A faster component cannot establish whole-Office speed |
| Bound collection overhead and exclude typed content, identifiers, credentials and full URLs | Diagnostics owner | Measurement must preserve privacy and responsiveness |

### Release evidence

Changes to this path must pass the relevant cases below on an isolated Office
before rollout. Follow [SPEC_0003](SPEC_0003_REVIEW_PROCESS.md) for independent
review and exact artifacts. A regression in continuity, isolation or input
delivery blocks rollout. Record timing misses and investigate regressions.

| Exercise | Required observation |
| --- | --- |
| Start a plain terminal with optional integrations disabled, then delay or fail those services | A user can still type, paste, interrupt, read and resize |
| Keep a numbered output stream and an unfinished edit open, then close a tab, change networks and reconnect from desktop and phone | The same process and edit survive, and output resumes without duplicate commands |
| Lose the reply after a command with a counted effect, then reconnect | The effect occurs once, typing recovers when proven safe, and a second terminal stays usable |
| Delay storage before and during input reservation | Expired input never reaches the terminal. An undispatched reservation clears without releasing an earlier uncertain command |
| Change the owner, generation or grant during reconnect | No input, output or recovery effect reaches a replacement or a revoked viewer |
| Upgrade and roll back with a long-running job and an unrelated external agent | The original job continues and the external agent's state stays unchanged |
| Repeat typing and switching with busy agents and high output | Report visible feedback, confirmed delivery and completion against the same baseline |

The [browser-feedback job](../.github/workflows/image.yml) runs on web, Rust
and shared build changes without waiting for an Office image. It publishes
desktop chat, phone-width chat and minimal terminal startup in `browser-feedback`.
It then builds the backend and session module together and publishes authenticated
WebSocket and HTTP measurements in `terminal-feedback`. This development build
gives early feedback. Compare results within the same build profile.
The full `worker-browser` release check runs serial Chromium
checks for desktop and phone-width chat, WebSocket terminal input and HTTP
fallback against synthetic sessions. The WebSocket check replaces the socket
mid-edit and times reconnect through the next visible key and its receipt.
Both transports must preserve ten rapidly typed characters followed by a
paste. Time the burst and the paste separately through the last receipt,
including visible echo on WebSocket. A batched write must preserve the
exact edit. The test supplies synthetic paste data and leaves the host
clipboard alone.

On a second terminal tile, measure connection through the first confirmed
size. Then time a command through its output appearing in the terminal.
The shell must report the same rows and columns as the tile. Run this
check with a real shell, tmux, the paired front and Chromium in an isolated
test session. Include both durations in the release timing report under
`terminal-split`.

Measure four more keys on the same authenticated WebSocket, each immediately
behind 64 KiB of numbered terminal lines. Start the clock before queuing the
output. Require both visible echo and a receipt within one second. Check
every output line in order and one write per key. Report these samples
separately in `terminal-output.json` to keep the quiet baseline comparable.

A minimal terminal test times navigation through the first visible local echo
while the optional diagnostics download is stalled. It measures typing and
paste during the stall and checks that typing resumes in the same edit
after the download completes. Full Office startup is a separate check.
Each scenario has [required actions and minimum sample counts](../apps/web/test/helpers/action-timings.ts).
Missing reports, incomplete samples, unexpected labels, invalid durations and
any sample over one second fail the gate. Download `worker-browser-acceptance`
and inspect `action-timings/` for raw durations and per-action summaries.

The Rust CI job runs a real console child at 2,000 reads per second with
output flowing and then blocked. Both the published state and the request
channel must answer every read within one second. Published state must also
stay below one millisecond at P99. The `terminal-read-timings` artifact
reports the four cases in microseconds. It also records release-build replay
preparation in milliseconds for a recording with 33,554,432 UTF-16 units. Measure 21
reads each for a 4,096-unit tail and the browser's 1,048,576-unit tail from
the recording alone, the recording with a visible pane, and a full pane
capture. Include redraw and control filtering and verify the selected source,
size and truncation. Fail on any sample over one second. These measurements
exclude mux capture, HTTP transfer and rendering. Separately, time the Rust
owner dividing and serving all parts of 1, 8, 16 and 32 MiB captures in the
workspace test build. Verify the byte and part counts, require the owner
to release the text and fail on any transfer over one second.

In the same job, time the response viewer from recording snapshot through
JSON serialization in the workspace test build. Read a 2,048-turn recording
with tool output, status lines, terminal controls and an unanswered prompt.
Measure 21 reads each for the latest answer and full history. Check the last
answer and message count, publish the median, P95 and maximum in milliseconds,
and fail if any read exceeds one second.

The container image and offline release bundle both require `check` and
`worker-browser` to pass on the tagged commit. Each required browser action
must appear in the published measurements with a duration for every sample.
Missing actions or gaps in the sample array fail the check.

Existing coverage includes `apps/web/test/browser-input-delivery.browser.test.ts`,
`browser-input-journal.browser.test.ts`, `debug-terminal-view.browser.test.ts`
and `laptop-reconnect.test.ts`. These cover parts of the contract. A standalone
terminal with all optional services unavailable, real network handoff, physical
phone behavior, loaded latency and upgrade continuity still require release
evidence. This policy governs contributions. Verify each installed release separately.
