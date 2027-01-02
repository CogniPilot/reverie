# Rust backend roadmap

The goal is a complete Rust backend with two thin frontends:

- **Browser:** TypeScript UI only. The Rust office serves its static assets and
  answers every `/api` route, stream and WebSocket. No Node process runs in the
  office or on a laptop; Node remains a build-time tool for bundling the UI.
- **Command line:** one Rust `reverie` command for the owner, agents and scripts
  (`reverie office …`, `reverie agent …`, login, service management and the
  terminal UI), calling the same API the browser uses.

[Rust overhaul](rust-overhaul.md) holds the cohort inventory and quality gate;
[TypeScript migration](typescript-migration.md) holds the per-slice record and
the table of routes Rust answers today.

## How a subsystem moves

Earlier slices moved single routes while Node kept its own in-memory copy of the
state, which forced re-reads, sweeps and change notices to keep two writers
coherent, and deleted little code. From here on a subsystem moves whole:

1. Rust becomes the only owner of the subsystem's state, on disk and in memory.
2. Every route, stream and background job of the subsystem is answered in Rust
   (claimed `Every` in the front).
3. TypeScript that still needs the state while it awaits its own move reads it
   through one typed interface backed by the Rust owner. It never keeps a copy
   and never writes behind the owner.
4. The Node owner, its routes and its tests are deleted in the same change set;
   Rust tests replace the coverage.
5. The subsystem is rehearsed in an isolated office on copied data, then rolled
   out under the live rules: live backup, standby handover with under 60 seconds
   of downtime, one canary employee before the rest.

A subsystem is done when Node holds none of its state, registers none of its
routes or timers, and its TypeScript is gone.

## Remaining TypeScript

Measured at `35d57510b` (`apps/web/src`, tests excluded): 257,800 lines.
Grouping is by file name and approximate.

| Subsystem | Lines | Files |
| --- | ---: | ---: |
| Laptops, Docker engine and resources | 40,700 | 138 |
| Sessions and terminals | 39,800 | 79 |
| Plans, accounts and plan moves | 19,400 | 75 |
| CLI and MCP server | 17,100 | 46 |
| Chat | 16,800 | 51 |
| Employee supervisor and respawn | 16,500 | 28 |
| Sign-in and front glue | 12,900 | 57 |
| Files, cases and publication | 12,700 | 41 |
| Shared config, types and utilities | 10,700 | 77 |
| Company, experts and hiring | 8,800 | 27 |
| Terminal UI | 7,600 | 12 |
| Board and goals | 6,400 | 30 |
| Journal, memory and cron | 4,400 | 24 |
| Server shell and system services | 43,900 | 163 |

## Order

Each phase ends with Node holding none of that subsystem's state, its TypeScript
deleted and an office rollout.

Phase 0 and the Stage 5 release are live. Stage 5a and 5b are the last
numbered milestones in Phase 1. The release shipped the native session records
and lifecycle work listed below. Phase 1 closes after the remaining session
ownership moves out of the paired console and passes the subsystem rollout.

The later phases still have their own integration and rollout work, including
the plans and CLI work that already has Rust components.

### 0. Checkpoint the paired front

Rehearse and roll out the current main line: Rust answers owner sign-in, the
Board, experts, the journal page and plan allocations, the front is the only
listener, and 11 `reverie agent` commands are native. This proves the paired
router in production before subsystems stack on it.

### 1. Sessions and terminals (first full move)

Apply the [terminal continuity and responsiveness checks](../spec/SPEC_0013_FIRST_DO_NO_HARM.md)
to the paired Office, the replacement and the rollback rehearsal.

Every other subsystem reads live session and terminal state: chat delivery
submits to terminals, the Board overview and waiting view show busy and idle,
the supervisor and plan moves stop and start sessions. It moves first.

Scope: `session.ts`, `tmux-manager.ts`, `web/routes/session-routes.ts`,
`state-store.ts`, `subagent-watcher.ts`, `task-tracker.ts`,
`bash-tool-parser.ts`, `hooks-config.ts`, the terminal WebSocket and SSE
streams and the session parts of `web/server.ts`. Rust base: `reverie-mux`,
`reverie-application::office_sessions`, `reverie-store::terminal_receipts`, the
front's terminal viewer and owner streams, `reverie-office-cli` terminal
commands. The staged plan, with the state inventory and cross-subsystem readers,
is kept with the migration notes and summarized in
[TypeScript migration](typescript-migration.md) as stages land.

| Stage | Status and completion criteria |
| --- | --- |
| 0. Terminal lane | Implemented. Rust samples pane process statistics and serves the console through the terminal lane. |
| 1. Automation retirement | The four original items below are retired. The port branch retires SSH terminal launch, discovery, reconnect, wake and live remote scrollback while retaining the saved records and Office recordings. |
| 2. Mux owner | Live. Rust owns the registry and saved mux metadata, reads pane exits, and serves the mux routes and effects. |
| 3. Terminal output | Live. Rust owns the tmux attachment, display streaming, recordings, replay, and PTY geometry. The browser falls back to the paired Rust stream. |
| 4. Activity and input | On the port branch, Rust owns pane observation, durable attached-input receipts, output and signal waits in the paired front, and the worker's provider and status callbacks. Both the worker and Office use Rust to validate status telemetry. Rust tracks compaction, context resets, the last submission, managed wake pacing, pending approvals, dialog evidence and answer attempts. Rust checks callback eligibility, orders supervised reports within each live session and returns the selected effects with the original provider lease. The Rust input owner claims the dispatch path before the paired ticket opens and distinguishes a retired tag from a pending write on a previous terminal. The console still authenticates callbacks, checks queue eligibility, publishes hook effects, coordinates input dispatch and supplies live session status. Boxed Claude recovery is implemented on the port branch. Paired Office acceptance, the remaining hook effect services and rollout are open. |
| 5a. Session records | Rust owns live session identity, ownership, parent and child relationships, saved records, tab settings, layouts and the global tab order. Both capacity previews and new registrations count current owners in the live registry. An ownership change permanently revokes outstanding snapshot, rebuild and deletion claims, including when ownership returns to the same username. The saved registry also owns record retirement and the stale sweep candidates used for tab layout changes. A stopped pin edit stays bound to the original saved row across the caller’s ownership check, even after a byte-identical replacement. Rust selects visible list and detail rows and rejects stale observations. The list cache belongs to the live registry and rechecks each registration and owner before reuse. The console still observes live processes, supplies authorization and publishes remaining application metadata through the checked Rust writer. |
| 5b. Session lifecycle | The port branch uses Rust for reboot eligibility and restore claims, runtime changes and dead-pane recovery, pane lifecycle permits, rendering configured launch arguments, and publishing CLI override edits. Rust checks live registrations and retained panes before retiring shared uploads. It ties private model files and the cached startup preamble to the same stopped registration. It publishes fresh preambles and sweeps old copies after restore. Rust projects the saved configuration for surviving panes and new reboot launches, retaining pane-specific observations only for the original pane. Rust builds the console's brokered launch and attach-only viewer commands and retains the original selected endpoints. Linux direct sessions use Rust to spawn the original PTY, carry input, resize, signal and reap the child. One native reader decodes and drains terminal output in order before reporting exit. Rust keeps split platform controls with their original subscription and checks output delivery through final drain. Rust sequences direct terminal signalling and exit confirmation against the original child, checking current Office authority immediately before each signal. Rust dispatches registered tmux restarts against the original pane and publishes the replacement PID under the same live row. Rust also holds console and front tmux deletions through native stop and exact registry removal. Rust claims and retires the exact live registration for deletion, viewer retirement and failed-launch cleanup. Rust owns the boxed viewer census retry and requires two matching pane observations before it releases the viewer input hold after publication. The terminal owner also confirms registered pane liveness for worker launch settlement and viewer inspection. Rust checks provider health before and after a wake claim, keeps the selected local, worker or Docker runtime through dispatch and requires the original Docker terminal registration before announcing recovery. For provider hold reconciliation, it captures the original pane screen between two registered liveness reads and returns it only when both reads agree. Owner attestations use the same liveness checks without capturing the screen. Rust binds each provider hook generation to its original launch publication and settles both together after checking the claimed dispatch and current transport. A worker startup or restart also requires the original live outer pane observation on that ticket and the same PID at settlement. Rust reserves one workspace start per session, ties hook dispatch to that start, and releases the exact retired start after stopped recovery. A confirmed provider startup completes its initial admission in the same Rust settlement that activates hooks and records launch return. The Rust mux registry retains local hook observations and publishes or clears them for the exact pane registration. Rust binds live token and cost counters to the original registration, schedules daily usage samples and settles final usage during retirement. It owns restored-usage validation and terminal token estimates. It also owns live pane timestamps and preserves the restored public activity ordering through the attach repaint window. The Rust application service binds saved settings and history to one restore on the original session, owner, runtime and transport. It validates the model environment before endpoint work and again at publication. Preparation requires the original transport. Only the surviving client or the first client installed for a prepared launch can receive saved history. Rust creates terminal and provider controls together for one session identity and runtime. A change of owner or runtime revokes pending launches, pane operations, reports, polls, approvals and publication callbacks, even when the original name or mode returns. Replacing a worker also revokes outstanding approvals and polls when the generation string stays the same. A revoked operation releases its reservation without publishing a start time. Rust binds a stop to the original owner, runtime, provider, terminal and client generation. Claiming a stop retires its provider in the same operation. A replacement revokes the stop even if the provider label is reused. For failed launches, Rust selects the original local transport before the console reads the mux registry. A PID alone cannot authorize cleanup. An unconfirmed mux stop retains the registration and child links for recovery. Rust selects each live registration and transport together before a deletion waits on other work. It derives detachment and teardown from the same request, skips stale selections and ends a bulk sweep on an uncertain stop. Rust binds a runtime change and its rollback to the CLI and model selection. It commits the CLI and endpoint together and checks each attached start step through persistence and publication. The console checks caller access, the original mux registration and the transport at the running-intent write, then applies transport effects. It still authorizes dispatch, reads endpoints and writes provider configuration, subscribes to direct terminal output and exit, and applies deferred application effects. Move the remaining launch, restart, restore and deletion effects. Remove the superseded Node session owner after compatibility and rollback rehearsals, then roll out through one Office-chosen canary. |

The paired console and the Rust front now share one session constructor.
Each call creates a fresh identity and usage counters together. The same
counters receive live readings and restored history. Reusing a session ID
cannot transfer a late usage report to the replacement. A plan change
retains the original owner assignment through apply and rollback, even
when the account changes and the session keeps its ID. Reassigning the
session revokes the change permanently.
Rolling back a replacement restores the recipe and conversation. Rolling
back a refresh of the same account restores its environment and revokes
pending reads while preserving newer thread and prompt cache observations.

The front keeps each unpublished session on one Rust thread. Synchronous
and asynchronous requests reach the same identity, tab, runtime,
environment, conversation, terminal and usage counters. A caller that
loses a reply can inspect the original document without repeating a
charge or launch change. The paired console still runs live sessions.
Switching requires the live registry, terminal lifecycle and publication
paths to use the same objects throughout registration and recovery.

On the port branch, Rust reserves the launch route on the terminal that
owns the session's hook authority. It checks that terminal before each
provider preparation step and before dispatch. A short-lived client or an
intervening pane operation invalidates the reservation even if the original
route becomes available again. A launch must deliver the first client of
the requested kind. The dispatch ticket and the caller share that binding
through hook publication. Only the selected publication turn can confirm
an issued provider. Abandoning that turn or losing its client keeps an
issued provider unconfirmed. Restarting a retained pane publishes its
provider once and completes on the original pane and client. The console
supplies live observations and runs the selected effects.

The Rust terminal issues a fresh key when a client arrives and accepts a
single output and exit subscription for that installation. Rebinding an
existing viewer replaces its key, even on the same handle. Withdrawing or
finishing the client removes the key before the console observes the exit.
An earlier stop or launch stays revoked even if that client disappears
before emitting output. A mux startup may deliver only the first client
installed in its original slot. The console supplies the physical handle
through a per-session weak map, subscribes to output and exit, and checks
that the selected mux row belongs to the session through teardown.
After the final shutdown snapshot, Rust revokes the interactive viewer's
subscription and the console discards queued parser work. Late output
cannot read a closed front. The transport stays available for recovery
and a pending prompt can still report its exit.

Replacing a mux manager or pane retires the old binding, even if the
console later reinstalls the same object. Rust lets the creating operation
adopt its own new pane or a confirmed fallback to a direct client. Pending
input, rollback and publication stay bound to the previous selection.

The Office tmux server disables indexed scrolling for its xterm-256color
attachments. Normal line scrolling retains history in the browser. The
split-pane test follows the same terminal job and unfinished edit through
a closed tab and a new narrow viewer, checking each numbered line in order.

Rust binds a registered stop to the pane PID selected by the Office. A
reused name or respawned pane cannot redirect a pending stop to its new
process. Closing a retained viewer leaves the provider's process tree alone.
The registry keeps the original entry until the host confirms the end.

For a container launch, Rust marks the original inner tmux pane with a
launch key, session, pane and process ID. After publishing removal of the
outer registration, the mux owner can request one best-effort stop of that
inner pane. An attach-only viewer or a legacy record without the key
cannot request it. An early provider failure leaves a short window for
inspection. The expiry timer checks the dead pane again after the wait
and leaves replacements, extra panes and provider recovery alone.

At startup, Rust compares the complete set of surviving and discovered panes
with the mux registry before selecting vacant slots. Shutdown revokes pending
restores. The console captures each original pane before it builds the reboot
offer and checks it through listener installation, attachment and publication.
Only a confirmed dead-pane respawn can update that selection to a new PID on
the same row. An uncertain provider launch keeps destructive cleanup closed.

Rust reserves the entire surviving-pane recovery before the optional
reboot offer. It binds saved records to the selected owner and session,
issues each pane's restore work in order and checks the completed replies
against the original registrations. A disputed row cannot supply another
owner's settings or prevent a separate pane from reconnecting. The native
sequence keeps cleanup closed if any row failed or changed and releases
the original vacancies on cancellation. The console still supplies pane
observations, prepares the actual session and installs its listeners.

Rust selects local Claude workspaces from that same recovery, once per
path, before the console reads the hooks preference. A new session cannot
join the sweep while it waits. Each path needs an original eligible owner,
runtime and provider after the preference read and after the path probe.
Remote sessions and containers without an explicit opt-in stay excluded.

An asynchronous full-access default can update only its original session
selection and unchanged provider settings. Workspace and hook trust travel
with the launch whose preparation completed. A viewer reconnect cannot
inherit either value. For local managed workspaces, a grant withdrawn during
the hook read stops that launch before provider dispatch.

The native terminal keeps the direct PTY or tmux choice for startup,
provider dispatch and output filtering. The console reports whether the
adapter is present. Losing a requested adapter suspends the launch. Only
confirmed fallback on the original vacant terminal can switch to direct
execution. An existing Docker provider can gain a tmux viewer after the
engine verifies that provider and Rust checks the original idle terminal.

The native terminal also owns the employee recovery claim. It checks the
claim during input delivery, submit verification and failed session cleanup.
It rechecks local holds after the initial launch policy returns. A hold acquired during
that callback prevents a provider effect. The console reads the boxed
recovery journal and returns the original diagnostic. When an employee
recovery confirms a stop, Rust checks that the provider hold is still the
one captured for that stop. It releases both claims together. Replacing
the hold invalidates the old release even if the error stays the same.

The port branch keeps a session deletion request in Rust from selection
through the HTTP reply. Rust binds every selected live transport before
starting a bulk deletion. A stale selection can be skipped before a claim.
After a claim, the original slot must be removed and the console must
confirm completion before another stop can begin. A saved-only deletion
can announce removal only after the original saved row has been retired
or preserved as a stopped, pinned session. The console still carries out
the terminal, layout and notification callbacks.

On the port branch, the Rust writer for `state.json` sets the 500 ms batch
deadline and schedules retries. A rejected configuration change keeps the
original deadline for pending session edits if rollback succeeds. A successful
write leaves edits made after its snapshot queued for the next save. An
uncertain outcome or failed rollback holds further writes for reconciliation.
Rust also chooses the startup document and imports saved session records.
If the primary file is missing or has broken JSON syntax, the first repair
checks both the original file and the backup it used. That save preserves
the backup. An unreadable or ambiguous primary holds writes even when the
backup can supply a view. A new writable Office requires both files to be
absent. Rust assembles the saved session table, private provider launch
history, usage counters, tab order and layouts from the native records.
Rust also keeps configuration, scheduled jobs and run history. The console
selects a field before it encodes an edit. Rust refuses that edit if the
field changed in the meantime, even if its contents look identical. When
a checked save fails, Rust restores both scheduler tables together only
if neither has changed since the attempted save. Backup recovery takes
delivery evidence directly from those tables. Retired fields and unknown
extensions pass through without taking changes from console views.
Rust opens the primary and backup through the same private directory
checks used for writes. It creates missing directories on the first save
without following links. An explicit restore checks the original primary
before replacing the live records. Its first save protects the exact
backup selected for restoration. After a stopped session loses a write
acknowledgement, the writer can accept only the prior bytes or the bytes
it submitted for that attempt. Rust binds each submitted snapshot to
one writer and permits one dispatch. The writer advances its revision
only after the native transaction confirms publication and the caller
accepts the result. A lost reply or failed rollback blocks other writes.
Only the current stopped recovery can reconcile its own hold. Boxed
adoption can confirm the exact submitted revision under the file lock.
Rust serializes immediate and queued writes and owns the save timer. It
checks for cancellation before delivery and again when the console receives
the callback. The console still applies the remaining session changes,
submits writes and reports failures to subscribers.

On the port branch, Rust claims the provider intent and revokes the prior
hook generation in one operation. The console delivers the notification
and reports the current transport. Only the original dispatch can then
release its terminal command. Replacing the provider revokes that permission
even if the owner and runtime stay the same. A returned PID cannot confirm
a launch without the terminal consuming its permission. Rust selects the
initial launch and local hook updates once, even on a repeated reply.
Attaching a viewer leaves the provider and its launch approval alone.

The Rust writer binds a provider launch to the admitted operation and the
current revision of the original state writer. It projects the intent from
that launch's scope, attempt and recipe alongside the saved session. Only
settlement of this write can arm the launch. A claim consumes the unused
intent once. If execution authority expires first, recovery can still retire
that unclaimed intent. The same Rust writer restores its original predecessor
or clears the denial when there was none. Only a confirmed removal retires
a live launch. Rust tracks the pending preparation separately from the
launch whose hook dispatch claimed the writer receipt. A new preparation
does not displace that claim. The old preparation cannot take its place
again. A recovery selection survives the original terminal exiting. A
change to the pending or claimed launch, assignment or runtime revokes
the request even if the original owner and mode return. A newly authorized
request can inspect the same interrupted operation after that return.
It must still match the original session, launches and saved record. It
cannot reuse the old request's permission. The console keeps callback
objects for the launches Rust selects.

Stopped recovery pins the session, intent and submission through a lost
reply. Recovery without a live launch can clear an existing
denial only if the writer read it from the primary file at startup. The
console checks the live session and row identities.

Rust selects the caller's live registration for each tab setting. A closing
session remains readable while edits are held. Only a stopped pin can reach
the saved record, and a pending start protects that record. For a local
Claude rename, the console supplies the transcript location. Rust checks
the original registration, owner, runtime, conversation and title again
before appending one row to the existing regular file.

The paired front reserves attached send-and-wait before dispatch and owns its
deadline and cancellation. An admitted hook can settle a wait through the
original Rust terminal attachment. Rust also tracks the active transcript,
pending launch selection and conversation history in the existing session record.

For the last response, Rust captures the live provider and runtime before
the console observes the session. It checks the same caller, assignment,
submission and resume selection before returning a response or saving a
transcript choice. Replacing the provider detaches its transcript cache
even when the new pane has the same visible settings.

For terminal-backed responses the paired front reads its own immutable
recording snapshot. The console authorizes the session and hands back the
snapshot reference. A Rust worker separates prompts, replies, tools and
status lines without transferring the scrollback through the console.
The direct listener uses the same parser on a snapshot of its local blocks.
A structured provider transcript still takes precedence over the pane.

For an escalated cross-account prompt, the assigned agent can request Copy
under the grant for that provider launch. The worker must independently prove
the selected option on the original inner pane before an effect is issued.
Under the owner's Ask policy, continuous observation of the same decision on
the same provider for 15 minutes can reserve a single stop and fresh launch.
This applies to an installed Claude provider and an eligible published plan
target before handoff. The saved launch recipe uses a distinct provider UUID
and omits resume candidates. The journal holds input until the replacement's
conversation and hook generation are verified, the canonical saved session
acknowledges adoption, and the worker removes its temporary pane settings.

Retired rather than ported, by owner decision on Dec 18:

- auto-respawn: the respawn controller, its helpers, event wiring and routes,
  including interactive respawn;
- Ralph loops and the Ralph tracker, the fix-plan and Ralph-wizard routes and
  `/api/ralph-loop/*`, with the plan generation and task queue only they used;
- the orchestrator loop and its routes;
- the `reverie session start|stop` commands and `session-manager.ts`, which was
  a second writer of `state.json`;
- remote SSH sessions.

The first four were deleted with their browser panels in the Stage 1 commits.
SSH terminal retirement follows the terminal lane changes to `tmux-manager.ts`.
Saved SSH records remain readable. The port branch retains compatibility code
for remote file reads and older session record shapes.

The port branch moves task tracking, Bash file observations, and subagent
directory discovery, transcript registrations and read positions into Rust.
Rust also serializes subagent transcript reads by registration and advances
the cursor using original file bytes. A partial final record waits for an
append. Rust reads transcript history from the opened regular-file snapshot,
applies history limits after skipping malformed entries, and recovers the
latest task descriptions from the parent transcript's bounded tail. Rust
also observes local Claude subagents and stops them through the original
Linux process descriptor after checking the session binding and excluding
the main mux-managed process. A stop reserves the original active roster.
A session match cannot select a single agent when several share that
session. Session cleanup checks the project and requires one distinct
process with an explicit parent binding per active transcript. Rust keeps
the process descriptors through dispatch and exit, with a single one-second
deadline for the entire group. An ambiguous binding, incomplete census or
unconfirmed exit leaves the session registered for retry. Before stopping
the parent, removing files and publishing retirement, Rust checks that the
original watcher still has no active children for the session.
Rust installs directory notifications before the console lists the
existing files and requests reconciliation after an event queue overflow.
Rust schedules discovery and liveness checks, coalesces file notifications
and cancels idle timers when registrations retire. Stopping the monitor
revokes outstanding checks. A late process census cannot complete an agent
whose transcript has changed since the check began. Rust workers parse
complete records off the console event loop. Only the watcher that opened
the read can drain its events. Rust applies usage, counts and tool links in
file order, even when a tool ID is reused. The Rust monitor owns directory
subscriptions. Queued callbacks cannot retire a replacement subscription
to the same directory. Sibling agents share one bounded parent transcript
read for five seconds. Stopping the monitor retires pending reads and
cached descriptions. Rust derives short titles from prompts and filters
internal agents. The console still connects file observations to the roster,
formats history and relays events.
Rust groups eligible pinned sessions by owner in the order of the original
reboot offer. Replacing, resetting or expiring the offer stops the old pass
even if the replacement has identical session IDs. The console checks
visibility using only IDs and owners. Rust rechecks the offer revision
before releasing the selected saved records.
Rust tracks launch and snapshot publication on the original registration.
A lost launch reply or a history restore failure consumes the offer. A
confirmed refusal can return to the offer after the partial registration
is gone. A failed announcement leaves a published session in place.
Rust drives token maintenance from the first wait through retries,
terminal write settlement and cooldown. The console supplies live
terminal admission and reports the native outcome.
Rust also drives usage-limit resume from the reset deadline through the
acknowledged Escape and delayed continue. A new limit schedule or session stop
retires the prior attempt and its pending write acknowledgment.
The tmux pane respawn and its PTY-exit breaker are kept.

Saved data stays where it is (SPEC_0007). Readers accept, and writers carry
through untouched, the `respawnConfig`, `respawnEnabled`, `ralphEnabled`,
`ralphAutoEnableDisabled` and `ralphCompletionPhrase` session fields, the
`ralphLoop` and `tasks` documents of `state.json`, the `respawnConfig` and
`ralphEnabled` fields on `mux-sessions.json` rows and the
`ralphTrackerEnabled` and `respawnPresets` settings. Nothing writes a new
value. Orchestrator state was never written to disk. `state-inner.json` is
left on disk as found and no longer opened. A test round-trips an old
`state.json` and `mux-sessions.json` byte for byte. The Rust session owner must
keep the same pass-through when it takes over these files.

### 2. Employee supervisor, laptops and the Docker engine

The supervisor, respawn and recovery, the Docker employee engine, absent
reprovisioning, contained resource control, rebuilds and continuations, CPU and
GPU pools. Rust base: `reverie-docker-resources`, `reverie-container-runtime`,
`reverie-worker-*`, `reverie-worker-resource-controller`, `reverie-deployment`.
Also closes the known defects: a supervisor that retries a move whose account
changed, and a pool probe that lists an exited container.

### 3. Plans, accounts and plan moves

Subscription profiles, plan sign-ins, quotas and usage, plan fallback, and the
plan move executor and its flight registry (`plan-move.ts`,
`docker-plan-move-actor.ts`). Rust already owns move admission, source-stop
verification, target provisioning, dispatch sequencing and the journal
contracts; this phase moves the effect adapters, recovery and owner
force/continue, then deletes the TypeScript executor.

### 4. Chat

Rooms, messages, uploads, emotes, polls, phone, notices and the delivery worker
that submits turns to sessions. Rust base: the standalone Office chat reads and
notices, `chat-hook-queue.json`.

### 5. Company, experts, hiring, Board, goals, journal and cron

Hiring transitions and the budget stop (expert templates already moved), the
remaining Board overview and capabilities, assignment status, goals, the journal,
memory and scheduled routines (`reverie-routines`, `reverie-memory-*`).

### 6. Files, cases and publication

File and case routes, Drive links, uploads and downloads, publication
credentials and packet checks (`reverie-publish`).

### 7. Server shell and system services

System and self-update routes, tunnels, the webview proxy, voice turns,
approvals, the SSE event bus, workflow and orchestrator watchers, MCP sync,
custom models, reboot restore and disk watch. Items with no remaining user are
retired rather than ported.

### 8. Command line

The rest of `reverie agent` (publish, seal, memory, board, chat, journal, jobs
and the others listed in the CLI inventory), the Node `reverie` entry point
(`cli.ts`), the MCP server and the terminal UI, all in Rust. Names, flags, JSON
and exit codes stay stable because agents' memories and hooks rely on them.

### 9. Cutover

The front stops supervising a console child: the fd-3 channel, console relay,
owner-auth native addon and Node runtime leave the office and laptop images.
The front serves the UI's static assets. Remaining shared TypeScript that only
the backend used is deleted; the browser bundle keeps only UI code and shared
API types generated from the Rust contracts.

## Constraints that apply to every phase

- Instance data stays valid: existing plans, experts, identifiers and files are
  read in place, never rewritten by a migration script (SPEC_0007).
- No first-party Python or shell (SPEC_0008); workspace lints and strict Clippy;
  no complexity-lint suppression; any `unsafe` needs a narrow, reviewed argument.
- The GUI stays a thin API client; every owner operation also works headless.
- Under 60 seconds of office downtime per rollout; never stop the whole office or
  restart Docker; canary one employee first.
