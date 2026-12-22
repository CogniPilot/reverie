# Recovering an interrupted plan move

A website restart keeps unfinished plan moves held. In **Plans → Recent plan moves**, the signed-in owner can choose **Adopt existing destination** when source cleanup was durably verified. The operation checks the recorded destination account and harness, current employee binding/running intent, stopped source and live destination composer. It changes only the move journal: no session is started, stopped or rebound, and the old handoff is not replayed.

Source cleanup proof is recorded only after native cleanup reports zero surviving process identities. Older journals without that proof remain held for inspection; they cannot be recovered merely because the old session is absent from the UI. Ambiguous multiple outstanding records for one employee also remain held.

Recovery writes a private pending receipt before publishing its terminal record, then a verified acknowledgement tied to the exact terminal-record digest after native validation. Startup keeps an adopted record held without that matching acknowledgement. A valid acknowledgement is explicit completion evidence even if a caller lost the response; it is not inferred from a filename or a completed phase alone. Receipts use bounded, no-follow reads, private modes and hashed move identifiers. Existing receipts are retained and conflicting acknowledgements fail closed.

The endpoint is `POST /api/plans/moves/:id/resolve` with `action: "adopt-existing"` and exact `oldSession`, `newSession`, and `toAccount`. It requires the same authenticated owner and same-origin boundary as other owner plan operations. Agent headers and limited logins do not authorize it. Every slow inspection is followed by a fresh owner/binding fence before the journal commit.

## What the office does by itself

Under the laptop runtime the office supervisor does not leave a held move to the owner. It continues a held laptop move up to three times through `continue-original`, with the supervisor's own requester for the original of that move, and then abandons it through the same service call the owner's `POST /api/plans/moves/:id/abandon` makes, with the supervisor's guard in place of the owner's sign-in. An error the office does not recognize, a missing continue step and a decision screen are handled the same way. A move that stopped at the sign-in screen of its new session is handled the same way too: signing the plan in afterwards cannot finish it, because the candidate laptop keeps its own copy of the sign-in and the move verifies the account material it installed, so nothing waits for that. The rules, the times and what the employee is left with are in [owner operations](owner-operations.md#a-plan-move-that-stopped-part-way).

The abandonment writes the journal only. It records in the closed move's sentence that the office closed it on the owner's standing rule (company setting `supervisorAutoRepair`) and what the move had stopped with. It takes no executor, so it cannot issue, repeat or inspect a provider launch; a paid dispatch on record stays exactly as it was, and a closed move can never be continued.

The waits before an abandonment are measured from what the running office process has itself watched, never from when the move first stopped: time before the office started and time in which it saw the shared pool down do not count, and a move that offers a continue is abandoned only after that process has continued it itself and the continue has come back. A move is therefore never abandoned at the first look after a deploy or a host restart.

A move types its handoff into the new session last, after it has switched the employee there. Closing a move between those two points never drops the handoff: it stays owed, the employee is not reported as running normally until it is delivered, and the office types exactly that text once into the same session when the agent is next idle at an empty composer (`PlanMoveOwedHandoffs`, through the same guarded writer the move uses). A closed move's journal can no longer be written, so the once-only record is kept beside it in `plan-move-handoffs.json`: `issued` before the first key, `delivered` after the terminal confirmed it. A handoff that was issued and not confirmed, by the move or by the office, is never typed again. The public view of a move carries `handoffState` (`owed`, `unconfirmed` or `delivered`) from the moment the move has begun to switch the employee.

Abandoning does not move an employee back to the plan they came from once the move has switched their record to the new plan, which it does immediately before it launches the agent in the new laptop. Before that point the employee is still on the old plan and the laptop rebuild restores their laptop. After it they stay on the new plan and session, and the laptop's ordinary repairs apply.

`PlanMoves` watches each flight. It interrupts the flight after ten minutes without a checkpoint or when a phase has lasted fifteen or forty-five minutes. If the flight still runs after a minute, the watch takes it over and holds the move with its last journal and a message describing the uncertainty. Future checkpoints from the original flight are refused. Continuing a held move takes the journal over under a new epoch, or inspects the destination when a provider launch is already on record. The owner can still cancel a move that is waiting for the employee.

Rust owns the step deadlines and the composer wait budget. It also selects
recovery from the saved phase and provider dispatch receipt. The paired runner
supplies monotonic elapsed time and applies the result to the current flight.
Rust sequences source preparation and stop, launch, destination verification,
handoff, completion, and source view retirement. The paired adapter supplies
the effects and checks current authority immediately before each dispatch.
Rust also checks the source process incarnation before a first stop. A saved
stop intent allows observation and closure of that stop without reissuing it.
After dispatch is recorded, a resumed move inspects the existing destination
and waits for its original handoff. This protects a working employee while the
paired runner and its journal are moved into the native service.

Rust checks that the validated journal advances without replacing a seed,
regressing a source stop, changing a helper's identity, or replaying a recorded
launch or handoff. The same task and scratch-directory transition checks apply
to continuing or rebuilding a laptop outside a plan move.

The move store validates the maximum-size record once and asks Rust to account
for the byte budget field's decimal width. Journal writes still validate the
records and reserve capacity for unfinished moves.

Rust holds the journal's existing kernel lock through each write and checks its
inode at publication. The application yields while another writer holds the
lock. Transaction failures after an uncertain close still require a fresh read.
Rust also stages the replacement against the observed file revision, renames it
under the lock, and confirms the installed bytes after syncing the directory.
The file preparation and confirmation run outside the HTTP event loop.

Rust also appends finished rows from the same checked revision to private
history. The live journal retains those rows until the append and directory
sync are confirmed. Moves with abandonment evidence or an owed handoff stay
available for recovery.

Each checkpoint reopens the journal through the Rust custody reader. The paired
runner reuses its parsed records while the checked bytes match. A change to the
file contents requires fresh validation before the next effect.
Docker move lookups, staged member inventory, and live resource inspection use
the same native reader off the HTTP event loop.

Rust writes and checks the existing pending and verified recovery receipts. It
binds a verification to the exact adopted record and refuses a conflicting
acknowledgement. A missing acknowledgement leaves the move in recovery.

A held move from before the laptop runtime is closed by the supervisor as well: by this document's `adopt-existing` when the employee already works on its destination session and the source cleanup is durably recorded, with the supervisor's executor and guard where the owner's request stands; otherwise by `PlanMoves.settleRetiredMove`, which closes the record as `failed` with its reason, releases the employee and changes no session, binding or receipt. It refuses a laptop move, a resource transaction, a move that is working and a caller whose guard no longer holds. The supervisor calls it only for an employee who works in a laptop.

New optional journal fields and recovery receipts belong to the new application schema. Do not insert them into an older running website's strict journal format or treat an old image as a rollback. Live repairs of legacy records require separate verified native evidence, an exact backup and explicit owner/coordinator review; this source change performs no such repair.

## A move the office asked for itself

Under the owner's standing grant (company setting `supervisorPlanFallback`, absent means on) the office asks for a new move of an employee whose own plan cannot be used, and for the move back once it can ([owner operations](owner-operations.md#an-employee-whose-own-plan-cannot-be-used)). Such a move is the owner's forced move in every respect except who stands behind it: its requester is `captureDockerPlanMoveFallbackRequester`, which checks the grant and the office's readiness at capture and at every later check of the move, and refuses a move that is not forced, one that would bring an employee back into the office, and an original. It is recovered exactly as above. A held one is continued and abandoned by the supervisor's ladder like any other; the office asks for no further move of its own until the move service has closed it. The plan the employee came from and the move in flight are kept in `plan-fallback.json`, written before the move is asked for, so an office restart in the middle of a move neither loses the way back nor asks for a second move. A closed move with the employee on its destination is taken as arrived; any other closed move is recorded as failed for that destination, which is then passed over for that employee for six hours. A request that failed before the move service recorded a move leaves nothing behind.
