# Owner operations

The canonical architecture and implementation gaps are in
[SPEC_0001](../spec/SPEC_0001_OWNER_OPERATIONS.md).

The [employee resource rollout API](owner-resource-rollout.md) documents the
shared GUI/API contract and its current host-installation blockers.

See the [specification index](../spec/README.md) for DRY, crate boundaries,
valid-by-construction contracts, review and workflow rules. The
[Rust overhaul inventory](rust-overhaul.md) tracks migration work.

Console deployment previews and the final pre-stop check refuse observed writable
mounts from other running containers that overlap the console data, including
parent paths and resolved symlink aliases. `DEPLOYMENT_SHARED_WRITABLE_MOUNT`
means the shared writers need coordinated lifecycle maintenance before a fresh
preview. The updater never stops those writers implicitly. This early check is
an observation, not a whole-host writer-exclusion guarantee; the existing byte,
metadata and restore-rehearsal checks remain required.

A console update must not leave the office stopped. The
[deployment guide](../crates/reverie-deployment/README.md) describes the
behaviour in full; in outline:

- Preview states how many bytes the stop will copy and read back. Apply checks
  the rehearsal directory, the backup destination and the free space for the
  archive and the restore rehearsal before it stops the office. Both copies
  must leave one thirty-second of each filesystem free, at most 64 GiB.
  `check-storage` runs the same checks at any time.
- During the backup, only mounts on, above or inside the directories the backup
  uses are compared. Unrelated containers starting or exiting do not fail it.
- If apply fails after the stop and before the new console has ever started,
  it starts the original console again and reports both the failure and the
  restore. A bounded update of a producer-qualified image pair can also
  restore after an acknowledged start and confirmed stop of the candidate.
  The deployment guide describes that profile and how an unsettled Engine
  effect holds further mutations. A Docker restart while the office is stopped is reported as
  `DEPLOYMENT_ENGINE_RESTARTED` and the original office is started again
  across it.
- `rollback` never repeats an effect. After its one attempt it only records
  the restore once the original console is observed running and ready.
- An update that stopped the office and got no further is closed by the same
  `rollback` once the original office is running again because someone else
  started it: it changes no container and records the restore with the
  office's new process. A return to the original office accepts the socket
  and default bridge that Docker creates again when it restarts; nothing else
  is relaxed.
- An apply that ends ready removes the backups and rehearsal copies of
  closed, superseded operations and reports them as `backup_retention`. It
  keeps those of the active operation and of the one before it. When its own
  backup would not fit, apply removes them before it refuses.
  `prune-deployments` reports the same storage at any time, and with
  `--apply` removes it.
- After a device number changes, automatic retention leaves the old
  rehearsal alone. Use `inspect-rehearsal OPERATION` to check a closed,
  superseded extraction after its archive has been retired. The service
  verifies the original root inode, an independent bind recorded by both
  deployments and the complete extracted manifest against the original
  snapshot receipt. A match is a read-only observation. It leaves the
  operation, its recorded identity and all files in place.

These are local owner commands over the shared application service. The
standalone owner API does not yet expose them; a GUI or HTTP adapter must call
the same service functions and must not reimplement the checks.

An outside-product replacement can leave a terminal active claim pointing at two
containers that no longer exist. The local owner may explicitly select
`preview --adopt-stale-claim OLD_OPERATION --expected-current-container FULL_CID`
alongside the existing image/profile/network/writer selections. Format 6 records
the old immutable READY/candidate/plan and the selected current website. It does
not turn that old READY receipt into current readiness. Both old exact CIDs must
return authenticated complete Engine 404 responses; the current registered
website must pass fresh configuration, init-incarnation, bind custody, native
process-tree and status checks. The three declared data/home/workspace bind
grants must agree; this does not prove old inode or data continuity.

Preview only freezes the selection. Prepare repeats the observations after
archiving the active claim, before atomically handing it over under the original
installation lock. Old records remain intact. Any uncertain handover or receipt
failure holds the original attempt before candidate creation; inspect its status
and retained records rather than submitting another operation or editing claims.

This follows Docker's documented [bind-mount write semantics](https://docs.docker.com/engine/storage/bind-mounts/).
Docker's [container commit](https://docs.docker.com/reference/cli/docker/container/commit/)
pauses the selected container and excludes mounted-volume data, so an image
commit cannot provide this shared-data backup. Coordinated shared-writer
quiescence remains a product workflow requirement.

## Office recovery supervisor

Under the boxed laptop runtime the office checks every employee who should be
running (in the office, `desiredRunning`) every thirty seconds and takes the
next mechanical repair step itself. An employee who is stopped or out of the
office is never read or repaired; only the approved limits of a laptop that is
still running are kept in place for them (below). It runs no HTTP request of its own: each step
is the service call behind the owner route for that step, recorded in the admin
audit log as `office supervisor` with one console line `[supervisor] …`.

`GET /api/company` carries a `supervisor` object on each employee: `condition`,
`sentence`, `code`, `since`, `last` (what it did and how that ended), `next`
(what it will do and no earlier than when), `waitingFor`, `waitingUntil` (when
that wait ends by itself, where it is known), and `needsHuman` (what a person or
a managing agent has to do, with the route to call). The company card shows the
short form and keeps the sentence in its tooltip.

No path of the supervisor ends for good. `needsHuman` is set in three cases
only: the owner switched that kind of step off in the company settings; the
office has nothing approved, or nothing on record, to act with (below); or a
step belongs to another part of the office that still names a person. A wait says what it waits for,
and `waitingUntil` says when it ends where a clock decides that.

Steps, least destructive first, each bounded per round. A round ends after ten
healthy minutes, and it also ends six hours after its last attempt: the counts
are then cleared and the steps start again from the first one, for every path.
While a used-up round waits for that, `waitingFor` reads “the next round of
repair steps, which starts at …” and nobody is asked for anything.

| Step | When | Bound |
| --- | --- | --- |
| Continue the laptop (the recorded request again) | the operation offers `continue` or `retry` | 4, spaced 30 s to 5 min; once when only `continue` is offered and the request was refused with a code that only a fresh laptop settles |
| Put approved limits back in place (the shared pool first, then the laptop's own) | a running laptop's read offers `repair-pool` or `repair` | the same 4 |
| Give the owner's standing default limits | no laptop and no approved resource limits, with the standing defaults switched on | 2 |
| Start a fresh stopped source | no record, approved limits | 3 |
| Continue a held plan move (`continue-original`) | a Docker move is `recovery-required` | 3 |
| Wake (attach a provider that already runs) | the terminal is not connected, or the session is not in a laptop | 6; once when the terminal's input is also held for good and the wake was refused |
| Put the plan's sign-in back into the laptop | the agent shows the provider's sign-in screen | 3, spaced 1 to 5 min; once when the laptop then holds a usable sign-in, or has no sign-in folder of the plan |
| Abandon a held plan move, or close one from before the laptop runtime | continuing did not help or is not offered, and the same error lasted 15 min (30 min when the cause lies outside the move); never a move whose new laptop is up with the employee bound to it | 2 |
| Rebuild the laptop, then start it | the operation cannot advance, the engine refused the laptop its GPU or a laptop made without the GPU may have it back ([below](#a-gpu-that-cannot-be-attached)), an unused laptop was made for an earlier laptop image, a code the office does not recognize has stood for 30 minutes, the laptop has been starting for 15 minutes, the agent stays parked on a provider start-up screen ([below](#provider-start-up-screens)), or the laptop is gone while an earlier laptop operation is on record. At once when nothing runs in the laptop; otherwise between the agent's turns | 2, and 2 per day across rounds; a parked agent again 3 hours after its last rebuild |

One step belongs to no employee: the pool that all laptops share. The
supervisor recovers it by itself after a host restart, before it rebuilds
anyone. See [after a host restart](#after-a-host-restart).

A laptop record can offer `continue` for a step it has not issued while the
request is refused before that step, for example a set-up that was made for a
laptop image the office no longer uses
(`DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED`). The supervisor sends such a
request once. When it is refused with a code that only a fresh laptop settles,
it does not send it again and goes on to the rebuild, three minutes after the
problem was first seen, and then starts the fresh laptop. With
`supervisorAutoRepair` off it sends the request once and then names that switch
and the rebuild calls.

An office terminal whose input is held for good was the first case in which
the supervisor rebuilds a laptop its agent still runs in. The hold records an input
that may have been sent and was never confirmed; neither a healthy laptop nor a
new terminal client clears it, so every wake is refused, chat cannot reach the
employee and the office can never type to that agent again. The supervisor
wakes once. When that is refused it goes on to the rebuild, three minutes after
the problem was first seen, but never in the middle of a turn: the office
terminal must show the agent idle and its pane must have been silent for two
minutes, and both are read again immediately before the rebuild is requested.
The running laptop is discarded only when it is the one recorded laptop of that
employee. While a turn is in progress, or while the office is not reading the
pane, it waits and asks nobody. An agent that ended its
turn with work left running (a monitor, a background shell) is given four
hours from when the office first saw that work, and is then rebuilt with it
still running. The
home directory is
kept and the fresh laptop is started as after any rebuild. With
`supervisorAutoRepair` off it wakes once and then names that switch and the
calls, including `confirmDiscardRunning`. A terminal that is not connected but
still takes input is only woken, never rebuilt.

The same rule serves every other laptop that only a rebuild settles while an
agent runs in it. Such a laptop is rebuilt between the agent's turns and never
in the middle of one, and only for what the laptop itself reports:

- The laptop's own read, made in that pass, must say that it is held or
  unfinished. A read that says ready wins over the office's older reports of
  the laptop (its last attempt to attach a terminal, a health reading): what
  is wrong then is the terminal, and the step is the wake.
- A laptop whose agent the office can reach (its pane is attached and read) is
  rebuilt only for a cause a rebuild is known to settle: a code the table lists
  as such, for example a limits helper that failed for good,
  `DOCKER_CONTINUATION_FOREIGN_PROVIDER` (something the office did not start
  runs in its terminal). A code the table does not list is not such a cause:
  while the office terminal is attached to the agent or reads its pane, the
  laptop is never rebuilt for it, and the code is reported and read again.
  Only once the agent cannot be reached at all is the laptop rebuilt for it,
  under the two-hour rule below and the office-wide brake. For any other hold (a step to send
  again, a read that never succeeds, a set-up that stopped) such a laptop is
  kept, and the steps that discard nothing go on in their rounds.
- A laptop whose agent the office cannot reach at all is rebuilt for any hold,
  after the two hours described below.

- A turn the office terminal shows in progress is waited for, however long it
  lasts.
- An idle pane must have been silent for two minutes. The step asks the same
  of the pane itself, and where the reason is a held laptop it reads the laptop
  again too; a laptop that has finished meanwhile is kept. From that look until
  the rebuild has returned, the session's input is held and chat for it stays
  queued, to be delivered to the new laptop. The rebuild then makes its own
  checks and prepares the sign-in folder, and immediately before it stops the
  laptop the pane is looked at once more: a turn that started, or a pane that
  printed, since the proof stops the rebuild with nothing stopped.
- Work the agent left running when its turn ended is given four hours from
  when the office first saw it. That clock is the work's own: it is kept while
  a turn runs, ends when an idle pane shows no such work, and starts again at
  an office start. Only work the agent's pane announces is seen. A job started
  under `nohup` or in a detached tmux is not: nothing the office reads from a
  laptop today says that other processes are working in it.
- A laptop is called empty only on a finding. When the tmux socket file of a
  laptop is missing, the read inside the laptop answers "nothing runs" only
  when no tmux process of the laptop user is alive; otherwise it does not know.
- A read that cannot say what runs in the laptop is never taken for an empty
  laptop. It is asked again for fifteen minutes; after that the laptop is
  treated as one an agent runs in.
- A pane the office cannot read at all has no turn to wait for. That is the
  case after an office restart for a session whose input is held (the office
  has no terminal on it), and for a process the office did not start. A read
  inside the laptop is made first, and a laptop it shows to be empty is rebuilt
  at once. Otherwise the laptop is rebuilt two hours after the problem was
  first seen, and `waitingFor` names that time. Two hours is four times what an
  ordinary turn is given; what an unusually long turn can lose is its
  unfinished step, because the home directory and the conversation saved in it
  are kept and the fresh laptop continues that conversation.
- Only the one recorded laptop of the employee is ever discarded this way. A
  second running laptop, or a running laptop that is not the recorded one, is
  refused.

Across the office, the rebuild of a laptop an agent runs in is braked, because
one fault of the office or of something all laptops share looks like the same
fault in every laptop:

- At most one such rebuild an hour, across all employees and across office
  restarts. `waitingFor` reads “the limit of one rebuild an hour, across the
  office, …” with the time.
- While the office reads none of its laptops, no laptop is rebuilt for a pane
  it cannot read: the fault is taken to be the office's own. After thirty
  minutes of that the office asks for its own restart
  ([below](#the-office-restarting-itself)). Only when a restart was tried
  within the last six hours, this office does not restart itself, or its
  limits (two restarts a day, an hour apart) forbid one now, is the cause
  treated as one that several employees share. Without the last of these, an
  office that had restarted itself twice in a day rebuilt nothing for a pane it
  cannot read from the seventh hour after the later restart to the end of
  that day.

  “Reads none of its laptops” has one meaning. The container engine reports
  at least two laptops running, the office can attach to or read none of
  them, and it reads no other laptop either. A laptop counts when its own
  read says ready and no terminal is attached, or when the engine lists it
  as running with an agent in it and reading it fails. Nothing else counts:
  not a stopped laptop (as after a host restart), not one that is being set
  up, started, rebuilt or moved to another plan, not one that waits for the
  shared pool, not one that an operation of the office's own holds, not one
  held in the middle of its set-up, not one whose agent has exited, and not a
  terminal whose input the office itself holds. An employee who is merely
  held says nothing about the office.

  One laptop that runs and cannot be read is as likely that laptop's fault
  as the office's, and a restart drops every terminal. So with exactly one,
  in an office of one employee as in any other, the laptop's own steps apply
  (it is rebuilt after two hours without a reading) and the office does not
  restart itself.
- A cause that more than one employee in the office shares is rebuilt for
  nobody at first. Once it has been shared for thirty minutes, one laptop is
  rebuilt as a probe, and no other laptop is touched until that one is healthy.
  Then the next follows, an hour later at the earliest. A probe that does not
  come back healthy leaves every other laptop as it is.

The worst case is therefore one working agent's turn lost per hour across the
office, and for one laptop two a day.

Agents that exit in several laptops at once point at what they share: the
provider, or an update of its client. A rebuild of a laptop whose agent exited
discards no agent, so the limit of one an hour does not apply to it, but the
same probe does: when more than one employee in the office is held for the
same cause and the read finds this one's agent exited, one laptop is rebuilt at
once as the probe, and no other laptop held for that cause is rebuilt until the
probe has been healthy for ten minutes without a break: a probe that is
healthy for a moment between two exits, as in a crash loop, does not count.
Then the next one is the probe. After an office start no such laptop is
rebuilt before every employee in the office has been looked at once, so the
first pass rebuilds one laptop at most. The others' `waitingFor`
names the employee they wait for. A probe that does not come back keeps its own
steps and its own limit per day. The office's crash wake does not restart an
exited agent: it only attaches a terminal to a provider that already runs, for
the one employee chosen for it, at most three times in fifteen minutes. The
rebuild is the first step that brings such an agent back.

A laptop code the office does not recognize is not acted on at once: it may be
a state of a newer laptop runtime that settles by itself. The recorded request
is sent again when the laptop offers that. When the code still stands after
thirty minutes the laptop is treated as held, under every rule above, except
that an agent the office can reach is never given up for it. A code
that only the office's attach report carries, beside a laptop whose own read
says ready, is reported and watched and is never a reason for a rebuild. A
laptop that has been starting, or between two states, for fifteen minutes
without becoming healthy is treated as held from that moment: it is rebuilt at
once when nothing runs in it, kept while the office can reach its agent, and
rebuilt after two hours when it cannot. A hold reported with no code at all is
watched for thirty minutes like a code the office does not know.

A step that an office restart interrupted is settled as failed at the next
office start, so nothing waits for its outcome. An interrupted rebuild counts
against the limit per day, because it may have been carried out.

A step that has not returned after thirty minutes is taken as interrupted in
the same way, with a line `[supervisor] … has not returned after … minutes;
taken as interrupted` and an audit entry `supervisor_step_unreturned`, and the
employee's steps go on. Every container engine call of a rebuild, the longest
step, ends after thirty seconds, and a rebuild makes some fifty of them in a
row, so about twenty-five minutes if each ran to its limit (an estimate from
reading the steps; a healthy rebuild takes well under a minute). Nothing stops
the step itself. A second rebuild of the same laptop meets the rebuild
service's own rule of one operation per employee at a time: it is refused as
busy, which spends no attempt, for as long as the first runs. While the rebuild service holds
its flight for the employee, the employee reads as busy (`continuation-flight`,
“a laptop set-up step that is running”), so no other step of the ladder acts
beside it, and the laptop set-up service itself refuses a set-up step or a
repair for that employee with `DOCKER_CONTINUATION_BUSY`: between the stop of
the old laptop and the retirement of its record, such a step would act on a
laptop that is being discarded. If the first
returns later, its outcome is written to the log and changes nothing else.
The rebuild's hold on the session's input and chat ends at the same thirty
minutes, with a line in the log, so a rebuild that never returns does not keep
the employee's chat queued for good. A turn that starts after that is still
protected: the rebuild's last look at the pane before it stops the laptop
refuses to stop it. Once the rebuild has begun to stop the laptop, that look
is no longer made, so the hold is not let go at the thirty minutes: a prompt
typed then would go into a laptop that is being stopped. It ends when the
rebuild returns, or an hour after the stop began, whichever comes first.
What follows the stop is a chain of the same thirty-second engine calls as
what came before it, so a rebuild still running that long after its stop has
hung, and the chat is not held for ever.

The limit of two rebuilds per laptop per day is a pause. `waitingFor` reads “the
daily limit on rebuilds of one laptop (2) … the next one may run at …”, and the
next day the ladder goes on by itself. A laptop whose agent is parked on a
provider start-up screen is the exception: once its two rebuilds of the day are
spent, it may be rebuilt again three hours after its last rebuild
(`parkedRebuildAfterMs`), so such an employee is never left a whole day without
a step ([below](#provider-start-up-screens)). The same holds for a ready laptop
whose agent has exited (`provider-exited`: "No running agent is confirmed in …'s
laptop"). The office has no step that starts an agent again inside its laptop,
so the rebuild is that employee's only way back, and it gives nothing up: no
turn runs, the conversation is in the home directory the rebuild keeps, and the
rebuild still waits for a read that finds no agent in the laptop and for work
left running beside one. Once the two rebuilds of the day are spent, such a
laptop is rebuilt again three hours after its last rebuild; `waitingFor` then
reads "the next rebuild of this laptop at …". A read that finds an agent after
all, or cannot say, puts the limit per day back. The rebuild of a laptop that was
stopped from outside together with its storage holder, as after a host restart, is
neither held back by this limit nor counted against it
([after a host restart](#after-a-host-restart)).

Every wait above that ends in a laptop being rebuilt (fifteen minutes of
starting or of an unreadable laptop, thirty minutes of an unrecognized code,
two hours without a reading of the pane) counts only an
unbroken run of that same state as this office process saw it. A start that
follows a plan move, a start-up screen or the wait for the office's own restart
begins its own fifteen minutes, and a state that cleared and came back is
counted from its return. An office start begins all of these again at the
first look: the office watched nothing while it was down, and every employee
reads as starting for a minute while their terminal is attached again. What
paces the steps (when a problem was first seen, the attempts, the day's
rebuilds) is kept across an office start.

It never types into a sign-in screen (what it does about one is described
[below](#provider-start-up-screens)), never chooses limits
or a laptop layout of its own, never returns anyone to the office, and never
rebuilds a laptop in the middle of its agent's turn. A rebuild
reuses, verbatim, the layout of the employee's most recent laptop operation; an
employee with none on record is given the standing default (below). A stopped or missing
laptop is rebuilt while another laptop of the box runs. When none does, that is
what a host restart looks like: the supervisor recovers the shared pool first,
by itself, and the rebuild waits for that
([after a host restart](#after-a-host-restart)). A plan move is never left alone, whatever its error says: see
[a plan move that stopped part-way](#a-plan-move-that-stopped-part-way).

### Standing defaults for limits and layout

Two things about a laptop are approved by the owner for each employee: its
resource limits (`PUT …/docker-policy`) and its layout (the `template` of a
rebuild or reprovision request). An employee who had neither used to wait for
the owner. The company setting `supervisorStandingDefaults` (absent means on)
lets the office give such an employee what the owner already approved for the
other employees of the same company, reduced so that nobody is given more than
every one of them has:

- Limits: all of them must be in the same shared pool with the same pool
  limits. The employee's own limits are the smallest of each value (hard and
  soft memory, swap, tasks, CPU weight) and the processors all of them may use.
  They are saved through the store method behind the docker-policy route; the
  setting and the derived values are read again inside that save.
- Layout: read from the employee's own last laptop wherever its container can
  be read (one read-only inspect): the user it ran as, the drives it had and
  whether it could write on them, its office network, and the folder of its
  plan sign-in when that is kept outside its home. What the other laptops share
  fills in only what the own laptop cannot say: the scratch root of a laptop
  from before that layout, and everything for an employee whose laptop is
  gone. For that all of them must run as the same user and keep scratch space
  under the same root, and the drives are the ones every one of them has,
  read-only. The office network and the sign-in folder are never taken from
  another employee. An employee whose plan needs a sign-in folder and whose
  laptop cannot be read gets no layout: the rebuild step refuses and says why,
  because a laptop built without the folder would stop at the sign-in screen.
  The layout is used for a rebuild and is recorded with that rebuild, as an
  owner's layout is.

The office makes up no number and no path. Where the others disagree on the
pool, the user or the scratch root, or no other employee has anything
approved, there is no default: `needsHuman` says so and names the call. With
the setting switched off, `needsHuman` names the setting. Each use is in the
audit log (`supervisor_apply_standing_limits`, or the rebuild's own entry).

A newly hired employee has neither, and is given both the same way; the next
section says how their first laptop is made.

One state is left that the office cannot leave by itself: an employee who has
never had a laptop in this office and was not hired into the laptop runtime
(see below). Nothing on record says that a new, empty home directory is theirs,
and the office never puts an employee who may have data elsewhere on an empty
one. The supervisor says so, goes on reading, and starts a stopped laptop of
that employee as soon as one exists.

### A newly hired employee's first laptop

`POST /api/company/hire` in the laptop runtime makes the employee's session
the ordinary way (case folder, recipe, saved state) but does not start the
agent inside the office: the quick start that makes it carries a one-time
permission that only the hire's own composition in this office process can
issue (`deferred-launch.ts`), and starts nothing. Before the employee is
published, the hire records a first-laptop request for that session in
`docker-first-laptop.jsonl` beside the company store; a request that cannot be
recorded fails the hire and leaves no employee and no session behind. Once the
employee is published, the office lets go of its own unlaunched terminal object
(the saved session is kept), so nothing can start the agent in the office
meanwhile. The answer carries `laptop: "requested"`.

The supervisor then treats the employee like any other who has no laptop yet,
with no owner step:

1. No approved limits: the standing default limits (above), condition
   `laptop-not-started`, code `no-policy`, step `apply-standing-limits`.
2. Code `first-laptop` ("was hired and the office is making their first
   laptop"), step `start-continuation` (retry tier: twenty seconds' dwell,
   three attempts, one and five minutes apart, the ladder starting again after
   its long backoff). The step first makes the laptop's source
   (`DockerFirstLaptop.ensure`), then reads the policy and begins the ordinary
   laptop set-up from that source, exactly as the owner's
   `docker-policy`/`docker-continuation` calls do. The set-up builds the pool,
   the destination, its limits and identity, and launches the agent in the
   laptop. Audit: `supervisor_start_continuation`.
3. Any set-up step that stops part-way is a laptop record like every other
   one: the supervisor resends it, and rebuilds under the usual rules. From
   the moment the record exists the employee is never given a first laptop
   again.

What the source is built with is derived once, at the first attempt, and kept
in the request's record; nothing is chosen by the office:

- the private home is `<stateRoot>/employees/<employeeId>/home` and the shared
  Nix store `<stateRoot>/nix`, where every other laptop record of the company
  has its home under that same `<stateRoot>`;
- the layout is the standing layout: the user and scratch root every other
  laptop has, and only the drives every one of them has, read-only;
- the plan sign-in is routed as a rebuild routes it: a plan that launches
  natively gets a seat folder inside the new home, into which the office places
  its own signed-in copy of the plan. A plan the office is not signed in to
  stays the owner's to sign in (`DOCKER_REPROVISION_SEAT_ACCOUNT_SIGNED_OUT`).

Then, each step idempotent and settled by reading the Engine again:

1. The home (`<stateRoot>/employees/<id>` and its `home`) and scratch
   (`<scratchRoot>/employees/<id>` and its `tmp`) directories, mode 0700, made
   by a fixed, networkless helper from the worker image running as the laptop
   user (`docker-new-employee-storage.ts`). It binds only the two parents every
   laptop already uses, neither recursively, only adds what is missing and
   refuses a link or a directory that is not the laptop user's with mode 0700.
2. The employee's office network `reverie-boxed-api-<employee id without
   dashes>`, labelled `reverie.boxed.employee=<id>`, a plain local bridge, with
   the office's own container (the one the office process runs in, under the
   deployment name) attached as its only member and only alias
   (`docker-office-network.ts`). This is the exact form the deployment tooling
   accepts for a bridge the office gained while it ran; it makes none itself.
   A bridge of that name with any other member or label is refused. Until the
   laptop is running, the office is the bridge's only member; an office update
   made in that window carries the bridge as it is
   (`crates/reverie-deployment`, `networks/worker.rs`: the console as the only
   member, the exact name above and the employee label as its only label).
3. The intent to create the source, written first; the worker image's store
   preparation and the seat folder; the creation under a name derived from the
   operation. A lost reply or an office restart finds the same container by its
   labels and never makes a second one.
4. The created source, read back against its configuration and the
   continuation's own rule for a source, and recorded. A recorded source that
   the Engine positively lists as gone, or that was made for an image the
   office no longer accepts and never started (that one is removed first), is
   followed by one new operation with the same plan.

It never acts for an employee who has, or has had, a laptop record, a published
laptop or a container labelled as theirs (those are rebuilt), never for a
session the hire did not record, and never changes the employee record
(SPEC_0007). It respects `supervisorStandingDefaults`.

A hire the office abandoned leaves its office network behind. Every half
hour the supervisor looks for one (`DockerFirstLaptop.releaseAbandoned`), under
`supervisorEnabled` and `supervisorAutoRepair` of the hire's owner. A hire is
abandoned when its first-laptop record has a plan and the employee was removed
or sent out of the office, and the employee never had a laptop record, a
binding or a container labelled as theirs (a positive listing, any state).
Then the office leaves the bridge (`network disconnect`) and removes it
(`network rm`), never by force, and only while it is exactly the bridge step 2
makes and nothing but the office is attached to it in any state
(`docker-office-network.ts` `releaseOfficeNetwork`). Anything else is left as
it is. A hire that is only stuck (an image that is not there yet, a store
preparation that failed) is not abandoned: its bridge stays for the next
attempt. Each bridge taken down is in the audit trail as
`supervisor_release_hire_network`. An employee sent out and back in later is
given the bridge again by step 2.

What still needs a person: an office in which no other employee has a laptop
record and an approved layout and limits. There is no approved home root, user,
scratch root, drive or limit to derive a first laptop from, and the office
makes none up. The supervisor reports `no-policy` with "No employee of this
office has approved resource limits" and, for the layout, "no other laptop of
this office has one the office could build with. Create the first laptop of
this office once with the host set-up"; the step's refusal codes are
`DOCKER_FIRST_LAPTOP_NO_STORAGE_ROOT` and `DOCKER_FIRST_LAPTOP_NO_STANDING_LAYOUT`.
Later hires of that office are then built from what is approved for it.

### When the fixed rules are not enough: another agent is asked

Some problems will always fall outside the fixed rules above. When one has
outlasted them, the office asks another agent to look into it and fix it, the
way a person would, through the owner workflows the product already has. The
company setting `supervisorEscalation` switches this on (absent means on). The
rules are in `supervisor-escalation-policy.ts`.

When. An escalation opens for an employee who is in the office when, in the
supervisor's report:

- `needsHuman` has been set for five minutes;
- the same condition that is not healthy has stood for thirty minutes with no
  step of the office left in this round (`next` is absent), or for two hours
  while the office still has steps it will take; or
- three steps in a row for the same problem came back refused or failed (a
  step that found the employee busy tried nothing and is not counted).

An employee on a plan at its usage limit whose laptop the supervisor finds
healthy is read as the plan fallback reports them
([below](#an-employee-whose-plan-reached-its-usage-limit)): `move-in-progress`
while the office moves them or only the owner can add room, and stuck (code
`PLAN_LIMIT_NO_MOVE`, with `needsHuman`) when the office's own move cannot be
made or keeps failing. A laptop problem the supervisor found comes first.

A healthy employee, one the owner stopped or sent out of the office, one whose
laptop is starting, one whose plan move is in progress and one with a step of
the supervisor running never escalate. One escalation is open per employee and
at most two across the office. The same problem of the same employee is not
escalated again for six hours after an escalation of it closed, and for a day
after the agent said that only the owner can settle it. The code of a problem
drifts, so the employee also has a floor of their own: no problem of theirs is
escalated for two hours after any escalation of theirs closed, and for a day
after one closed with `needs-owner` (`employeeFloorMs`,
`needsOwnerEmployeeFloorMs`). An escalation whose agent went away, that the
owner withdrew or that was switched off sets no floor.

An escalation that ran to its deadline while the employee still shows the same
problem did nothing, and is not left at that. Another colleague may be asked
about it fifteen minutes after it closed (`noEffectRetryMs`), and the same
agent is asked about that employee again only after six hours, so when nobody
else can be asked, the same agent is asked again then. One line in the owner's
office room says what the agent did, that it changed nothing, and who is asked
next and when. The next agent's brief lists the earlier escalation among the
steps already taken (`escalation -> no change: … was asked; did: …`).

Who. A colleague of the employee, never the employee itself: the employee named
in the company setting `supervisorEscalationEmployeeId` when that one is
healthy and idle, otherwise the employee with the best model among those who
are in the office, healthy, idle (the office terminal shows them between turns),
on a subscription plan (no endpoint paid by the token, so the work spends no
usage credits) and not already part of another escalation. With
`supervisorEscalationModel` set, only agents running that model are asked.
When nobody can be asked, the office says so in its log once an hour, its own
repair steps go on, and it asks again on the next pass.

A temporary agent is not started for this. A laptop exists only for an
employee (it is made from an earlier laptop's record and an office network the
host set up), and a session started outside a laptop would run inside the
office container beside every credential the office holds. An employee already
has its own laptop, a machine identity the office checks on every request, and
a plan.

The office sends a short request in the helper's direct conversation with the owner.
It creates no escalation channel. The private brief covers the employee's condition, what the
office is waiting for and what it would need a person for, the supervisor's
last steps and how they ended (codes and short phrases, with anything that
could be a secret, a token or a home path, removed), the plans the office has,
what the agent may and may not do, the calls it can make, and how to report
back. `GET /api/company/escalations/:id` (`reverie agent escalation show <id>`)
returns the brief, the plans and what was done so far. Each step in the
brief names its route beside its command, so an agent whose client lacks the
command calls the route with `reverie agent api` (see
[the reverie command in a laptop](#the-reverie-command-in-a-laptop)).

The grant. The escalation carries a grant for exactly one agent binding (its
employee, session and generation) and exactly the one employee it is about. It
is checked against the live binding on every use and ends when the escalation
closes. Titles, room seats and owner-set lists play no part. It covers:

| What | How |
| --- | --- |
| Read the employee's status, laptop and supervisor report | `GET /api/company`, `GET …/docker-policy`, `POST …/docker-continuation/observe` |
| The retries the office makes | `POST …/wake`, `POST …/reconnect`, `POST …/docker-continuation` and `…/docker-continuation/repair` (the recovery grant's routes, for this employee only; the repair puts this one laptop's already approved limits back in place and changes none) |
| The employee's model | `PUT /api/company/employees/:id/model` (the model service types `/model` only at an idle, empty composer) |
| `/compact`, or Escape on a menu or limit prompt | `POST /api/company/escalations/:id/input` with `key` `compact` or `escape` |
| Rebuild the laptop | `POST /api/company/escalations/:id/rebuild`: the supervisor's own rebuild step, at its next pass |
| Move the employee to another plan | `POST /api/company/escalations/:id/plan-choice`, then `POST /api/company/escalations/:id/plan-move` to that plan only |
| Report back | `POST /api/company/escalations/:id/close` with `fixed` or `needs-owner` and a one-line reason |

Nothing else is granted: no other employee, no credentials, no settings, no
change to any resource limit, nothing on the pool every laptop shares (the
`…/docker-pool/…` routes, status, repair and reconcile included, take only
the owner-granted permission: `CompanyService.sharedPoolRecoveryAction`; the
supervisor repairs the pool by itself), no attendance, no deletes of homes,
plans or history, no sign-in, no subscription, no usage credits. A route the grant does not cover
refuses as it refuses any agent without the permission; a refusal for another
employee says `SUPERVISOR_ESCALATION_SCOPE` and names the employee the grant
covers. The input route takes only the two keys, so `/clear` cannot be sent.
`compact` is typed as `/compact` only at an idle, empty composer with no
dialog, menu or start-up screen up. Escape is sent only while a menu, a dialog
or a limit prompt is up and no turn runs, since Escape interrupts a turn; it is
the one key the office answers a limit prompt with, never a digit or Enter.

The rebuild is taken at the start of the supervisor's next pass, as the
supervisor's own step and under all of its bounds: one step per employee at a
time, the attempt saved before its effect, two rebuilds per laptop a day, one
rebuild an hour across the office of a laptop an agent may run in, the owner's
switch `supervisorAutoRepair`, and the step's own proof. Every rule that keeps
the supervisor's own rebuild of a laptop an agent may run in from costing work
is applied to it on a read made at that pass (`requestedRebuildWait` in
`employee-supervisor-policy.ts`): no operation of the office and no plan move
holds the employee, the laptop layout is on record, an agent runs in the
laptop or may (an empty or stopped laptop is left to the supervisor's own
rules for one), and the agent is between turns. Between turns means the office
terminal shows its agent idle and silent for two minutes, read again
immediately before the stop; work the agent left running in the background,
or that the read inside the laptop found beside the agent (or could not rule
out), is given four hours from when the office first saw it, as for the
supervisor's own rebuild. A turn in progress, or a pane the office does not
read, refuses; the fixed two-hour rule above still covers a pane that cannot be
read. The agent judges the cause, so the supervisor's rules about causes (a
laptop whose own read says it is ready) do not apply; the rules about what a
rebuild may cost do. The route answers within a minute with the outcome, or
says that the rebuild is still asked for.

The plan. The agent may choose the plan it judges best for the owner. It reads
the plans the office has as the plan fallback reads them (provider, signed in
or not, both usage windows, how many employees are on each, whether it is
billed per use or showed extra usage, and why the fallback's fixed rule would
not move anyone there) and the employee's harness, in its brief and from
`GET /api/company/escalations/:id`. The owner's `GET /api/plans/fallback` is not
widened for this: it also lists every other employee, and the escalation read
gives the agent the same plan data for its one employee. When it does not know
which plan is best, or what a plan costs or offers today, it looks the latest
plans up on the providers' own pricing pages with its own web tools; the office
makes no web request of its own for this. It chooses among plans the office
already has signed in, under the same money rules as the plan fallback:
`plan-choice` refuses a plan that is not signed in
(`ESCALATION_PLAN_NOT_SIGNED_IN`) and one billed per use or with extra (paid)
usage seen in the last seven days (`ESCALATION_PLAN_SPENDS_MONEY`). When the
best plan is one the office does not have, the agent names it as `better`
with its label, an `https` link and the reason. The link must point to a
provider's own domain: `anthropic.com` or `claude.com` (Claude),
`openai.com` or `chatgpt.com` (Codex), `google.com` (Gemini), or a
subdomain of one, on the standard port and without a user name
(`PROVIDER_PRICING_DOMAINS` in `supervisor-escalation-policy.ts`, kept for the
CLIs the registry knows); any other link is refused with
`ESCALATION_PLAN_LINK`. The owner is told once, in the office room, with that
reason and the link (once per escalation, and once a day for the same plan).
The message is shown as the agent's own, under its name, never as the office
supervisor's; so is the message of an agent that reports `needs-owner`. The
agent meanwhile moves the employee to the best signed-in plan.

The move itself is `POST /api/company/escalations/:id/plan-move`, to the plan
recorded as the choice only. It goes through the plan fallback's one entry for
a plan move ([below](#an-employee-whose-own-plan-cannot-be-used)), with an executor built
from the agent's own request, so it meets every check that entry makes: the
employee in the office and between turns, no other move of theirs open, one
move the office requested in flight across the office, and a target that is
signed in, has room (below 80 % of its five-hour window and 90 % of its week)
and is never billed per use. The agent may choose a different plan than the
fixed rule would; it may not choose one those rules refuse. Every fence of the
move service, the paid-dispatch fences among them, is unchanged. The grant
admits the move only while the escalation's own request is being made and
while that move is the plan fallback's move in flight, so a move forced by
hand past the plan fallback is refused. While the move runs the escalation does
not close as recovered or timed out, and the agent cannot report back; once
the move has ended it closes as usual. The choice, its reasons and the move are
kept on the escalation.

Once the employee is healthy again (their report says so, or the escalation's
healthy clock runs), the agent can no longer act on them: a key, a rebuild and
a plan move are refused with `ESCALATION_EMPLOYEE_HEALTHY`, and the
supervisor refuses a rebuild of a healthy employee too. The agent may still
read the escalation and report back.

Closing. An escalation closes when the employee has been healthy for ten
minutes without a break (`recovered`), when the agent reports (`fixed` or
`needs-owner`), two hours after it opened (`timed-out`), when the agent's
binding changes or it leaves the office (`fixer-lost`, and another colleague
may be asked after thirty minutes), when the owner stops the employee or sends
them out of the office (`withdrawn`), or when the setting is switched off. The
grant is revoked at that moment: an action captured before refuses its next
check. The escalation and audit log retain the record. For `needs-owner` the office
posts one message in the owner's office room with the agent's reason, shown as
the agent's message. The close records what the agent did on the escalation (its
keys, rebuild, plan choice and move, and every use of a permission for that
employee, whether the escalation's grant admitted it or a permission the owner
gave the agent itself), in its last step and its audit entry. The
owner, signed in, may read an escalation and close it too.

What the office settles itself is never handed to the owner. An agent's
`needs-owner` is refused with `ESCALATION_OFFICE_SETTLES` while the employee
has a plan move open, in flight or held (the supervisor continues a held move
and closes it by itself; no move is kept for the owner), and while a plan move
the agent asked for waits behind another one. The refusal is recorded on the
escalation, which stays open; no message goes to the owner and no day of
silence starts. The brief of such an escalation says the same, and that
`DOCKER_PLAN_REPLACEMENT_PRIVATE_OWNER_REQUIRED` from a laptop route or the
limits check means only that the laptop belongs to its plan move.

The plan fallback makes one move at a time. A `plan-move` asked for while
another move of the office is in flight is not refused: it is queued
(`"queued": true`, `phase` `queued`), recorded on the escalation, and the
agent is told in its room, once, when the office has no move in flight any
more; it then asks again, so the move is still the agent's own request.

An open escalation and its grant survive an office restart
(`supervisor-escalations.json` in the data directory). The grant is not
renewed by the restart: it still names the one binding it was given to. A
brief that an office restart interrupted is sent once after it.

Every escalation, grant, use of the grant (at most once a minute per
permission), action, choice and outcome is in the admin audit log as `office
supervisor` (`supervisor_escalation_open`, `…_grant`, `…_grant_used`, `…_acted`,
`…_input_compact`, `…_rebuild`, `…_plan_choice`, `…_plan_move`, `…_close`,
`…_grant_revoked`), with a console line `[escalation] …`, and
`GET /api/company` shows it on the employee as `supervisor.escalation`: its
state, trigger, agent, grant, plan choice, last steps and outcome. A closed one
is shown for a day.

### The office restarting itself

The laptop runtime is composed once, at start, from the fixed runtime
configuration and the private instance key, which the office keeps open and
compares on every use. Once either differs from what was read at start, every
laptop route answers `DOCKER_CONTINUATION_RUNTIME_CHANGED`, the supervisor
stops its passes, and nothing reads them again in place. A new office process
does. The office therefore ends its own process, by its ordinary graceful
shutdown, so that Docker starts it again; laptops keep running and are
attached again as after any office restart. It does the same when the
supervisor finds that the office reads none of its laptops for thirty minutes
(in the sense given [above](#office-recovery-supervisor): at least two laptops
that the engine reports running), and asks for it on every pass: a fault that
every running laptop shows at once is taken to be the office's own. It does so
only when all of this holds (the second and the first apply to a changed
configuration; a request of the supervisor counts its ten minutes from when it
was first made, and lapses when it is not repeated):

- the change has stood, with nothing about it changing, for ten minutes;
- a new process would accept the configuration that is in place and would read
  the same instance key (with another key every laptop's credential would be
  out of use, so the office never restarts itself into one);
- the Engine reports the restart policy `always` or `unless-stopped` for the
  office's own container. A container nothing would start again is never
  taken down;
- `supervisorAutoRepair` is not switched off;
- nothing the office itself runs is in flight for any employee, in the office
  or not: no open plan move, no laptop set-up, rebuild or limits repair, and
  no step for the shared pool that the supervisor is taking right now (the
  start of the stopped anchor, the end of a recovery, the removal of a dead
  anchor), and no repair step of the supervisor that is running (a wake, a
  sign-in put back, an owed handoff being typed, a rebuild), and none of the
  passes on their own timers that type into a pane or start an agent (a crash
  wake or owner start pass, until its ten-minute deadline; a key an escalation
  asked for; a rules reminder or an assignment goal being typed or watched
  for; a model switch being typed or confirmed), whoever asked for
  the restart: the supervisor's own request stays valid for two minutes after
  it last asked, and a handoff cut off while it is typed can never be typed
  again. A step that has not returned after thirty minutes no longer counts,
  whether or not its employee is still in the office. A rebuild or a repair
  of a laptop's limits that has not returned after thirty minutes no longer
  counts either: both are journaled, so a restart in the middle is recovered
  (a rebuild resumes from its journal entry, or, cut off before it retired the
  laptop record, is repeated from a fresh preview; a limits repair resumes its
  open attempt), and the restart is what ends one that hangs. A laptop set-up
  step is bounded the same way: each step writes its `…-issued` phase to the
  laptop record before its effect, and the next office observes the effect
  instead of repeating it; the provider launch is never repeated, and a
  record left at `provider-issued` waits for the provider to be seen running,
  or is replaced by a rebuild. While a step of the supervisor that was taken as
  interrupted has still not returned, the office itself asks for this
  restart on every pass (“a step of the office has not returned for half an
  hour, and only a new office process ends it”), since nothing else ends it.
  For
  a request of the supervisor there is also no pool step that is still to be
  taken. A restart would cut such an operation off, and for a plan move
  it would reset what the move has watched. The handoff a closed move still
  owes, or whose outcome is not known, is no such operation: it is on record
  and survives a restart. `waitingFor` then reads “the
  office to restart itself once … has ended”;
- it has not restarted itself within the last hour, nor twice within a day.
  The record is `office-self-restart.json` in the office data directory,
  written before the exit and read after it; a record that cannot be read
  counts as a restart made at that moment.

Meanwhile every employee's `waitingFor` says what the office waits for, with
the time of the restart or the condition that keeps it from restarting. The
restart is in the audit log as `supervisor_restart_office`. The office cannot
see the host's update tool. An update stops the office container before it
changes anything, and Docker does not restart a container it was told to stop,
so a restart of this kind cannot run into one.

Putting limits back is not changing them. A reload of the host's service
manager resets the limits that only a helper wrote, and every laptop is then
refused although its agent is still running. The supervisor calls the same two
repairs an owner would ([below](#put-approved-limits-back-after-a-reload-of-the-host-service-manager)),
which write the already approved values again. It never rebuilds a laptop for a
hold of the shared pool: a new laptop would join the same pool. When its four
attempts for such a hold are used up it does not stop: the limits check below
takes that employee over and asks for the pool's limits again about every ten
minutes, for as long as the hold lasts. `needsHuman` says so and names the
same calls.

That reload resets the limits of every running laptop, whoever it belongs to.
So beside the repair steps the supervisor checks the approved limits of each
finished laptop about every ten minutes, one employee per pass, and puts them
back when they are gone. A check that is slow goes on beside the passes: a pass
waits for it five seconds at most, the repair steps of everyone else go on, and
no other check starts before it has ended. A check that has not returned after thirty minutes is
given up, with a line `… keep-limits has not returned after … minutes` and an
audit entry `supervisor_keep_limits_unreturned`; the others are checked again,
and none is started for that employee until the hung one returns. It does this for every employee whose laptop may be
running, whatever their attendance and whatever their condition reads: one who
is running normally, one who is stopped or out of the office, and one who is
waiting for any repair, such as a lost terminal, a start-up screen or a
handoff that is still owed. The check itself finds out whether the laptop is
finished and running and whether another operation on it is in flight. Only
while a step of a plan move is running is the laptop left to the move. An
employee who was once moved to another plan has a laptop record that the move
made, and it stays that kind of record for good. Such a laptop gets the same
check as any other once no plan move of the employee is open; while one is
open, or while the office cannot tell, it is left to the move
(`DOCKER_PLAN_REPLACEMENT_PRIVATE_OWNER_REQUIRED` as the check's detail). The
check needs
`supervisorEnabled` only. It writes only values the owner already approved,
attaches no terminal, reads and starts no agent, changes no attendance and
spends no attempt of a repair step. `GET /api/company` shows the last check as
`supervisor.limits` (`at`, `outcome`, and `detail`: `unchanged`, `restored`,
`not-running`, or the code of a refusal). A line `[supervisor] … keep-limits`
and an audit entry `supervisor_keep_limits` are written when limits were put
back, and once when a check starts to be refused.

Neither the check nor the pool repair it may ask for writes the pool's
`cpu.max`: the laptop's writer sets `memory.swap.max`, `memory.high` and
`cpu.weight` of that laptop, and the pool's writer sets its memory, process,
CPU-set and weight limits. The owner's CPU limit for all employees stays as it
was set.

Before it writes anything the check reads the processes of every running
laptop. A laptop whose agent compiles ends processes all the time, and a read
that loses one is repeated up to eight times. When every repeat lost one,
nothing was found out and nothing was written: the last finding stands and the
check is made again a minute later, without a line. Only when that one loses
its read as well is the check written down as refused with
`DOCKER_RESOURCE_PROBE_PROCESS_EXITED`, and made again every ten minutes like
any other. A check that fails in a way the office has no code for is
written as `failed` with the type of the error. Its console line then also
carries, in brackets, what the error said of itself (its code, the exit status
or signal of a command that failed, and its message, on one line of at most 600
characters), and the audit entry carries the same text as `error`.
`GET /api/company` shows the type or code only.

Seven company settings switch it (`PUT /api/company/settings`, owner only):
`supervisorEnabled` (observe, continue, wake, put a sign-in back, record the
pool's observation), `supervisorAutoRepair` (abandon, rebuild, give standing
limits, restart the office, recover the stopped pool),
`supervisorStandingDefaults` (limits and layout for an employee who has none),
`supervisorPlanFallback` (move an employee whose own plan cannot be used,
and back; [below](#an-employee-whose-own-plan-cannot-be-used)),
`supervisorPlanLimitMove` (move an employee off a plan at its usage limit, and
back; [below](#an-employee-whose-plan-reached-its-usage-limit)) and
`supervisorPlanRebalance` (spread employees before a plan runs out;
[below](#ahead-of-a-plans-limit)) are on when absent. `acceptStorageRenumbering` is off when absent: it is the
owner's standing answer to a storage device change and is described
[below](#the-stored-home-of-a-stopped-laptop). Its pacing state is
`employee-supervisor.json` in the office data directory; deleting it only
restarts the waits. The waits of the pool step are kept in memory, so an office
restart starts them over, like the clocks above; every recovery it issues is in
the pool's own journal.

### Faults of the office's own loops

The office runs its background work on timers: the supervisor, chat delivery,
plan sign-ins and many smaller loops. An error in one firing of a timer is
logged with the loop's name (`[timer] <loop> failed; it runs again at its next
turn`) and the loop fires again at its next turn; it reaches nothing else. An
uncaught error that does not come from a timer is logged as recovered and the
office keeps running. The office ends its own process, so that Docker starts a
fresh one, only when the same uncaught error, raised at the same place in the
code, comes back sixty times within one minute: once a second for a whole
minute is faster than any of the office's timers fires, so only a fault that
every event hits keeps that rate, and a fresh process clears it. Errors from
different places never add up. Before it exits, the office writes the reason,
the place and the error to `process-fault-exit.json` in its data directory.

The crash wake of the recovery expert, the supervisor and the escalation to
another agent each run on their own half-minute timer, so a wake that hangs
holds up no repair; the office's own restart check still runs just before each
supervisor pass. A crash wake pass that has not finished after ten minutes is
given up (`[company] crash wake pass passed its deadline`): the step it hangs
in is told to stop at its next check, no recovery prompt follows a start that
comes back late, and the next pass and any owner start no longer wait for it.
The employee whose step still hangs keeps that step's hold, so no second start
of the same employee begins until it returns.

At start the office attaches its terminals to the running laptops in the
background, one laptop after the other, and starts chat delivery and every
loop at once. An attach that has not finished after three minutes is given
up for that pass: the laptop reads
`DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED` and is tried again by the
ten-second reconciliation, and the restore starts no second attach of it while
the first has not returned. Until an employee's terminal is attached, its
attach has returned, or its attach passed that deadline, that employee alone
waits: chat delivery keeps the employee's messages, including those queued
before the restart, and shows `waitingFor: the office is still attaching its
terminal after a restart`; the supervisor reports the employee as busy and
takes no step; the plan fallback and the crash wake leave it alone; the
model service types no `/model`; and the assignment goal service types
neither a rules reminder nor a goal, and waits further until
chat delivery has put that employee's deliveries from before the restart back
in its queue (the employee's `assignmentGoal.waiting` says which). The
employee's own calls to the office in that time are not refused as a bad
sign-in: the office answers them 503 with `Retry-After` and
`Docker worker identity not ready: the office restarted and is still
reconnecting to this laptop`, before any route runs. The laptop's `reverie`
says once that it waits, sends the same call again every three seconds for up
to 90 seconds, and prints that answer if the terminal is still not attached
then; a hook does not wait. A credential the record does not select is
refused with 403 as at any other time.

From the deadline on, an attach that hangs keeps nothing waiting: the
supervisor sees a terminal that is not connected (`viewer-lost`) and repairs
it on its ordinary ladder (`reconnect-viewer`, a wake that attaches the
terminal afresh while the attach given up is told to stop at its next check).
An attach that ends without the terminal (past its deadline, or failed) drops
nothing: the employee's deliveries from before the restart, and everything
posted to it meanwhile, wait for the next attach of that terminal, and are
delivered then. A full recovery after a storage reopen keeps them waiting too.
However the terminal comes back (the restore, a wake, a rebuild or a
relaunch), chat delivery finds it on its next pass and delivers what waited.
An attach that was given up and left no terminal at all, and that this office
has watched for 30 minutes, takes the path of a terminal whose input is held:
after the nudge, the laptop is rebuilt under that path's rules, between turns
when the pane can be read, or once it has been unreadable for the blind wait
of two hours. A restore that fails as a
whole is tried again after ten seconds, then at doubling intervals up to every
five minutes.

Nothing the office does on a timer should hold everyone else up while it
waits. The nightly chat backup runs SQLite's full integrity check of the live
`chat.db` and of the copy on a worker thread, so the backup at 03:30 no longer
stops the office for seconds; a file that fails the check is refused as
before. Chat delivery and the supervisor read terminal panes through tmux
without holding the office while tmux answers: delivery's look at a member's
pane before it writes, the polls that wait for a pasted line to settle and for
the turn to start after Enter, and the supervisor's look for a start-up screen
on each pass. The one read that decides whether a key is sent, right before
that key, stays immediate, so nothing can come between it and the key.

### A GPU that cannot be attached

Every laptop of a deployment with a `workerGpu` profile is given that GPU by a
CDI device request, and so is the office's model container (or, in an office
not yet updated to the model container, the office container itself). The container engine
refuses to start a container whose CDI device it cannot resolve (the driver
failed or was updated, the card is gone, the CDI specification is missing) and
refuses to create one whose GPU driver folders are gone. No laptop states that
it needs the GPU (see [employee GPU access](employee-gpu-access.md)), so a GPU
fault never keeps a laptop down:

- **A refused laptop is made again without the GPU.** The set-up, start,
  continue and rebuild steps report such a refusal as
  `DOCKER_CONTINUATION_GPU_UNAVAILABLE` (“The container engine could not give
  … the GPU, so it did not start. The office makes it again without the
  GPU.”). Nothing ran in that laptop, so the supervisor rebuilds it at once,
  outside the limit of two rebuilds per day and without counting against it,
  as for a laptop stopped from outside. Every laptop made in the next 15 minutes
  (doubling after each further refusal, up to 4 hours) is made without the GPU
  straight away: no CDI device, no driver folders, no GPU environment, and the
  label `reverie.boxed.gpu-withheld`.
- **Such a laptop counts as running.** Its employee's `sentence` reads “… is
  running, without the GPU: (reason). The office tries the GPU again at …”;
  there is no `needsHuman` and no repair step. Inside the laptop there is no
  `nvidia-smi` and no GPU device, which is how an agent with GPU work finds out.
- **The GPU is given back between turns.** Once a laptop with the GPU has
  started again, or, with no such evidence, once the wait above has passed, a
  laptop made without the GPU is rebuilt with it (`code: gpu-returned`): only
  when the office terminal shows the agent idle and silent for two minutes,
  never while the office cannot read the pane, never beside work the agent left
  running, and proved again by the rebuild itself immediately before the stop.
  Without the evidence, one laptop at a time across the office tries the GPU,
  and the others wait up to 30 minutes for its outcome; a refused try starts
  the doubled wait. These rebuilds count against the limit of two per day and
  against the office-wide limit of one rebuild an hour of a laptop an agent
  runs in, so a GPU that keeps failing cannot loop.
- **The model container is tried again.** In an office whose GPU is in its
  model container, the office container requests no GPU and always starts. A
  model container that the engine refuses, or that exits, is started again
  after 10 seconds, doubling up to 10 minutes, for as long as it fails; the
  Plans page shows the local model as unavailable with the reason and the next
  try, and the status bar shows the GPU as `off` with “the model container that
  holds the GPU is not running (…)”. See
  [the model container](container-gpu.md#the-model-container).
- **The office does not restart itself into a refused GPU.** While the last
  attempt to attach the GPU to a laptop was refused and no laptop with it has
  started since, and the office's own container requests a CDI device (or the
  office cannot read whether it does), the office does not end itself
  ([above](#the-office-restarting-itself)): Docker would refuse to start it
  again. `waitingFor` reads “the office to restart itself once the container
  engine attaches the GPU again (it was refused: …)”.

Inside the office container the model server, the model relay, GPU telemetry
and Tailscale are started again with backoff and never end the office
([container GPU runtime](container-gpu.md)). The status bar shows the GPU as
`off` with the reason, and the Plans page shows the local model as restarting
with its last exit. Every rebuild is in the audit log as `supervisor_rebuild_laptop`
like any other. All waits are counted from what this office process has seen;
an office restart starts them again, and treats the GPU as possibly back 15
minutes after it started.

An office not yet updated to the model container still requests the GPU
itself; Docker does not start it again while that GPU cannot be attached. Its
next ordinary update moves the GPU to the model container with no owner step
([the model container](container-gpu.md#the-model-container)). What still needs
the host after that: a host folder the office container mounts that is missing
when Docker starts it (a scratch disk mounted too late at boot); the Docker
service must wait for that disk.

### After a host restart

A host restart stops every laptop, every storage holder and the anchor of the
pool that all laptops share. Docker starts the office container again by itself
when it was created with the `unless-stopped` restart policy (the installer and
`reverie-start` do that, and a console update keeps the policy of the console
it replaces) and the Docker service is enabled at boot. From there the office
brings everyone back without the owner:

1. The laptop runtime finds every laptop stopped. Each finished laptop reads
   `DOCKER_CONTINUATION_STORAGE_UNCONFIRMED`, because its storage holder is not
   running, and nothing starts a holder again: a fresh laptop gets a new one.
   The supervisor classifies that, and a stopped laptop, as a laptop to rebuild.
2. No laptop is rebuilt yet. A rebuild retires the laptop record, and a fresh
   laptop cannot be set up while the pool's anchor is stopped. Every employee
   shows `waitingFor: the shared pool, which the office is recovering after a
   host restart`, and no attempt of anyone's ladder is spent. That holds on
   every path that leads to a rebuild: a laptop that has been starting for
   fifteen minutes, a code the office does not recognize after its thirty
   minutes, a lost terminal whose input is held and a parked start-up screen
   all meet the same wait once a read finds no laptop of the employee running.
   While the pool is known to be down, no set-up request is sent again and no
   fresh laptop is started either, and a held plan move is neither continued
   nor closed: when the pool is back the move is continued as often as any
   other, and closed after that if it is still held.
3. The supervisor recovers the pool. It looks at the pool once a minute while no
   employee who should be in the office has an attached terminal, and never
   while one has. The first look only reads. One minute after the pool was first
   seen stopped it makes the same two calls an owner would:
   `docker-pool/cold-preview`, then `docker-pool/cold-recover` with that
   preview's digest, through the service behind those routes. The service
   itself refuses while any laptop of the box runs, while an earlier pool
   writer is not accounted for, or when the anchor is not stopped; the
   supervisor decides none of that and never takes a failed read for a stopped
   pool. Any employee's laptop record can stand for the pool, those in the
   office first. When the preview is refused through one record, whatever the
   refusal, the next record is tried. Nobody is started or returned to the
   office by this step. The table below says what the step does in every
   state a host restart can leave.
4. Once the anchor runs, each employee is taken through the ordinary steps: the
   stored home is read (next section), the laptop is rebuilt, and the fresh
   laptop is started, which resumes the saved conversation. Two steps are
   started per thirty-second pass, in the office's start-up order (employees on
   a local model first, who wait for no sign-in).

The limit of two rebuilds per laptop per day does not apply to this rebuild and
is not used up by it. The limit is for a laptop whose earlier rebuilds did not
hold. A laptop that was stopped from outside did hold: the sign of it is that a
read finds no laptop of the employee running and the laptop's storage holder is
stopped as well. A holder runs nothing of the employee's and never stops with
its laptop, so a laptop that crashed, was killed for memory or was stopped by
hand leaves it running, and that rebuild is counted as before. Rebuilding a
laptop that is stopped discards nothing that runs. So three or more host
restarts in a day bring every employee back each time. `supervisor.last` of such a rebuild
carries `uncounted`. Everything else a rebuild
needs still holds for it: the layout, the pool, the stored home, the two
attempts of a round and `supervisorAutoRepair`.

What the pool step does, by what it finds. In every row the office looks again
one minute later, and `supervisor.pool` shows the finding (`pool`, `detail`),
the step it will take (`step`), when it looks again (`nextLookAt`), when it
takes the step (`stepAt`) and since when the pool has not been up
(`downSince`).

| What the office finds | What it does |
| --- | --- |
| The anchor runs and its observation is on record | nothing; `pool: up` |
| The anchor runs and only its observation record is missing | `reconcile-pool` after one minute |
| The anchor runs and its limits or their acknowledgement are missing | nothing cold; `pool: up`, and the limits check puts them back in place |
| The anchor is stopped, by any exit status, killed for memory, or left by a start that failed | `recover-pool` after one minute: preview, then recover |
| A recovery was issued and did not finish | `finish-pool-recovery`: the same attempt is finished as itself, through the employee it was issued for first |
| The anchor is stopped and a pool helper was created and never started, or ended (with any status) before the office recorded it | the helper is proved unable to write anything more (a configured image, its fixed configuration, never started or ended, twice the same) and the pool is recovered past it. Nothing is read from it and nobody starts it |
| The anchor is stopped and a pool helper still runs, or is of an image this office is not configured with | `pool: down`, `DOCKER_POOL_COLD_WRITER_UNCONFIRMED`; recovered once the helper has ended. One of an unknown image has to be removed by the owner |
| The anchor is stopped and a laptop on record no longer exists | the Engine is asked for exactly that ID; a laptop it positively reports absent runs nothing, and the pool is recovered. One that is there and cannot be read stops the step |
| The anchor is stopped and any container with this box's laptop label runs, is paused or is restarting, on record or not | `pool: down`, `DOCKER_POOL_COLD_WORKERS_RUNNING`; recovered once none does. The office never stops a laptop for this |
| The anchor is paused or restarting | `pool: down`, `DOCKER_POOL_COLD_ANCHOR_NOT_STOPPED`; recovered once the Engine reports it stopped |
| The Engine reports the anchor dead | `remove-dead-anchor` after one minute. A dead container is one the Engine failed to remove or stop; it can be neither started nor used, and no set-up can create an anchor under its name. The office removes it (see below); the next look then finds no pool to wait for (`pool: none`) and the next laptop set-up creates and starts a new anchor. When the Engine refuses the removal, `supervisor.pool.last.detail` and every waiting employee's `needsHuman` carry the Engine's own words, and the step is tried again after 1, 5, 15 and 60 minutes and then every hour |
| The anchor on record is gone, or another container is the anchor now | that record cannot stand for the pool and the next one is tried. When none can, `pool: none`: nothing is waited for and the next laptop set-up creates or starts the pool |
| Employees are approved with different pool limits | `pool: down`, `DOCKER_POOL_COLD_POLICY_CHANGED`. A policy carries no time of approval, so the office cannot tell the newer one and does not choose: the owner approves one for everyone |
| The pool cannot be read at all | `pool: unknown` with the code. Never recovered cold. Rebuilds, starts and re-sent set-ups wait for fifteen minutes, then go on as they would without the look |
| `supervisorAutoRepair` is off and the step would start the anchor | the step is not taken; `stepNeedsRepairSwitch`, and the report names the switch and the calls |

The removal of a dead anchor proves everything first and never uses force. The
laptop record it acts through names this very container as the pool's anchor,
under the pool limits every employee is approved with. It is the one anchor of
the box by census and has exactly the anchor's fixed configuration. The Engine
reports it dead, not running, with no process. No laptop of the box runs: none
on record, and no container with the box's laptop label that is running, paused
or restarting. Every pool helper is accounted for and can write nothing more.
No cold recovery is unfinished. The Engine port then reads the container's
name, image, labels and state once more and removes exactly that one, the same
way the removal of superseded helpers does
([leftovers](#remove-superseded-laptop-leftovers)); that cleanup itself never
touches the shared pool, so this is a removal of its own beside it. Nothing of
any employee, record or pool observation is changed. The step needs
`supervisorAutoRepair`; the owner's own call is
`POST /api/company/employees/:id/docker-pool/remove-dead-anchor` (verified
owner, empty body), which answers `removed` or `refused` with the Engine's
words. Each step is an audit entry `supervisor_remove_dead_anchor`.

While the pool is stopped every employee who waits for it shows
`waitingFor: the shared pool, …`. Once it has been stopped for fifteen minutes
without a break the same employees show a `needsHuman` that names the cause
with the refusal's own code, and the time of the next step. That is information
only: the office goes on looking every minute and brings everyone back by itself
once the cause is gone.

No employee sits out the rest of a round of repair steps because of a host
restart. A round whose steps are used normally starts again six hours after
its newest attempt. When the pool runs again after a look had found it stopped,
every employee starts a new round at once: what was tried before the host went
down, or against a stopped anchor that the office could not read yet, says
nothing about now. This happens at most once in ten minutes, the console says
`[supervisor] shared pool: running again; N employee(s) start a new round of
repair steps`, and the limit of rebuilds per day is kept. Besides that, no
attempt is spent in the first place while the pool is known to be stopped,
while it could not be read for up to fifteen minutes, or by a stored home that
could not be confirmed. A laptop set-up that meets the stopped anchor answers
`DOCKER_RESOURCE_ANCHOR_START_UNCONFIRMED`; the same request goes on once the
pool runs.

A recovery that fails is tried again one minute later, then after 5, 15 and 60
minutes, then every hour for as long as the pool is down. Nothing here
stops for good. A recovery that was issued and did not finish (the office
stopped, an Engine reply was lost, the helper failed) is finished as itself
before anything else: its anchor start is repeated only when every native fact
is still exactly what it was issued for, its helper is observed under its own
journal cursor and never created or started twice, and it ends either with the
published pool observation or, when it can write nothing more and confirmed
nothing, recorded as ended. Only a helper that cannot be proved to have ended
keeps it held, and that is read again at the same pace. A pool that runs and
only lacks its observation record gets that record (`docker-pool/reconcile`).

Each step is an audit entry (`supervisor_recover_pool`,
`supervisor_finish_pool_recovery`, `supervisor_reconcile_pool`, target `shared
pool`) and one console line `[supervisor] shared pool: …`. While the supervisor
is looking, `GET /api/company` shows `supervisor.pool` on each employee: `pool`
(`up`, `down`, `unknown`, or `none` when no laptop record names a pool yet),
the `step` it calls for, `attempts`, and `last` (the last step and how it
ended). Starting the stopped anchor needs `supervisorAutoRepair`; with it off
the supervisor only looks and the console line names the calls.

What this does not cover, stated plainly:

- A laptop whose set-up had not finished when the host went down has no
  finished record whose holder says so. Its rebuild is counted against the
  limit per day like any other.
- A pool that cannot be read (its status is refused for a reason other than a
  stopped anchor) is never recovered cold. The look is repeated every minute
  and `supervisor.pool.detail` carries the code. Rebuilds, starts and re-sent
  set-ups wait for it for fifteen minutes and then go on.
- A pool helper that ended with status 0 before the office recorded it does not
  stop the cold start, but the pool observation that follows is refused
  (`DOCKER_POOL_ORIGINAL_ACK_CHANGED`) until the operation that owns the helper
  has recorded how it ended. The anchor runs by then, so that operation can go
  on. This path is reasoned from the code and has no test of its own.
- When no laptop record, current or retired by a rebuild, names the pool, the
  stopped anchor cannot be recovered by anyone. That is an office that never
  finished a laptop, where the first set-up creates the pool.
- This is source and component coverage. A restart of a real host has not been
  qualified with it.

### The stored home of a stopped laptop

A rebuilt laptop is bound to the home path of the laptop it replaces. After a
host restart that path can hold something else: a disk that was not mounted, or
another filesystem at the same place. So before the supervisor rebuilds a
finished laptop that is stopped, it reads whether the HOME and Nix directories
at the recorded paths are still the ones the laptop's storage holder recorded
(device number, inode, owner and mode). It is the read a same-plan recovery
makes before it reserves a move, made by the pinned verifier, and it changes
nothing.

There are three kinds of answer, and the office never takes one for another.

| Answer | Finding | What the supervisor does |
| --- | --- | --- |
| Confirmed the same | The same directories on the same device number | rebuilds |
| Confirmed the same | The same directories, a new device number, and the filesystem is the one the office itself recorded for this employee earlier | rebuilds |
| Confirmed the same | The same directories, a new device number, the office holds no record of this employee's storage, `acceptStorageRenumbering` set | rebuilds, and records the filesystem for the next time |
| Confirmed not the same | The same directories, a new device number, no record, the grant off | never rebuilds on it; reads again every ten minutes; `needsHuman` names the setting and the approval route |
| Confirmed not the same | The same directories, a new device number, and the office's record names other directories | the same; the grant does not apply, because it is for the case without a record |
| Confirmed not the same | These directories are on record on another filesystem | never rebuilds on it, with or without the grant |
| Confirmed not the same | Another inode, owner or mode | never rebuilds on it; reads again every ten minutes |
| Confirmed not the same | The verifier refused the recorded directories, and the image cannot read what is mounted to say why (`changed`) | never rebuilds on it; `needsHuman` names the image |
| Could not tell | The helper did not answer in thirty seconds, twice in a row for each read; the configured image is not in the Engine; the holder container or its record of the directories is gone; the laptop container cannot be inspected | does not rebuild. Reads again after 1, 2 and 5 minutes and then every 10. After 30 minutes of the same cause without a break, `needsHuman` names that cause and the number of reads; the office goes on reading and rebuilds by itself once a read confirms the home |
| Nothing to check with | No recovery helper image is configured at all (`recoveryHelperImageId` absent) | rebuilds by the recorded path, as before this check existed |

A laptop container that no longer exists is an ordinary state: containers get
removed, and the rebuild is for exactly that. It has no mounts to read and its
holder's receipt is not asked. When the Engine positively reports that no
container of the recorded ID exists, the office takes the two paths from the
laptop record and the layout a rebuild would use anyway, has the recovery
helper read what is at them, and compares that with its own record of the
employee's storage:

| Answer | Finding for a laptop whose container is gone | What the supervisor does |
| --- | --- | --- |
| Confirmed the same | The office's record names exactly these directories (inode, owner, mode) on exactly this ext4 filesystem. The device number may have changed | rebuilds |
| Confirmed not the same | The record names another directory or another filesystem | never rebuilds on it, with or without the grant |
| Confirmed the same | No record of this employee, `acceptStorageRenumbering` set, and what is at the two paths is what the laptop record says the laptop ran with: the home and the Nix directory are real directories on one and the same ext4 filesystem, and the home belongs to the laptop's user and group | rebuilds, and records what it accepted in a file of its own, `docker-storage-identity-granted.jsonl` beside the company store, which proves nothing by itself (the office's own record, `docker-storage-identity.jsonl`, keeps only what running laptops showed, in the form an earlier office reads): a later read of the same directories is accepted again only while the grant is on, one of other directories is refused, and only a record made while the laptop runs replaces it |
| Confirmed not the same | No record, the grant set, and the home does not belong to the laptop's user and group (a missing disk leaves root's mount point there), or the two directories are on two filesystems, or either is an empty mount point | never rebuilds on it |
| Confirmed not the same | No record and the grant off | never rebuilds; `needsHuman` names the setting and the rebuild by hand |
| Confirmed not the same | Only an earlier acceptance under the grant, and the grant off now | never rebuilds; `needsHuman` says that the setting had accepted the home and is off now (`absent-grant-withdrawn`; `grant-withdrawn` for a laptop whose container is still there) |
| Confirmed not the same | The record file cannot be trusted | never rebuilds; the grant does not apply; `needsHuman` names the rebuild by hand |
| Could not tell | The helper gave no answer, the image is missing or was built before the read existed, the Engine still lists the container and cannot inspect it, or there is no layout for the employee | does not rebuild; reads again as above, and names the cause after 30 minutes |

Without a record the office has no evidence of what the directories were: a
laptop record keeps the path and not the inode. So the rule for that case is
the owner's standing grant, and with it the one check that is left, the owner of
the directory. With the grant off nothing is accepted.

A read that could not tell is never treated as a home that may be rebuilt on.
That holds for the rebuild step as well, which makes the read once more itself:
when it stops the step, nothing was tried and the attempt is given back, so a
round's two rebuilds are not used up by a helper that timed out.

What the office can check depends on the recovery helper image it is
configured with, and that image is pinned separately from the office build. At
office start the office probes the image once, writes one console line
`[supervisor] stored home check: …`, and shows the result on every employee as
`supervisor.storedHomeCheck`:

| `storedHomeCheck` | What the office does with it |
| --- | --- |
| `full` | everything in the table above |
| `compare-only` | the image was built before the read of what is mounted existed. An unchanged home is confirmed and rebuilt on. A changed one is refused by the verifier and never rebuilt on, but a new device number cannot be told from another directory, so neither the record nor the grant can accept it, and no record of a filesystem is made |
| `image-missing` | the configured image is not in the Engine. Nothing can be confirmed; no stopped laptop is rebuilt until it is loaded |
| `unknown` | the probe did not answer; the first read settles it |
| `none` | no image is configured; nothing is checked |

Device numbers of one filesystem can change across a restart. The office
proves that case itself: while a laptop runs, it records the kernel filesystem
ID of the ext4 filesystem the two directories are on, in
`docker-storage-identity.jsonl` beside the company store. Because the next
restart may come at any time, the records are made promptly: two laptops per
thirty-second pass from the first pass after an office start, those of
employees in the office first, so that every running laptop has its record
within a few minutes. The records of a pass are made one after the other,
never two helper containers at once; the pass waits five seconds for them and
goes on, and no further record is started until they have ended, so a slow
helper holds up neither the repair steps nor the limits check. Every finished laptop is recorded alike, whether a
set-up, a rebuild or a plan move made it, and wherever its employee is. A
laptop operation is recorded once and a new one (a rebuild, a plan move) again.
An attempt that recorded nothing is tried again after 1, 5, 15 and 60 minutes
and then every hour. The console shows `[supervisor] … record-home -> …` when
a home is recorded and when an attempt first records nothing. Recording needs
`supervisorEnabled` and a recovery helper image whose `storedHomeCheck` is
`full`.

The file is read with its damage told apart. A last line that was never
finished is what an interrupted write leaves: it is left out, every earlier
record stands, and the next record starts a clean file (the old one is kept as
`.previous`). A line in the middle that does not read cannot come from an
interrupted write, so nothing in that file is trusted: it is neither a record
nor the absence of one, it proves nothing, and the grant below does not apply
while it stands. The next record that is made sets the file aside as
`.damaged`, says so in the console and begins a new one. The ID is derived from the filesystem's own identifier and does not
change with the device number. A later renumbering is accepted when that ID and
both inodes match, and the verifier then confirms the renumbered reference with
the filesystem ID on both mounts, twice, exactly as it does for an owner's
approval. The record is only ever compared; it selects no path and authorizes
no write.

When the office holds no record of an employee's storage, the owner's standing
grant decides: `acceptStorageRenumbering` (`PUT /api/company/settings`, owner
only, absent means off). With it the office accepts a new device number while
both directories are otherwise unchanged on one ext4 filesystem. The grant is
for the case without a record only: a record that does not match what is
mounted is never overridden by it. It never accepts another directory, a
filesystem that is not ext4, or directories on two filesystems. The owner's approval for one laptop
(`POST /api/company/employees/:id/docker-storage/device-approval`) works as
before and takes precedence. The same rules serve a plan move that reads a
stopped laptop.

The policy asks for this read before it allows the rebuild (`stored-home`), the
driver makes it, and the rebuild step makes it once more itself, last, whatever
led to the rebuild. A stopped laptop that is reached by another rule (one the
office could not read for two hours is rebuilt as a laptop an agent may run in)
is therefore refused by the step on the same two findings.

Nothing here is a final stop: a finding that holds a rebuild is read again every
ten minutes, `needsHuman` says what was found and what settles it, and the
laptop is rebuilt by the supervisor as soon as the recorded directory is there
or the renumbering is accepted. What remains for the owner is a real change of
disk: mounting the right filesystem, or deciding that the directory that is
there now is the employee's home (rebuild by hand).

### Other work in a running laptop

A rebuild discards the laptop container, and with it everything that runs in
it. The office could see the agent and nothing else: a build that an employee
started with `nohup`, `setsid` or in a tmux session of their own was invisible
and would have been ended without a word. With every read of what runs in a
laptop, when that read finds the laptop running, the office now also reads
whether anything of the employee runs there besides the agent.

The read is made inside the laptop by the same fixed program the office passes
on every call, as the laptop's user, from `/proc`. A laptop runs these and
nothing else by itself:

- PID 1, the laptop's init (`reverie-worker-init`): an idle reaper that starts
  nothing;
- the tmux server of the laptop's own provider socket;
- the agent: the process of the provider session's pane and everything that
  descends from it;
- the image's model relay (`/bin/reverie-model-relay`), which is started with
  the agent in its pane;
- whatever a container engine exec started from outside: this read, the
  office's other reads, a terminal viewer's tmux client. Inside the laptop the
  first process of such a tree has parent 0, and nothing that runs in a laptop
  can make one, because a job that leaves its parent is given to PID 1.

Every other live process of the laptop's user is other work: a job that
outlived its shell, a tmux server of the employee's own with what runs in it,
another window or session on the provider's server. Zombies and processes of
other users are not counted, and only what is there in two looks a quarter of a
second apart, by PID and start time. Work that the agent itself started and
still holds is part of the agent's tree and is not reported here.

The fact is shown in two places:

- on the observation the policy decides with: `laptop.otherWork` (`true`,
  `false` or `'unknown'`) and `laptop.otherWorkDetail`;
- on each employee in `GET /api/company`: `supervisor.otherWork`, which is
  `{ otherWork, processes?, names?, cpu?, at }`. `processes` is how many,
  `names` the process names of up to five, `at` when it was read.

The policy treats `otherWork: true` exactly like work the pane shows its agent
left running: the laptop is not rebuilt between the agent's turns, nor for a
pane that cannot be read, until four hours after the office first saw the work
(the same clock, `backgroundSince`, and the same wait, `the work the agent
left running to finish`). The reading is shown to the policy on every pass
until a later read replaces it, for up to ten minutes, so those four hours
count from the first sighting and not from every read anew. A later read that
finds none, with a pane that shows none, ends the wait at once.

The read is made whenever a laptop of the employee runs, also when its agent
has exited or was never started: a job the agent started detached can outlive
it. Such a laptop used to be rebuilt at once. Now it is rebuilt at once only
when the read found nothing beside the agent. When it found work, or could not
say, the laptop is given the same four hours, with `waitingFor` “the work that
still runs in the laptop, beside an agent that has exited, to finish”, and is
rebuilt after that. A recorded laptop that the Engine lists as not running, or
not at all, holds nothing, and the read says `false`. Every reading names the laptop
operation it was made in, and one made in another laptop than the one on
record now, as before a rebuild, says nothing of that laptop.

`unknown` means the read could not be made or gave no answer: the supervisor
may not act for the employee, or the program refused. It is never reported as
`false`, and it is never taken for "nothing else runs": the policy treats it
like `true`. It starts the same four-hour wait and keeps it, and when the four
hours are up the laptop is rebuilt as for work that was seen, under the same
office-wide brake. A laptop whose read never answers is therefore rebuilt four
hours after the office first could not tell, never at once and never not at
all. Where the office cannot make the read at all, nothing is shown and the
read says nothing. The program refuses
in one case of its own: tmux cannot be asked on the laptop's own socket while
some tmux process of the laptop's user is alive. That may be the agent's own
server under a socket file that was cleared, and without tmux's word the
agent's processes cannot be told from other work.

`cpu` is `{ usedMs, overMs }`: the CPU time the whole laptop used between this
read and the one before it of the same laptop, from `usage_usec` in the
laptop's own `cpu.stat`. It says how busy the laptop has been, whoever was
busy, and is absent on a first read and where the laptop cannot read its
cgroup. The office's own limits check reads the pool's `cpu.stat` through a
helper container, which is one more container per read; the laptop reads its
own file in the read it already makes.

Nothing has to be rebuilt for this but the office: the in-laptop program is
part of the office and is passed on each call, so laptops that already run
answer it.

### The reverie command in a laptop

The `reverie` command an agent runs in its laptop is the worker client capsule
of the image the laptop was built from (`/opt/reverie-worker-client`, bound by
its manifest digest in the laptop record). A laptop that outlives an office
update used to keep that client, and its agent lacked every command the office
had gained since: an agent asked by an escalation to fix another employee's
laptop could not run `reverie agent escalation …`.

The office image carries the capsule its configuration names
(`clientManifestDigest`), the same one its new laptops are built with. The
office serves it to the laptops' agents, by their machine identity only:

| Route | What it answers |
| --- | --- |
| `GET /api/worker-client` | the office's client: its manifest digest, the bundled script's digest and size, the Node major version |
| `GET /api/worker-client/bundle` | the bundled script, the exact bytes the manifest lists |

Both are read once and checked file by file against the configured digest
(`apps/web/src/worker-client-office.ts`). A capsule that does not match is
not served (503), and is read again a minute later.

Before each agent or board command, the laptop's client asks the office which
client it runs (`apps/web/src/worker-client-follow.ts`). The same client runs as
before. A different one is fetched once, checked against the digest and size
the office named, kept in `/tmp/reverie-worker-client-<uid>` (mode 0700, the
agent user's, no link) and run in place of the laptop's script with the same
arguments, standard streams and the environment the capsule's native entry has
already reduced to the worker API context. Its exit status is the command's.
It runs as the same user with the same credential, so it can do nothing the
laptop's own client could not; every route keeps its own checks. What never
follows the office: the capsule's own roles (`worker-client …`,
`worker-callback …`, the native credential install and plan protocol), which
the office qualifies against the laptop's bound manifest; a run as root; a run
that is not the installed capsule script; and a run without the laptop's
worker credential. An office that does not answer (an older office has no such
route) leaves the laptop's own client to run; so does an office client that
cannot be fetched, checked or started, with one line on standard error that
says why.

Native Board writes from an installed laptop use its bound machine credential.
The Office accepts the redundant same-Office origin sent by older native Board
clients when the request has their native HTTP headers and passes the existing
machine, session and Board permission checks. Owner sessions still require
their same-origin check.

A command the client still lacks (the office could not hand its client over,
or the office is older) answers with the route form instead of a bare unknown
command: every `reverie agent` command calls one office route, and
`reverie agent api <METHOD> <route> [--data '<json>']` calls that route with
the laptop's own machine identity, to the office's own origin only
(`apps/web/src/cli-agent-api.ts`). It is refused outside a laptop, where it
would send a person's sign-in. The escalation brief names each step's route
and says the same, and `reverie agent capabilities` lists the commands the
client lacks with the same advice.

A laptop whose client is from before laptops followed the office cannot run
the office's client: only a rebuild onto the office's laptop image gives it one
that does. The office records the client digest of every office from this one
on in `worker-client-followers.json` of its laptop runtime directory; a laptop
whose bound digest is not there is rebuilt for its client by the supervisor
(`apps/web/src/worker-client-refresh.ts`, `#refreshClient` in
`employee-supervisor.ts`). It is upkeep, the gentlest rebuild the office makes:

- only while `supervisorAutoRepair` is on, and only for an employee who has
  been healthy for ten minutes (since the supervisor started, for one who has
  had no problem since);
- only between the agent's turns: the office terminal shows the agent idle and
  silent for two minutes, read again by the step immediately before the stop;
- only while the laptop is seen to run nothing else: no work left running after
  the turn and nothing of the employee's beside the agent, or a read that could
  not say. There is no grace after which such work is ended; the rebuild waits
  until there is none;
- one employee looked at in a supervisor pass, each at most every ten minutes,
  with a seat the repairs left over, under the limits of every rebuild of a
  laptop an agent runs in (two a day per laptop, one an hour across the office);
- that the client still cannot follow is read again immediately before the
  step and once more by the step itself (`client-behind`).

The home directory survives. A rebuild ends the live terminal and the agent
can resume a conversation only from a saved transcript. Each rebuild is recorded in the audit trail as
`supervisor_rebuild_laptop` with condition `healthy` and the proofs
`agent-between-turns` and `client-behind`; each look that waits writes one log
line with the reason. A lost or unreadable record of digests holds only the
running office's own, so the worst it does is rebuild a laptop that did not
need it, under all of these rules.

### A plan move that stopped part-way

A plan move that stops part-way is `recovery-required` and keeps its error. The
supervisor never keeps such a move for the owner. Every held move is continued
while that can help and is then closed, whatever stopped it and whatever its
record offers. No sentence about a held move asks for a person.

| What the move shows | What the office does | When |
| --- | --- | --- |
| Any error, and the record offers `continue-original` | Continues the original | 1, 3 and 8 minutes after the problem was first seen |
| Still held on the same error after that | Abandons the move | Once the running office has watched it held on that error for 15 minutes, and once more 5 minutes later if the first attempt was refused |
| An error the office does not recognize, or no error | The same: three continues, then abandon | The same |
| A decision screen in the new session | The same: three continues, then abandon | The same |
| The sign-in screen of the new session | The same: three continues, then abandon. Nothing waits for the plan to be signed in (below) | The same |
| An operation that only has to finish, or something every laptop shares (the pool's limits, the office's configuration) | Three continues, spread as probes: 1, 10 and 30 minutes after the problem was first seen | Abandons 3 minutes after the last probe, if that probe found the cause still there |
| Any error, while the office's own look finds the shared pool down (its anchor stopped or a recovery open, as after a host restart) | Waits and spends no continue | Not abandoned while the pool is down; once it is back, three continues and then the abandon, as above |
| Any error, while the employee is already bound to the move's new session and the office terminal there reads the agent working or idle, or reads nothing while the provider's health read says it runs (no start-up screen, nothing known dead) | Continues the original only while the agent is read idle, so the continue reads the new laptop again and types the handoff between turns, never in the middle of one. While a turn runs, or while the terminal reads nothing, it waits. An idle Claude composer counts as ready also when its footer shows a background shell in place of the `(shift+tab to cycle)` hint | Never abandoned: closing it would leave the employee in the laptop of a closed move, which a rebuild then discards. Three continues in a round, at idle moments; the next round six hours after the last one |
| No `continue-original` offered | No continue | Abandons after 15 minutes |
| More than one open move of one employee | Continues none; closes them oldest first, one at a time, until one is left, which is then continued like any other | 15 minutes after each one is first seen; each move has its own attempts |
| A held move from before the laptop runtime | Closes it (below). A laptop that needs a repair comes first | After the employee has been running normally for 15 minutes |
| A closed move that switched the employee to the session they are on and never typed its handoff | Types the handoff once, when the agent is idle at an empty composer (below) | Three attempts in a round, again every round; never closed |
| A step of the move is running | Nothing, while the step comes back. A step that does not is given up by the move service itself (below), and the move is then held like any other | After 10 minutes without a sign of life, or when its phase has lasted 15 or 45 minutes |

A move whose new laptop is already up can stop at one of its last reads: the
composer read before the handoff, when the agent there is already working (the
move is then held with "… is up and working on a turn; the move is finished at
its next idle composer"), or a read of the new laptop's processes
(`DOCKER_RESOURCE_PROBE_PROCESS_EXITED`), which an agent that compiles makes
fail by ending processes while they are read. Such a read is repeated up to
eight times within its thirty-second limit, with pauses of 25 ms doubling to
1.6 s between the repeats, so that the repeats fall at different moments of the
agent's work. If every repeat still loses a process, the move is held, and the
office continues it at the agent's next idle moment, when nothing compiles.

The thirty minutes cover the repair of the pool's limits and the other causes
the office does not see directly.
Only a continue can tell whether such a cause is gone, so the three continues
are probes and the last one is held back until the thirty minutes are over. A
move is abandoned for such a cause only after that last probe failed: never
because all its probes fell inside an outage that then ended. A second code of
the same outage is the same problem and does not start the thirty minutes
again. If the three continues of a round were already used on an earlier error
of the move, nothing is abandoned in that round; the next round, six hours
after its last attempt, continues the move first. A move that offers no
continue cannot be probed and is abandoned when the thirty minutes are over.

A host restart is not left to those thirty minutes, because there the office
sees the cause itself: while its own look finds the pool down, a move is
neither continued nor closed, however long the recovery takes
([after a host restart](#after-a-host-restart)). Nothing was tried for it with
a pool that works, and no laptop could be rebuilt or started in its place
either. No probe is spent against a pool that is known to be down; once it is
back the move's time starts again, and it is closed only after a continue made
with the pool back has come back (below). A move whose error is a
stopped storage holder (`DOCKER_CONTINUATION_STORAGE_UNCONFIRMED`) is a step of
the move itself: no other repair starts a holder again, so it is continued
three times and then closed after the usual fifteen minutes, and the laptop is
rebuilt.

A move that stopped at the sign-in screen of its new session is not waited
for, whatever the office reports about the plan. That screen is reached only
after the move has launched the agent in the candidate laptop, and the
candidate keeps the plan's sign-in in a folder of its own. Signing the plan in
at the office afterwards does not reach that folder; the office places no
sign-in there for a held move; and a sign-in typed into the candidate changes
the account material the move installed, which the move's own check then
refuses (`DOCKER_PLAN_ACCOUNT_AUTH_CHANGED`). A continue therefore finishes such
a move only when the candidate got past the screen by itself. The three
continues look for exactly that, and then the move is abandoned. From then on
the employee is an ordinary employee on that plan and the laptop's own sign-in
repair applies. If the plan is signed out everywhere, it is that repair which
waits for the plan to be signed in, by the owner or by another route. The move
does not.

While a move waits out those thirty minutes, `waitingUntil` gives the time at
which it is closed. A move that is still held after both steps were used,
because the service refused to close it, is not left there: like every path,
its round starts again six hours after its last attempt, with the three
continues first and then the abandon.

The three continues and the two abandons are counted for one move, not for the
employee. A second move of the same employee starts with all of its own,
whatever the first one used, and so does the move that is left when the older
of two open moves has been closed.

**What counts towards closing a move.** Every time in this section that ends
in a move being closed is measured from what the running office process has
itself seen: the unbroken time for which it has watched the move held, its own
continues included. Three things do not count.

- Time before the office started. A move that was held for hours under an
  earlier office process, or that an earlier version of the office kept for
  the owner, starts its fifteen (or thirty) minutes again at the new process's
  first look. It is never closed at that first look.
- Time in which the office saw the shared pool down. An outage is a problem
  of its own, so it does not use the time up, and the time starts again when
  the pool is back.
- Continues that an earlier office process made, or that were made before the
  pool came back. A move that offers a continue is closed only after the
  running process has continued it itself, with a pool that works, and that
  continue has come back. A continue that only found the move busy does not
  count.

A restart puts right some of what stops a move, because every terminal is
attached again and the laptop configuration is read afresh. Where the earlier
process had used all three continues, the new one is therefore given one of
them back, once in a round, and continues the move at its first look. An
office that restarts again in the same round gets nothing more, so repeated
restarts cannot continue a move for ever. It closes nothing either: it has no
continue of its own to judge by, so the move waits for the next round, six
hours after its last attempt, which continues it first. The same holds for a
move whose continues were all used before a pool outage. A continue repeats
no paid step, whoever asks for it.

Continuing uses `supervisorEnabled`; abandoning and closing use
`supervisorAutoRepair`. Each step is one audit entry
(`supervisor_continue_move`, `supervisor_abandon_move`) with the move, the
class of its error and the outcome. Asking twice is safe: a move that has ended
is answered with `already closed` and nothing is written.

**A step that never returns.** A move's step is a chain of short waits, each
with its own limit: a container engine command ends after thirty seconds, the
wait for the employee to yield after five minutes, a read of the new session's
composer after three. Between them the step passes a checkpoint. What has no
limit of its own is a wait on the office itself, such as an audit entry, a
company record or the launch. The move service therefore watches every step of
a laptop move. It gives a step up when no checkpoint was passed for ten
minutes, which is twenty times the longest wait that has a limit, or when its
phase has lasted longer than fifteen minutes (waiting for the employee,
checking the target, stopping the source) or forty-five (building and starting
the new laptop, checking it). Both are well above what the phase takes even if
every one of its waits ran to its limit.

A step that is given up is first told to stop. One that is waiting in a loop
ends there, and the move is held in the usual way. One that has not ended a
minute later is stuck in a wait that never returns, and the move is taken from
it: the move is held with what its journal last recorded, exactly as an office
restart would leave it, and its sentence says that the office stopped waiting
and that the step's outcome is not known. The stuck step can do nothing
afterwards, because every effect and every journal write of a step is behind a
checkpoint, and those now refuse. Nothing is repeated: a launch whose intent
is in the journal stays there, so the continue that follows only reads and
verifies. From there the move is an ordinary held move: three continues, then
the abandon. A move that had already completed stays completed; only the
retirement of its old terminal is reported as unconfirmed. The line
`[plans] move … The office stopped waiting …` is written, and the plan move
audit records the hold. This watch belongs to the move service and has no
switch, like the limits of the single waits. It covers laptop moves only.

**Paid steps.** A move launches the agent in the new laptop once, and records
that launch before it issues it. The office never repeats it and never starts
one. Continuing a move whose launch is on record only reads and verifies what
exists; the journal refuses to hand such a move to a new actor. Abandoning
takes no executor and no requester at all: it cannot issue, repeat or inspect a
launch, and it keeps the launch record exactly as it was.

**What abandoning changes.** It stops at most one container and then writes
the move's journal. The container is the candidate laptop the move created,
and it is stopped only when a read made at that moment shows that nothing runs
in it: no agent was launched there, the one that was has exited, or the laptop
answers that its image has no tmux. A held move accounts for its candidate in
the shared resource pool and a closed one does not. A candidate left running
would be a container in the pool that no record names, and the pool's own
check would then refuse every read and every limits step, for every employee
(`BOXED_RESOURCE_FOREIGN_CHILD`), until that one laptop was rebuilt. So the
candidate is stopped first, while the move still accounts for it. It is never
removed here, never stopped by force, and never the employee's recorded
laptop. A candidate in which an agent runs, or which cannot be read, is left
as it is. When the Engine does not confirm the stop, nothing is closed: the
move stays held and is abandoned again at the next look.

The move is then closed as `failed`; its sentence says that the office closed
it on the owner's standing rule and what it had stopped with; the employee is
no longer locked by it; the containers its journal named are recorded for the
laptop rebuild. Nothing is started or removed by the abandonment itself.

**Where the employee is afterwards** depends on how far the move had come. A
move switches the employee's record to the new plan and the new session
immediately before it launches the agent there.

- The move stopped before that. The employee is still on the plan and the
  session they came from. If the move had already stopped their laptop, the
  ordinary steps above take over: the stopped laptop is rebuilt and started,
  the home directory and the conversation saved in it are kept. That rebuild
  also removes what the move left behind: its candidate laptop, the holder of
  the stopped source and its helpers. A candidate that is still running holds
  no agent, because the move starts the container before it launches one; the
  supervisor's rebuild discards it once a read inside it, made immediately
  before, finds no agent. A candidate in which anything runs, or which cannot
  be read, is not discarded.
- The move stopped after that, which is always the case when it stopped at a
  sign-in or decision screen of the new session. The employee stays on the new
  plan and the new session. Abandoning does not put them back: only a plan move
  changes a plan, the office never starts one, and a session a move has
  replaced is never revived. From then on they are an ordinary employee on
  that plan, and the repairs that the held move stood in front of apply to
  them: putting the plan's sign-in back, the start-up screens, the rebuild. The
  handoff the move had not typed yet stays owed and the office types it
  (below). The stopped laptop of the old plan is removed by the next rebuild,
  as after a move that finished.

**The handoff is never dropped.** The handoff is the text a move types into
the new session so that the agent there carries on from where the old one
was. A move types it last, after it has switched the employee to the new
session and launched the agent. A move that is closed between those two
points would leave the employee on a session that was never told anything,
and the laptop would read as running normally. So the handoff of such a move
stays owed, whoever closed the move (the supervisor, the owner's
`POST /api/plans/moves/:id/abandon`, or a rebuild that closed it):

- The employee is not reported as running normally. While nothing else is
  wrong, their `condition` is `move-held-retryable` with the code
  `move-handoff-owed` and a sentence that says the handoff has not been typed.
  While the laptop needs a repair, that repair comes first and its sentence
  says that the handoff is owed as well. What a closed move owes owns no
  laptop: every repair runs as it would without the record, including the
  sign-in, the restart of an agent parked on a start-up screen and the
  rebuild, and the employee counts like any other when the office judges
  whether it reads its laptops. A rebuild keeps the employee's session, so
  the handoff stays owed to the rebuilt laptop and is typed there once its
  agent is idle at an empty composer.
- The office types exactly the move's text, once, into that same session, when
  the agent is next idle at an empty composer: the conditions under which the
  move itself types it, through the same guarded writer. It is the
  `continue-move` step, three attempts in a round and again every round, and
  it is never given up. An attempt that finds the agent working or the
  composer in use types nothing and is not counted.
- Exactly once is kept the way a move keeps it. `issued` is written to
  `plan-move-handoffs.json` in the office data directory before the first key,
  `delivered` once the terminal confirmed the prompt. From then on the
  employee is reported as running normally.
- A handoff that was issued and not confirmed is never typed again, and
  neither is one the move itself had begun to type. Its outcome is not known.
  The employee's sentence goes on saying so for as long as they are on that
  session: this is the one state the office cannot settle, and reading the
  conversation tells whether the handoff is in it. It holds up nothing else:
  the laptop is repaired as any other.
- Nothing is owed for a move that was closed before the office first kept that
  file, for a session the employee has left since, or for a move that had not
  yet switched the employee. A file that cannot be read means nothing is
  typed.

What the new session knows without the handoff depends on the provider. A
move between two plans of the same provider carries the old conversation
over: it installs the conversation into the new plan's folder and the new
session resumes it by its identifier, so a rebuilt laptop on the new plan
resumes that same conversation as long as its transcript is in the home
directory. A move to another provider starts an empty conversation, and the
handoff is all the new agent is told. In both cases the old conversation
stays on disk in the home directory; closing a move deletes nothing.

**A held move from before the laptop runtime** has no laptop journal. It gates
no laptop, but it keeps its employee locked against every later plan move. The
supervisor closes it and keeps the employee where they work now. Because it
gates no laptop, it never stands in front of one: while the employee's laptop
needs any repair, that repair runs on its own steps and times as if the record
were not there, and the record is looked at only once the employee is running
normally. Its fifteen minutes are counted from then. When the
employee already works on the session that move was creating and its source
cleanup is durably recorded, it uses the owner's own adoption
(`adopt-existing`, see [plan move recovery](plan-move-recovery.md)). Otherwise,
or when the adoption's checks refuse, it closes the record as `failed` with the
reason. Both change the journal only. This is done only for an employee who
works in a laptop, and only with `supervisorAutoRepair` on; with it off such a
record is not shown, as before. A record of a resource transaction keeps its
own recovery and is not touched or shown. A closing step that was refused is not tried
again for six hours, and in that time the record does not stand in front of
the laptop's own repair.

#### Reading the stopped laptop's conversation

A move to a plan of the same provider carries the agent's conversation over.
After the move has stopped the source laptop, a read-only holder reads it. The
office finds the provider folder from the laptop's own `CLAUDE_CONFIG_DIR` (or
`CODEX_HOME`) and mounts:

- A folder inside the employee's home is read through the home at its own path.
  That covers `~/.claude`, the generation folder an earlier move left, and a
  sign-in seat (`~/.reverie/seat-auth/<plan>`, which the laptop sees under
  `/instances/default/console/accounts/<plan>`).
- Where that folder's history is the link an earlier plan move installed (a
  laptop rebuilt after a move), the folder the link names is read instead. The
  link is followed once, and only into the same home.
- Only a folder outside the home is read as an office account folder.

The read refuses a history directory that other users may write. A laptop
that ran with umask 0 leaves its history directories like that (mode 0777).
So, before the read, and only while the source is stopped and no target work
exists, the office runs one fixed helper of the target worker image as the
laptop user. It has no network and no capabilities, and only the home is
writable to it. It removes the group and other write bits from the directories
below that one history folder. It changes no file, no owner and no link, nothing
on the way to the folder, and not the home. Running it again changes nothing,
so a continue simply runs it again. It refuses a home that is not private, and
a provider folder or a folder on the way to it that others may write.

Every refusal of the holder and of its read names the check that failed: the
move's error is a code such as `DOCKER_PLAN_SOURCE_READ_CUSTODY` (a history
directory others may write), `DOCKER_PLAN_SOURCE_READ_HISTORY_LINK` (the history
is a link that does not name a history in this home),
`DOCKER_PLAN_SOURCE_READ_ROOT_IDENTITY` (the folder
is not the one selected) or `DOCKER_PLAN_SOURCE_READ_FS_ENOENT` (the folder is
missing), and a refusal of the narrowing helper is `DOCKER_PLAN_HISTORY_NARROW_<reason>`.

A forced move is not held because the old conversation cannot be found or read.
It goes through and the agent starts a fresh conversation on the new plan, with
the move's handoff, the same home, workspace and memory. The old history stays
where it is. The office log names the check that failed. A move that was not
forced is held, and so is any move whose stopped source or home is not proven.

### Provider start-up screens

An agent CLI can show screens before its composer: a theme chooser, security
notes, a workspace-trust question, a permissions warning, a question about an
API key, a sign-in screen. No employee is left on one of them for the owner.

- **Screens with one answer** are answered by the office terminal itself while
  the agent starts: the theme chooser, the security notes, the workspace-trust
  question and the Bypass Permissions warning. One key is sent per read of the
  screen, Enter only once the selection mark is on the accepted option, at
  most six keys per screen.
- **A decision has a standing answer**, the one that spends no money, buys or
  enables no usage credits and widens no access. Claude's "Do you want to use
  this API key?" is answered "No (recommended)": a key found in the
  environment would be billed for every request. It is answered under the same
  key rules. No setting exists for it, because the other answer is not safe.
- **A conversation from another Claude account is copied and continued.**
  After a plan move between two Claude accounts, resuming the conversation
  shows "This session belongs to another account" (Exit Claude Code
  selected) and then "Copy this session to …?" (Go Back selected). Choosing
  the move to that account is the owner's consent to continue there, so the
  office answers Down, Down, Enter on "Copy to … and continue", then Up, Enter
  on "Continue", under the same key rules. Exit and Go Back are never chosen.
  The company setting `crossAccountResume`, or `crossAccountResumeByEmployee`
  for one employee (which wins), set to `ask` is an explicit opt-out: the
  office then types nothing, and the supervisor reports the question
  (`owner-decision-screen`), which another agent is asked about after five
  minutes ([below](#when-the-fixed-rules-are-not-enough-another-agent-is-asked)).
- **A sign-in screen is never typed into.** The office never types a
  credential, a code or a password, and never presses a key on a screen it has
  not positively identified. What it does instead is below.

The supervisor reads each attached employee's screen once a minute, and on
every pass while it shows a start-up screen. Three conditions cover them:

- `waiting-first-run-screen`: the office terminal is still answering the
  screen. Nothing else is done.
- `needs-sign-in`: the agent shows the provider's sign-in screen. The
  office first asks the plan sign-in reconciler to read every copy of that
  plan's sign-in now and to put a usable one into the laptop
  (`replace-sign-in`; it discards nothing, so it also runs with
  `supervisorAutoRepair` off). A client reads its sign-in when it starts, so
  once the laptop holds a usable sign-in and the screen is still there, the
  placement is not repeated and the agent is started again. The same holds
  when the laptop has no sign-in folder of the plan (a seat folder for another
  plan, a provider whose sign-in the reconciler does not carry): only a new
  laptop gets one, and a rebuild places the office's copy in it.
- `stuck-first-run-screen`: a first-run screen the office terminal could not
  answer (its six keys were spent, the layout is one it cannot read), or a
  start-up screen it does not know at all. The agent is started again.
  One screen that no row of the table answers is named all the same: Claude's
  usage-limit menu ("What do you want to do? … Stop and wait for limit to
  reset"), which takes the place of the composer when a launch resumes a
  conversation on a plan at its limit. The office never answers it, because
  one of its options buys usage credits. The employee's report says so, with
  the reset the menu states (code `usage-limit-screen`), and the agent is not
  started again before that reset: a fresh laptop would show the same menu.
  The plan fallback reads the same limit off that screen and moves the
  employee to a plan with room meanwhile
  ([an employee whose plan reached its usage limit](#an-employee-whose-plan-reached-its-usage-limit)).
  After the reset the agent is started again as for any parked screen.

Starting the agent again is a relaunch inside the laptop where an office has
that step, and otherwise a rebuild of the laptop, which keeps the home
directory and continues the saved conversation. Under the boxed laptop runtime
the launch of an agent is made once per laptop and is never repeated, so here
it is the rebuild: three minutes after the screen was first seen, at most
twice per episode and twice per day, under `supervisorAutoRepair`.

An agent on a start-up screen has not reached its composer, so it is in no
turn and a rebuild discards no conversation. That is not taken from the
screen's name. The rebuild runs under the rule of every laptop an agent may run
in (above), with one more demand of its own, the first of these:

- The office knows the screen by more than its words. Either the frame shows
  the screen's own live widget (the selection mark on one of that screen's
  options, or its prompt as the last thing on the screen), or the office
  launched that pane itself and has not seen its composer since, and the frame
  shows no composer now. A conversation that quotes a screen shows the same
  words, so a screen known only by its words is never acted on: it is not even
  reported as a start-up screen.
- The office terminal shows the pane idle and silent for two minutes. A pane
  that still changes is waited for. Work the pane says was left running is
  given thirty minutes from the first sight of the screen.
- The screen and the idle pane are read again from the pane immediately before
  the step is issued, and once more by the step itself before the rebuild is
  requested. The running laptop is discarded only when it is the one recorded
  laptop of that employee.
- No plan move is open for the employee. A move keeps its own recovery. Once a
  held move is abandoned, an employee it left at a sign-in screen is an
  ordinary employee at that screen, and these steps apply.

When every step has been tried and the screen is still there, the office does
not stop: like every path, its round starts again six hours after its last
attempt, and `waitingFor` says when. The limit of two rebuilds per day only
spaces the rebuilds of a parked agent out: once it is spent, the next rebuild
may run three hours after the last one (`parkedRebuildAfterMs`), or when the
day's limit lifts if that is sooner. That is at most about five rebuilds a day,
each under every proof above and the office-wide limit of one rebuild an hour
of a laptop an agent may run in. After two hours on the same screen the office
also asks another agent to look into it
([below](#when-the-fixed-rules-are-not-enough-another-agent-is-asked)); that
agent is told that a screen a fresh laptop shows again is tied to the plan's
account, and that a move to another plan with room is what helps.
A screen the office is still answering itself is never treated as a laptop that
has been starting for too long: the answering ends within five minutes, and the
screen is then gone or the agent is started again.
A screen the office does not answer is written to the office log once per
launch as its shape: its last sixteen rows with links, addresses, paths, keys
and every long run of letters and digits removed, so that a table row can be
written for it (`[Session] … is parked at …`).

**A plan that is signed in nowhere** is the one thing the office cannot repair:
only the account holder can sign a plan in, on the Plans page. Everything
short of that is done:

- It rarely arises. Each copy of a Claude plan sign-in (the office's and every
  laptop's) is renewed by its own client, and the reconciler carries a renewed
  copy to every other holder within a minute, in both directions (seconds
  around the moment a shared sign-in is renewed). A copy the provider refused
  is never placed again. A rebuild places the office's current copy in the new
  laptop.
- It is known early. When two reads in a row found every holder of a plan
  without a usable sign-in, one line is posted in the office room: the plan,
  the employees who run on it, and that only the account holder can sign it
  in. An agent that is running goes on until its next request. One more line
  follows when a sign-in is held again. The notice state is kept in memory, so
  an office restart repeats the line once for a plan that is still signed out.
- The employee is not rebuilt for it: a new laptop would stop at the same
  screen. The card reads "Needs a sign-in" and `needsHuman` says so. As soon
  as the plan is signed in, the reconciler puts the sign-in into every laptop
  and the supervisor starts the parked agents again, with nothing else to do.
- An office that is merely signed out itself is not that case: while the
  laptop still holds a sign-in that works, the agent is started again with it.

The office does not renew a sign-in itself. Under the owner's standing grant
it moves an employee whose plan cannot be used to another plan, and back once
their own plan can be used again; see
[an employee whose own plan cannot be used](#an-employee-whose-own-plan-cannot-be-used).

Current gaps: the reconciler carries Claude plan sign-ins only. A Codex laptop
at its sign-in screen is repaired by the rebuild, which places the office's
copy of `auth.json`, but its copies are not kept in step between rebuilds.
The office holds a sign-in's refresh token inside its copy and never uses it:
renewal is done by a provider client (a laptop's agent at its next request),
not by the office. The per-model
limit fallback (`modelLimitFallback`) changes the model within the same plan
and does not help a plan that is signed out. After an office restart the
office has no launch of its own for the panes it attaches to. A pane that the
process before it had proved parked on a start-up screen keeps that proof: the
supervisor's saved history names the screen, and the new process hands it to
the terminal once it is attached (`Session.carryParkedLaunch`), unless it sees
the composer there first. A pane it has no such record of, with a screen it
can only know by its words, is recognised again at that laptop's next launch;
a sign-in screen is recognised at once, by its widget. The reconciler leaves the laptop of an
employee with an open plan move alone: the move installed the account material
it reserved in a folder of its own and verifies exactly that material, so a
sign-in is not placed for a move that waits at a sign-in screen. A start-up screen that no table row
names is recognised only for a CLI that declares both its composer mark and its
composer glyph (Claude Code, Codex, OpenCode), because for any other the office
cannot show that a pane is without a composer.

### An employee whose own plan cannot be used

A plan can stop serving an employee in two ways that the office cannot repair
itself. The office then moves the employee to another plan through the
ordinary plan move, under the owner's standing grant, and back to their own
plan once it can be used again (`plan-fallback.ts`). Signing a plan in stays
the owner's: the office never signs in, never types at a sign-in screen and
never automates a provider login.

**What counts as unusable.** Read once a minute for every employee in the
office who works in a laptop on a plan:

- *Signed in nowhere.* For a Claude plan this is the sign-in reconciler's own
  verdict above (two reads in a row of every holder, none usable), and only
  from a read less than three minutes old. For a Codex plan, the Plans page's
  provider read says signed out on reads five minutes apart.
- *Refused by the provider* although signed in: the newest turn on the
  employee's own screen failed at once (no tool call, no answer), and the
  provider's own error row of that turn (the `⎿` row) reports an account
  disabled or suspended, a subscription that is not active, a demand for
  credit, or a 403 refusal of the account. This must hold on every look for
  ten minutes while the agent is not in a turn, and on at least two separate
  turns, before the plan is marked refused. What an agent writes in an answer
  or a tool's output is never read for this, so an agent that quotes a 403 or
  writes "the account is disabled" marks nothing. Only a CLI whose turns the
  office can tell apart on screen (Claude Code today) can show a refusal; any
  other plan is unusable only when signed out. A refused or revoked copy of a
  sign-in (401, "Please run /login", a refresh token already used) is not
  this: the reconciler replaces that copy, and with no working copy anywhere
  the plan is signed in nowhere. A refusal on one screen does not count while
  another agent on the same plan is in a turn. A plan marked refused moves
  only an employee whose own screen shows the refusal at that moment; a
  colleague on the same plan whose screen is clear stays where they are.
- *Never a usage limit.* A screen that shows any limit (five-hour, weekly,
  per-model, rate limited, out of extra usage, "try again in") reads as a
  limit whatever else it shows, never as a refusal. A per-model limit is the
  model fallback's (`modelLimitFallback`); a plan at its account-wide limit is
  [the next section's](#an-employee-whose-plan-reached-its-usage-limit).

**The grant.** Company setting `supervisorPlanFallback` (absent means on),
together with `supervisorEnabled` and `supervisorAutoRepair`. It is checked
by the supervisor's plan fallback requester (`captureDockerPlanMoveFallbackRequester`
in `docker-plan-move-requester.ts`) at capture and at every later check of the
move, where the owner's sign-in stands for his own forced move. That requester
admits only a forced move of the exact current employee, session, generation
and binding, of an employee in the office, never one that brings an employee
back into the office, and it can never settle a restored source. Everything
else is the owner's forced move unchanged: `PlanMoves.begin`, the journal, the
reservation, the once-only provider launch and its paid-dispatch fences. A
move lands on a subscription the owner already pays for, with room left on it,
so it spends no money; the rule below never picks a plan billed per use or one
on which extra (paid) usage was seen.

**The target**, by one fixed rule (`chooseFallbackTarget`):

1. Another plan of the same provider; the conversation continues there.
2. Otherwise a plan of another provider the office can start an agent on. The
   agent starts a new, empty conversation on that provider; its home directory
   and files are kept, and the handoff tells it so and to read its own notes,
   the office room and its assigned work.

A plan qualifies only when the Plans page reads it signed in, with a usage
reading that is not stale showing the five-hour window under 80 % and the week
under 90 %, not billed per use, without extra usage seen on it in the last
seven days, not unusable itself, not at its usage limit, and not a plan a move
of this employee failed to reach in the last six hours. Among those, the one
with the fewest employees (counting a move on its way there), then the one with
more room. When none qualifies, nobody is moved; the employee waits and the
office keeps looking.

*A five-hour window that is not open* is empty, not unread: a reading that is
not stale and gives the week but no five-hour window counts the five-hour
window as 0 %. Claude's usage read names that window only once a request has
opened one, and Codex's names only the windows a plan has, so before this a
plan nobody had used for five hours (live: one with 90 % of its week left)
was passed over as "no recent usage reading". Every plan is read every five
minutes (the account plan-usage refresh, and Codex's `account/rateLimits/read`
poll), whether anyone works on it or not.

*A plan with no reading at all* (its sign-in cannot read usage, or the last
reading is older than thirty minutes) is the last resort, not out of every
choice: for an employee who cannot work where they are (their plan cannot be
used, or is at its limit), when no plan with a reading qualifies, the same
rule runs once more admitting it, with every other condition kept (signed in,
never billed per use, no extra usage seen, no recent failed move there). The
risk is that it is itself at its limit; then the employee is no worse off, the
next look finds the limit on their screen, and they are moved again within the
hour. An appointed caller's own choice still needs a plan with a reading, and a
move ahead of a limit never goes to one.

**When a move is requested.** One at a time, office-wide, counting a move
until the move service has closed it (a held move counts until the
supervisor's move ladder has continued or closed it). Never for an employee
who is out of the office, who has a plan move open, or beside a laptop
operation or a supervisor step. Only between turns: the office terminal shows
the pane idle and silent for two minutes (the supervisor's `paneQuiet`), or
the agent parked on its sign-in screen; work left running in the background
is given thirty minutes; a pane the office cannot read is waited for. The
turn is read again immediately before the move is asked for, and once more
immediately before the move stops the old laptop, when the move is first run
and whenever it is continued (`PlanFallback.sourceStopFence`, read by the move
as `beforeSourceStop`). When a turn has started since, or the pane is no
longer idle and silent, the move is held there with nothing stopped; the
supervisor's move ladder continues it later, and it is read again then. This
applies to every move the plan fallback requested, for itself or for an
escalation agent; the owner's own forced move is not read. The move is a
forced move because the agent of an unusable plan cannot approve its own
switch; the office composes its handoff. At most one move per employee per
hour, whoever asked for it (the plan fallback itself or an escalation
agent); a request the move service refused is asked again after ten minutes.

**Back to their own plan.** The office records the employee's own plan before
it asks for the first move (`plan-fallback.json`, kept across restarts with
the move in flight). Their own plan is taken as usable again when an agent on
it is in a turn, or the reconciler finds a usable sign-in of it (for a plan
that was signed out), or the owner signed it in on the Plans page after it was
last found unusable (a sign-in started there that ended signed in, which the
Rust Office records in `plan-sign-ins.json`). A token refresh, or a copy of the sign-in
the office placed, rewrites the credential file but is no sign-in and clears
nothing. Without any of those it is tried
again after a day, doubled each time it turned out unusable again within a day
of being taken as usable, up to eight days. The move back is the same request
with the same checks, and the plan must qualify by the target rule. An
employee the owner moved himself in between, to any plan, is left where he
put them and the record is dropped.

**What the owner is told.** One line in the office room per unusable plan:
which plan needs his sign-in and why, who is affected, whom the office moved
or is moving where, who waits and why. It is said again at most once a day
while it lasts, and the record of when survives a restart. One line for each
completed move away or back. The employee's card (`GET /api/company`, field
`planFallback`) says `waiting`, `moving`, `moved` or `moving-back`, the
sentence, and `needsOwner` naming the plan to sign in. `GET /api/plans/fallback`
(the signed-in owner) lists each plan as the rule reads it: provider, signed
in, the two windows and their resets, the week's rate, billed per use,
employees on it and why the rule would not choose it, with `limit` for a plan at
its usage limit and `forecast` (and `spread`) as described in the next two
sections.

Every request, arrival, failure and forgotten record is an admin audit entry
(`plan-fallback-move`, `plan-fallback-move-back`, `plan-fallback-moved`,
`plan-fallback-move-failed`, `plan-fallback-forget`), and the move itself
keeps its journal and audit as every move does.

A caller that chooses a target itself, such as an appointed agent, asks
through the same `PlanFallback.requestPlanMove(input, actor)` with its own
actor and executor; it gets every check above, the target rule included, and
counts toward the one move in flight.

What remains the owner's: signing a plan in. If no plan qualifies, the
employee waits until he signs one in, and the notice names it.

### An employee whose plan reached its usage limit

A plan at its account-wide usage limit (five-hour or weekly) leaves everyone
on it with nothing to do until the reset, which for a weekly limit can be
days away. Auto-resume waits for the reset; the office does not. Under the
owner's standing grant it moves each employee on such a plan, between turns,
to a plan with room, and back to their own plan once it has room again
(`plan-fallback.ts`, rules in `plan-limit-policy.ts`).

**What counts as at its limit.** Read on every look (once a minute):

- *By the plan's reading*: a reading that is not stale shows the five-hour or
  the weekly window at 100 %.
- *By an employee's own screen*: the bottom rows of an agent that is not in a
  turn show an account-wide limit notice with a reset time that parses and is
  still ahead ("You've hit your weekly limit · resets Dec 2, 9am (UTC)",
  "5-hour limit reached ∙ resets 8pm", "Limit reached · resets 1pm"). A notice
  that names a model ("You've hit your Fable limit", "Opus weekly limit
  reached") is the model fallback's and is not read here; a rate limit, an
  overloaded provider or "try again in" passes in minutes and is not read
  either. A screen limit counts for ten minutes after the last look that saw
  it, and only while the plan's own fresh reading does not show room in both
  windows (under 80 % and 90 %).

Only a limit whose reset is more than thirty minutes away counts (or one whose
reset nothing states): a nearer reset is waited for, as before.

**The move.** The same request as every move of the plan fallback, with every
check above: one move in flight office-wide, one move per employee an hour,
never beside a laptop operation or a supervisor step, never for an employee out
of the office, and only between turns (idle and silent for two minutes, work
left running given thirty minutes, read again immediately before the move and
before the old laptop stops). The target is the fixed rule's, the last resort
included, never a plan at its limit itself (by its reading or by a screen). The
employee's own plan is recorded first, so a restart keeps the way back.
Nothing is typed into Claude's limit menu or its auto-continue footer: the move
stops the old laptop and the conversation continues on the new plan, so the
menu needs no answer, and the office can never choose "Switch to usage
credits". The handoff tells the agent which limit was reached and that its
conversation continues (or, on another provider, starts anew).

**Back.** Once their own plan reads room again (the fixed rule's room, and not
at its limit), the employee is moved back with the same checks; one line in the
office room says so.

**What the owner and the office are told.** One line per limit in the office
room and to every agent that coordinates one of the owner's open rooms (between
their turns): which plan, which limit and when it resets, who is on it, and
what the office does. It is keyed by the limit's reset time, so an office
restart does not repeat it; it is said again at most once a day while the limit
lasts. Each completed move adds one line. The employee's card says `waiting`,
`moving` or `moved` with the sentence; `GET /api/plans/fallback` shows the plan
with `limit` (`window`, `resetAt`, `source`).

**When no move can be made.** Two cases, told apart by why the fixed rule found
no target:

- *Only the owner can add room*: every other plan is at or near its limit,
  signed out, unusable, billed per use or showing extra usage. The line says so
  once, with the soonest reset of any plan at its limit, and the card carries
  `needsOwner` ("Sign in another plan, or add one"). Nobody is escalated, since
  no agent could do more; the employee carries on by themselves after a reset,
  and the office keeps looking every minute meanwhile.
- *Otherwise* (a move there failed in the last six hours, the office's own
  requests were refused three times in a row, or the employee has been on the
  plan at its limit for two hours without a move): the escalations read the
  employee as stuck (condition `unknown`, code `PLAN_LIMIT_NO_MOVE`, with a
  `needsHuman` sentence) and, after their usual five minutes, ask an agent,
  which may choose and request a move through the escalation as for any other
  problem. While the office is moving or waiting to move them, the escalations
  read the employee as `move-in-progress`: they are not escalated and are not
  asked to help another employee meanwhile.

**The grant.** Company setting `supervisorPlanLimitMove` (absent means on),
together with `supervisorPlanFallback`, `supervisorEnabled` and
`supervisorAutoRepair`. It is checked when the move is requested and, through
the same plan fallback requester, at every later check of the move. With it off
the office moves nobody off a plan at its limit, says so once, and asks nobody.

Audit entries: `plan-fallback-limit-move`, then `plan-fallback-moved` or
`plan-fallback-move-failed`, and `plan-fallback-move-back` for the way back.

### Ahead of a plan's limit

The office also acts before a plan runs out (`plan-forecast.ts`). On every look
it projects both windows of every plan someone works on to their resets at the
current rate:

- the week at the Plans page's burn rate: the slope of the last six hours of
  usage samples within the same week, from at least an hour of them, else the
  average since the week began (once six hours of it have passed);
- the five-hour window at the points it used since it opened (five hours before
  its stated reset), once it has been open thirty minutes.

A plan with no rate or no reset is not forecast, so nothing is moved on a
guess. A window is *short* when at that rate it reaches 100 % more than thirty
minutes before its reset. For a short plan that is not at its limit and not
unusable, the office works out how many of its employees must leave, each with
an even share of the plan's rate (the reading cannot tell which employee used
what), for the rest to last to the reset, counting those it moved off within
the last six hours (the rate still counts them). It moves that many, one per
look and one move in flight office-wide, under every check of the plan
fallback above, between turns:

- only to a plan of the same provider, so the conversation continues;
- only to a plan that keeps room with them: at its own rate plus their share
  (times every employee the office moved there within six hours, for any
  reason, whose use its rate does not show yet), the week stays under 90 % and the five-hour window under 80 %
  until their resets. A share is in points of the plan it leaves; plans of one
  provider and tier are alike, and the margin covers a target somewhat smaller
  than the plan it leaves;
- least disruption first: an employee who coordinates no room before one who
  does, then the one idle longest;
- never an employee someone else (the owner, or an appointed agent) moved onto
  that plan within the last week: that choice stands. At the limit itself
  (above) they are moved all the same, since they could not work there.

After the moves the plan's rate is let settle for six hours. An employee moved
ahead of a limit goes back to their own plan after those six hours, once it
keeps room with their share of the rate of the plan they are on.

One line goes to the office room and to the coordinating agents before the plan
runs out, once per reset and again at most once a day: when it is on course to
reach which limit, how long before its reset, how many are on it, how fast it
is used, and whether the office moves some of them, finds no plan of the same
provider with room (it looks again, and moves them at the limit), or the grant
is off. `GET /api/plans/fallback` shows each plan's `forecast` (`weekly` and
`fiveHour`: `used`, `perHour`, `projected`, `runsOutAt`, `resetAt`; `short`
when one runs out early) and, for a short plan, `spread` (`need`, `moved`).

The grant is company setting `supervisorPlanRebalance` (absent means on),
together with `supervisorPlanFallback`, `supervisorEnabled` and
`supervisorAutoRepair`. Audit entries: `plan-fallback-rebalance-move`, then
`plan-fallback-moved` or `plan-fallback-move-failed`.

What stays the owner's in all three sections: signing a plan in, and adding or
buying one. No automatic move spends money: every target is a subscription the
owner already has, with room, never billed per use and with no extra usage seen.

## Employee models and usage limits

The office keeps each Claude employee on the model recorded for them and, when
the company's fallback model is set (`modelLimitFallback`), moves an employee
whose model reached its per-model usage limit to that model until the stated
reset. It types `/model` the way a person would: only into a running agent
that takes input, mid-turn never, with no dialog or start-up screen showing and
an empty composer. A laptop whose running agent the office attached to holds
any launch of a new provider; that hold does not stop typing into the running
agent, so it does not delay the switch. Claude Code's faint placeholder after a
failed request ("Once fixed, resend your message") counts as an empty composer.
`GET /api/company/employees/:id/model` says why a switch is still pending.

A pane is never idle for the office's typing for 5 seconds after any Enter
(the office's own or the owner's), nor while the check that confirms a
submitted line is still deciding. Right after Enter the turn it starts is not
on screen yet and the composer reads empty; the submit check's second look, 5
seconds after the write, is when a slow pane has shown it. The 5 seconds are
measured on the monotonic clock, so a wall clock that is set back does not
stretch them. This holds for chat
delivery, `/model`, `/compact`, assignment goals, the rules reminder and an
owed handoff alike.

When the first turn on the model the office switched to fails at once with
"Prompt is too long", the office types `/compact` once for that switch (Claude
Code's own command: it shortens the conversation and keeps it), under the same
rules as `/model`, and then the resume line again. It never types `/clear`,
which would discard the conversation.

Chat delivery does not wake an agent again at once when its last wake failed
at once. When the newest turn on the pane is a wake that ended on a provider
error (a usage limit, "Prompt is too long", an API error) with no tool call or
answer, the next wake waits 2 minutes, then 5, 15 and 30 minutes for each
further such wake in a row. The room shows the seat waiting with the reason
`provider_error`. A turn started any other way, such as a `/model`, a
`/compact` or the owner's own input, ends the series at once.

## Assignment goals and the rules reminder

Agents work better with a goal set, so the office sets each employee's own goal
loop to their Board assignments. Today that is Claude Code's `/goal` (the
registry's `nativeGoal` capability). Codex has a `/goal` too, behind its
`features.goals` flag; no Codex pane showing it has been captured, so the office
sets none there yet. The company's canonical Goals (`/api/goals`) are separate
and are not created by this: creating one needs an authenticated owner or
employee, and the office has no principal of its own.

The goal covers available Board items the employee owns (`todo` and `doing`), in
progress first, then by due time (`end`), then oldest first, each as its id and
a title cut to 80 characters, with line breaks, double quotes and anything that
looks like a secret taken out. It is one line of at most 600 characters, worded
to close only verified completions. The line counts any overflow and points to
`reverie board show --mine --status doing,todo`. One dependency leaves that
card open. Continue independent work in the coordinator's order. When nothing
permitted remains, report the dependency once and stop.

Use `reverie board issue tag ID wait:review` to park work awaiting a reviewer.
The same applies to `wait:merge`, `wait:ci`, `wait:owner` and `wait:capacity`.
Use `wait:queue` for a deferred backlog. The roster counts these separately
from waits and shows the next available to-do by due date. These tags leave
the card's status and ownership intact. Remove the tag when the dependency
clears, for example with `reverie board issue tag ID wait:review --remove`.
The office does not infer a merge or free capacity from a quiet terminal.

Every 20 seconds the office compares that line with what it set before:

- No goal showing (no `◎ /goal active` above the composer): it types
  `/goal <line>`. Setting a goal starts a turn at once.
- Its own goal showing and the line changed (an item was assigned, reassigned,
  closed or changed status): it types `/goal <new line>`, which replaces it. Not
  sooner than five minutes after the last goal it set for that employee.
- Goals start one at a time across the whole office: the office looks at
  employees one after the other and sets or replaces at most one goal every
  2 minutes, so a start or a Board change never sets every agent's loop
  turning at once. An employee whose turn has not come shows "goals start one
  at a time" as what its goal waits for. A goal whose typing was refused gives
  the turn to the next employee in the same look.
- Never where the loop could cost money. No goal is set or replaced for an
  employee on an API key or an endpoint of its own (no subscription plan, or a
  custom model), on a plan the office's plan list does not name (its billing
  cannot be read), on a plan the list says bills per use, on a plan on which
  extra (paid) usage was seen within the plan fallback's week, on a plan that
  showed a usage limit within the last five hours, or whose screen shows a
  usage limit or extra usage at the moment. Every screen the goal service
  reads, mid-turn ones included, goes into those facts: a goal loop is almost
  never idle, so the plan fallback's own idle looks would miss it. Without the
  plan fallback (an office without the laptop runtime) the office cannot know
  about extra usage and sets no goal. When one of these holds while the
  office's own goal is on screen, the office types `/goal clear` at the next
  idle moment (audited with the reason), and sets the goal again only once the
  facts allow it. The employee's `assignmentGoal.waiting` says which rule
  holds. Goals run on extra usage only if the owner says so:
  `PUT /api/company/settings` with `{"assignmentGoalsOnExtraUsage": true}`
  (absent means no); the API key, unreadable-plan and per-use rules stay.
- Its own goal showing and nothing open any more: it types `/goal clear`.
  A Board whose file cannot be read (held, see held stores) is no change, not
  an empty Board: every goal stays as it is until the Board loads again.
- A goal it did not set: it leaves it alone while it stands, whoever set it and
  whatever its item. When that goal is gone (met, or cleared), the office's goal
  takes over. A goal counts as the office's only when the office recorded typing
  it (`assignment-goals.json` in the data folder) and the elapsed time on the
  indicator is not shorter than the time since then. The office reads the
  indicator at every look, mid-turn too, and keeps the latest time the goal on
  screen can have been set: a goal seen once to have been set after the
  office's is someone else's, however coarse the elapsed time it shows later
  (`(1h)` can mean up to two hours). A `/goal …` the owner submits through the
  office's own input makes the goal his at once; his `/goal clear` ends the
  office's goal, and it is not set again for the same assignments.
- Its own goal gone by itself (the loop found it met or impossible, or someone
  cleared it): no goal is typed again until the set of open items or one of
  their statuses changes, or the agent starts a new conversation (`/clear`
  removes any goal). A new wording of the line (an edited title, a change in
  how the office words goals) is not such a change.
- A goal still showing while the agent sits idle at its prompt, with items
  open: the loop has stopped, and Claude takes it up again only at the next
  prompt. That happens when a turn is interrupted ("Interrupted · What should
  Claude do instead?"), when a rebuilt laptop or a relaunch continues the
  conversation (the goal comes back with its elapsed time started over, and no
  turn starts), and when Claude ends a loop that made no progress. Once the
  pane has been idle for ten minutes the office types one line: "Reverie: your
  goal is still set and you have open Board assignments (reverie board show
  --mine), but no turn is running. Carry on with them. If you are blocked, or
  an item needs the owner, say so in the office room (reverie agent chat say
  --room reverie)." It does so whoever set the goal, and sets, replaces and
  clears nothing. Beside work the agent left running (a background shell, a
  monitor) it waits two and a half hours, past Claude's own check-ins on such
  work. If the loop stops again, the next line comes no sooner than 30
  minutes after the last, then an hour, two hours, and six hours from then
  on; twelve hours without a line start that count over. The money rule and
  the one-at-a-time rule above hold for the line as for a goal. The audit
  trail records `assignment_goal_resumed`. The count is kept in memory, and
  after an office restart the ten minutes are counted from the office's first
  look at the idle pane.

Everything is typed the way `/model` is: only into a running agent that takes
input, never mid-turn, with no dialog, menu or start-up screen showing and an
empty composer; otherwise at the next idle moment. A typed goal is watched for
20 seconds; a goal that never shows on screen is typed at most three times, then
again after six hours. A goal, `/goal clear` or rules reminder that was typed
but whose Enter was withheld is never typed again: the goal stays recorded as
the office's and keeps its turn, and at the next idle moment the office presses
Enter for that line, only while the whole composer is exactly that line (the
rule of its own chat wake line, `assignment_goal_line_resubmitted` in the
audit trail). A composer that no longer holds it ends the wait.

When an employee's agent starts from a new or shortened context, the office
types one line at its next idle moment, before any goal: "Reverie: your context
was compacted. Reread the rules channel first with reverie agent chat read
--room rules, then carry on." (or "you are starting from a new context"). The
room is found by its name `rules`, never by id; with no such room, or none with
a message in it, nothing is sent. `--limit` is added when the room holds more
than the 30 messages the command reads by default. What counts as a new context:

- Claude Code: a compaction it reports finished (its `SessionStart` hook with
  source `compact`, automatic or `/compact`), and a conversation it reports
  that is not the one it was on: a fresh launch, `/clear`, or a switch to
  another conversation. A rebuild or relaunch that resumes the same
  conversation keeps its context and sends nothing; so does `/model`, which
  keeps the conversation.
- Codex and other CLIs without office hooks: a session start, seen when their
  `SessionStart` hook reads the memory brief (installed in the project hooks
  file, which Codex runs only once its own trust is given). The office cannot
  see a Codex compaction.

Several new contexts before the line is typed get one line, and at most one
line per employee is sent per 30 minutes, so a compaction loop cannot flood the
agent. A line whose write was not confirmed (typed but its Enter withheld, or
a write that failed after it began) counts as sent and is never typed again;
the audit trail records it as `rules_reminder_unconfirmed`. Only a write
refused before anything was typed is tried again at the next idle moment. The count is kept in memory: an office restart reminds nobody.

Both are standing settings, on unless switched off:
`PUT /api/company/settings` with `{"assignmentGoals": false}` or
`{"rulesReminder": false}`. Every goal set, replaced, cleared, ended or
superseded, every goal that never showed, and every reminder is a line in the
office audit trail (`assignment_goal_*`, `rules_reminder_sent`, admin
`office assignment goals`). `GET /api/company` shows on each employee
`assignmentGoal`: the goal line, its Board items, its state (`typed`, `set`,
`ended`, `superseded`, `cleared`), when, and what the office is waiting for.

## A browser in a reconnect loop

A page retries its event stream with a jittered backoff (about 200 ms, then
doubling up to 30 s, each wait drawn between half and all of its nominal
value) and starts the backoff over only after a stream has stayed open for
30 s. A reconnect reads the page's state at most four requests at a time and
aborts the reads of an older reconnect. A failed live-subscription update
replaces the stream on the same backoff. The terminal socket backs off the
same way, and a socket the server refused (close code 4003) is not retried.
While the conversation view is shown, the terminal's socket and output stream
are let go and come back when the terminal is shown. The room list and the
approvals keep their last good data on a failed read, say since when and why,
offer Retry, and are read again when the stream is back.

`GET /api/system/stats` carries `clientChurn` for the verified owner only
(read-only): over the last ten minutes, each page's stream opens and
reconnects by its stream id and peer address, and each peer's requests whose
connection closed before the answer was written, with the route patterns
left most often. A page in a reconnect loop shows there as many reconnects
and abandoned requests. The counts are held in memory and start empty after
an office restart.

## Office start-up, updates and voice

None of these needs the owner. Each is logged, and each state is shown.

**A new version's first start.** When the image version changes, the start
copies the office's own records into
`backups/records-<time>-<previous version>/` under the instance folder before
the new version runs: every console file except the bulk folders `accounts`
(provider sign-ins and sessions), `chat-backups`, `chat-archive`, `*-deleted`
and `*-before-*`. Each SQLite database, `chat.db` among them, is copied through
SQLite's own backup, so rows still in its write-ahead log are included. Free
space is checked first (the copy, a sixteenth more and 64 MiB); older record
backups are removed to make room if needed. The newest three are kept, so the
two updates before the current one can each be stepped back. Earlier
whole-console archives in that folder are never touched. A backup that cannot
be made never stops the office: the start logs why, the office starts, logs it
again and shows it as `versionBackup` in `GET /api/status`. The office has no
mode that leaves its stores unmigrated, so it says so instead of not starting.

**Keys a newer version wrote.** If `company.json` holds keys this version does
not know (for example a permission added later), the office starts without
them, logs their names once, and every save puts them back where they were.
Only a change that would remove the record holding such a key (an employee
row, say) is refused, with a sentence naming the keys; other saves continue.
A record found by its `id` keeps its keys wherever it moves. A record without
an `id` (a company's settings, for one) is known by what it held: its keys go
back to the one record that still holds exactly that, or, when it was edited,
to its place while no other record of its list moved or changed. When a save
leaves the office unable to tell which record is the one (it was removed, or
two or more records of the list changed, as an office rolled back to an older
version edits them), the keys are written into no record: they are kept, with
where they were, in `company.json.kept-keys.json` beside the file, the save
goes through, and the console log says so. A side record that cannot be
written refuses the save, so nothing is lost.
Unknown settings in the image's runtime configuration are logged and ignored.

**An update the new image cannot start on.** Before an update stops the
office, the deployment runs the new image's own data check
(`reverie-start --check-data`, which runs `reverie check-data`) in a throwaway
container: the data mounted read-only, no network, a read-only root and no
capabilities. If the new version cannot read `company.json` or its runtime
configuration, the update is refused with `DEPLOYMENT_DATA_CHECK_REFUSED` and
the file and reason, and the office keeps running. A check that could not run
to its end (killed, or an image that cannot run it) is refused as
`DEPLOYMENT_DATA_CHECK_FAILED` instead, with `detail.cause`: that says nothing
about the data, and the update can be tried again once the cause is gone. See
the deployment [README](../crates/reverie-deployment/README.md#checks-before-the-stop).

**An update whose laptop image has no worker tools.** The office starts and
reads an agent in a laptop through tmux, which comes with the worker-tools
capsule of the laptop image. An office image whose runtime configuration names
a laptop image without that capsule would make an unusable laptop for every
employee it rebuilds or moves. The deployment refuses such an office image at
preview, at prepare and once more before apply stops anything, with
`DEPLOYMENT_WORKER_TOOLS_MISSING`, the laptop image's ID and the reason; the
office keeps running and no operation is recorded. It reads the candidate's
runtime configuration, requires the laptop image's
`org.reverie.worker-tools.manifest` label and runs the capsule's `tmux -V` in a
throwaway container of the laptop image. The image builder
(`scripts/build-boxed-worker-image.mts`) no longer builds a laptop image
without the capsule. See the deployment
[README](../crates/reverie-deployment/README.md#the-laptop-image-of-the-new-office).

**An update interrupted by a Docker restart.** A host change that restarts
Docker while an update has the office stopped (a NixOS switch, say) stops
every container, binds the Docker socket again and recreates Docker's default
`bridge` network. The update does not continue. Apply waits up to five
minutes for Docker to answer, starts the original office again and reports
`DEPLOYMENT_ENGINE_RESTARTED` with `sourceRestore.outcome: "RESTORED"`; the
operation is closed and the next update starts with a new preview. Nothing
needs fixing.

If the original office could not be started (`NOT_ATTEMPTED`, for example
because Docker did not answer in time), `status` shows `STOP_UNCONFIRMED` and
names `rollbackCommand`. That one command finishes the job in both cases: it
starts the original office, or, when the office is already running again
(started by hand or by Docker), it checks it and records it as restored
without changing any container. `status` then shows `RESTORED` with
`external_start`. Until it has run, a new update's `prepare` refuses with
`DEPLOYMENT_PREDECESSOR_NOT_TERMINAL` and names the same command in
`rollbackCommand`; run it, then `prepare` again. See the deployment
[README](../crates/reverie-deployment/README.md#an-original-office-that-is-already-running-again).

**Connections.** A connection the office's front cannot accept (out of file
descriptors, say) is logged and the front accepts again after 200 ms; a client
that left at once, or a connection that finds the control queue full, is
dropped alone. The website no longer ends when its control queue to the front
is full: a new receive grant waits until the queue drains, and queued frames
for connections that already closed are dropped.

**Voice.** Kokoro, and the local speech service when voice is enabled, are
started again whenever they end, after 5 seconds, doubling up to 5 minutes, and
from 5 seconds again once one has run for 10 minutes. `GET /api/voice/status`
returns each one's state in `parts` and, in its message, which one is not
running, why and when it is tried again.

## The office model server, loaded on demand

The GPU office image keeps its local model server (llama.cpp) loaded only while
someone needs it. Nothing needs to be done by hand: putting the last employee
who uses the local model out of the office unloads it from GPU memory five
minutes later, and returning anyone who uses it loads it again.

- **Who needs it.** Employees in the office (not out of the office, not
  stopped) whose recipe selects the office model endpoint
  (`http://127.0.0.1:8092`), running sessions of no employee on that endpoint,
  memory search when `REVERIE_EMBED_URL` names it, and every request open at the
  model socket. The office computes this every 10 seconds and at once after an
  attendance change.
- **Load.** The office sends `start` as soon as anyone needs the server. A
  request that arrives while the server is stopped or loading waits for it, for
  at most 3 minutes, and the runtime loads the server for that request by
  itself. An employee coming back therefore finds the model ready or waits for
  it; their launch is never refused because the model is loading, and the
  supervisor sees no fault.
- **Unload.** After 5 minutes in which nobody needed it, counted from when the
  server became ready if that is later. The runtime refuses the stop while any
  request is open, and the office counts open requests as demand.
- **Where it runs.** In an office whose GPU is in its model container, the
  server runs there, and that container is kept running whether or not the
  model is loaded (without it, it holds no GPU memory). The office starts that
  container again with backoff whenever it is not running, and the card says
  “Model unavailable: (reason)” meanwhile. A model the runtime cannot set up (a
  missing model file, a setting that is not valid) is shown the same way, with
  the runtime's reason, and is set up again after 5 seconds, doubling up to 5
  minutes; the office itself starts and runs regardless. A model container that
  has heard nothing from its office for 15 minutes unloads the model.
- **Crashes.** A server that exits on its own is started again while anyone
  still needs it, after 5 seconds, then 10, 20 and so on, doubling up to
  5 minutes between attempts, for as long as it keeps failing. The wait is back
  to 5 seconds once the server has answered for 10 minutes or after the office
  stopped it. The office container keeps running throughout; a failure to load
  is never a reason for Docker to restart the office.
- **Seeing it.** The local model card on the Plans page says whether the model
  is loaded, loading, unloading or restarting, who it is loaded for, and when it
  will unload. `GET /api/model-endpoints` carries the same as `server` on the
  office model endpoint.
- **Audit.** Every `start` and `stop` the office sends is written to the admin
  audit log (`local_model_load`, `local_model_unload`) and to the office log,
  and so is every creation, start and replacement of the model container
  (`model_container_create`, `model_container_start`, `model_container_replace`).

The control socket that carries `start`, `stop` and `status` lives in the
container's private runtime directory, or, with a model container, in the
directory the office shares with it; no laptop mounts either. The details are
in [the office model, loaded only while someone needs it](../apps/web/docs/custom-model-endpoints.md#the-office-model-loaded-only-while-someone-needs-it)
and [the container GPU runtime](container-gpu.md).

## Files that cannot be written or read

A full disk, a damaged file or an input/output error holds only the part of
the office that needs that file. The office starts, keeps every file it could
not read exactly as it is, says what is held and why, and tries again by
itself. Nothing here waits for a restart.

When a file cannot be written (the root disk keeps a 5% reserve, so "99%" is
already full for the office):

- **Saved state (`state.json`).** After three failed saves the office stops
  writing for 2 seconds, then tries once; each failed try doubles the wait, up
  to one minute. Its own timer makes the try even when nothing else asks for a
  save, so the unsaved state reaches disk once there is space. A launch,
  relaunch, rebuild or settings change is never refused because of the earlier
  failures: it reports its own outcome, and the first one that is saved ends
  the wait.
- **Terminal session records (`mux-sessions.json`).** A write that failed
  before its temporary file replaced the saved one is tried again after
  1 second, doubling up to one minute, with the newest record; the status says
  `retrying` meanwhile (`GET /api/mux/metadata/status`). A write that failed at
  or after the replacement still waits for reconciliation, as before.
- **Chat delivery (`chat-pending-delivery.db`).** A failed write pauses
  delivery and chat writes (a post answers 503). Nothing is typed into a pane
  meanwhile, and the delivery of a message that was posted is kept in memory,
  not lost. The office tries again after 5 seconds, doubling up to 5 minutes:
  a test write (or opening the file again), then the kept deliveries are saved
  and every queue is rebuilt by the same recovery the office runs at start, so
  a line that may already have been typed is held for inspection and never
  typed twice. The owner is told once when delivery pauses and once when it
  works again; neither message asks for a restart.
- **The chat archive.** A change the archive recorded but the chat database did
  not commit, and whose cancellation could not be written either, closes chat
  writes. The office writes the cancellation on the same timer and opens chat
  again; this is the step a start would take.

When a file cannot be read (bad JSON, empty, an unknown version, a folder in
its place, an input/output error):

| File | What is held | What the rest does meanwhile |
| --- | --- | --- |
| `board.json` | The Board: its routes answer 503 | Room views show no cards |
| `roles.json` | Role changes are refused | No employee holds a role; the owner keeps every permission. Access is never widened |
| `routines-grants.json` | Its route answers 503 | Only the owner may author routines |
| `company-research.json` | Company research | Its schedule logs that it waits |
| `embassy-guest.json`, a record under `embassy-pairings/` | Rooms joined as a guest and pairing as a guest: their routes answer 503, nothing polls | Hosting goes on. The files are never reset |
| `office-people.json` | Other people's sign-in | Only the owner can sign in, and sign-in stays enforced |
| `employee-alert-modes.json`, `employee-alert-preferences.json` | Phone mode changes answer 503 | Every employee has the default mode. A lease that ends more than eight hours ahead (the clock was set back) ends at most eight hours from now; it no longer stops the start |
| `chat.db` that fails its integrity check or has a newer schema | Chat: `/api/chatrooms` answers 503, nothing is written and nothing delivered | The rest of the office runs. The database is opened again whenever the file changes, checked every minute at first and at least every 10 minutes |
| `chat.db` (or `chatrooms.json`) that could not be opened for any other reason, such as a lock or an input/output error | As above | The rest of the office runs. Opening it is tried again every minute at first, doubling up to every 10 minutes, whether or not the file changed; the owner is told once |
| `chat-pending-delivery.db` | Chat delivery, as for a failed write above | Chat itself runs |
| `session-lifecycle.jsonl` | Nothing: a read or write error is logged | The log is trimmed into a new file that is renamed over it, so a full disk never truncates it |

Each held file is listed under `heldStores` in `GET /api/status` with its
reason, since when, how many tries failed and when the next one is. In
multi-user mode a user who is not an admin is shown only which features are
held (`{"feature": "the Board"}`), never the file or the reason; so is anyone
who is not the owner or an admin when a held route answers 503 (a guest or an
embassy pairing peer included). A file is
read again 30 seconds after it failed, doubling up to 10 minutes, and its
feature works again on the first read that succeeds. A file that is held is
never written: a write to it is refused instead.

A plan move journal (`plan-moves.json`) that cannot be read holds only the
move steps. The supervisor checks and repairs every employee as one without a
move, logs the reason once and reads the journal again on its next pass. The
office self-restart check answers from the move steps that run in this
process, which it knows from memory.

### Chat backup retention

After each nightly chat backup has been written and checked, the office keeps
the newest backup of each of the last 7 days and of each of the last 4 weeks
(Monday to Sunday, UTC) that have one, and removes the older copies in
`chat-backups/`. Nothing is removed after a failed run, the newest checked
backup is never removed, and nothing is removed while another copy may still
be being written (a `.partial` file younger than an hour). Of the copies that
failed their check (`.failed`) only the newest is kept. The nightly post in
#reverie says how many were removed.

Retention applies only to the copies made since the office first ran it: that
time is recorded once, at the first start with retention, in
`chat-backup-retention.json` beside `chat-backups/` (mode 0600), and every
copy older than it, failed ones included, is kept. Nothing that existed before
is removed without the owner's decision. To apply the same rule to those older
copies too, set `PUT /api/company/settings` with
`{"chatBackupPruneOlder": true}`; the next nightly backup then prunes them.
The time recorded is never earlier than one second after the newest copy in
the folder, so a clock that is behind at the first start cannot make older
copies count as new. The record is written under a temporary name and renamed
into place; one that is missing, empty or unreadable is written again the
same way, after the newest copy there is, and logged. A record that cannot be
written removes nothing.

## Employee disk budget

Every employee has a fixed disk budget of 20 GiB for their case folder, the
working directory of their saved session under the shared cases directory. Case
folders hold cloned git repositories only. Useful work is pushed to GitHub.
Anything kept permanently needs the owner's approval and goes on the shared
company drive. The shared Nix store does not count against the budget.

The office measures each registered employee's case folder every 30 minutes,
starting about five minutes after it boots, one folder at a time with a
low-priority `du` limited to that filesystem and to ten minutes. A folder is
measured only when it is a real directory strictly under the cases directory;
a symlinked, missing or unreachable folder, a failed or timed-out measurement
and an employee whose cases live elsewhere (per-user case spaces in multi-user
mode) read `unknown`, never empty. Entries `du` cannot read are left out of the
total, so a reported size is a lower bound.

An employee over budget is told in their own session, as one typed prompt, to
clean up. The notice is sent when the folder newly goes over and then at most
once every six hours while it stays over. It is typed only into a live session
that is idle, not held and showing no dialog; otherwise the office tries again
on the next cycle. Employees on vacation or stopped are measured but not told.
Measurements and notice times are held in memory, so a restart measures again
and repeats the notice for an employee still over budget.

`GET /api/company/disk-budget` (owner only, read-only) returns the budget and,
per employee, `usedBytes`, `measuredAt`, `state` (`ok`, `over` or `unknown`) and
`lastNotifiedAt`. There is no write endpoint and the budget is not yet
configurable.

Current gaps: only the case folder is measured. An employee's private home and
scratch storage are not measured and do not count yet, nothing is deleted or
blocked automatically, and the owner is not alerted separately.

## Employee group CPU ceiling

All employee laptops of one office run under one pool cgroup,
`reverie.slice/reverie-box.slice/reverie-box-<box>.slice`. The owner can approve
a ceiling on the CPU time they use together, in whole CPUs. It is the pool's
kernel `cpu.max` (`<CPUs x 100000> 100000`), separate from every employee's own
resource policy, so approving or changing it alters no employee policy, digest,
acknowledgement, container or session.

`GET /api/company/docker-resources/cpu-ceiling` (signed-in owner only) returns:

- `approved`: the owner's current decision (`revision`, `cpuCores`, `cpuMax`),
  or `null`. `cpuCores: null` means the owner chose no ceiling.
- `proposed`: a suggestion for the approved pool CPU set, three quarters of its
  CPUs and always at least four left free (24 of 32). It is never applied by
  itself.
- `effective`: what a fresh read-only pool observation shows the kernel
  enforcing, or `null` when the pool could not be observed (`code` says why).
- `state`: `unapproved`, `pending` (approved, the kernel still shows none or an
  earlier approved value), `applied`, `drifted` (a value the owner never
  approved) or `unobserved`.
- `writable`: whether this office can write a ceiling (see below). `allowedActions`
  lists `apply` beside `approve` when an approved value is not the one in force.

`PUT /api/company/docker-resources/cpu-ceiling` (signed-in, same-origin owner;
no worker, parent-session or service-token header) records a decision:

```json
{ "revision": "NEW_UUID", "expectedRevision": null, "scope": "all-employees", "cpuCores": 24 }
```

`expectedRevision` is the `approved.revision` the owner last saw, or `null` for
the first decision. A stale value is refused with
`DOCKER_POOL_CPU_CEILING_CHANGED`; repeating the identical request is accepted
once. A value above the pool CPU set is refused. Decisions are appended to the
private `docker-pool-cpu-ceiling.jsonl` beside the company store.

Where the office can write (`writable: true`), the same request applies the
saved decision at once and answers with `result` (`written` or `unchanged`),
`approved`, `effective` and `state: "applied"`. The write is the fixed helper
command `configure-pool-cpu-max`: it writes only the pool's `cpu.max`, after the
usual identity checks and only while every other pool limit equals the approved
policy; every laptop keeps running, and the office reads the kernel back before
it answers. If the write is refused, the decision stays saved and the answer is
`state: "pending"` with the refusal `code`.
`POST /api/company/docker-resources/cpu-ceiling/apply` (same owner rules, empty
body) applies the decision on record again. The office also puts an approved
ceiling back by itself when the kernel no longer shows it, when it starts and
about every five minutes after: a host restart recreates the pool cgroup
without one.

The write needs its own helper image: the runtime manifest's optional
`poolCpuHelperImageId` (flake package `docker-pool-cpu-helper-image`, label
`org.reverie.resource.pool-cpu-max=v1`). It is a separate pin and never
replaces the anchor image. Without it `writable` is `false`, a decision is only
recorded and `state` stays `pending`. The writer container has its own role
(`pool-cpu-helper`), is in no task journal and is removed as soon as it has
run; what holds is what the pool shows.

Pool checks accept "no quota" or a ceiling the owner approved (the current and
the seven before it), so a pool carrying an approved ceiling stays
acknowledged; any other pool quota is still an unapproved change. A worker's
own cgroup never has a quota.

In the office page the owner sets it from the CPU meter of the machine load
readout at the bottom of the sidebar: a slider from one CPU to all of them
(all of them is "no ceiling"). The meter shows whole-host load. The dialog
shows the current limit for the employee pool.

The ceiling limits the CPU time all employees use together. It does not keep
them off particular CPUs; that is the reservation below, which reaches a laptop
only when it is next rebuilt or moved.

## CPUs reserved for the owner's system

By default every employee laptop may use every CPU of the approved pool CPU set
except the host's first physical core: CPU 0 and its SMT siblings, read from
`/sys/devices/system/cpu/cpu0/topology/thread_siblings_list` (on a 16-core,
32-thread host that is CPUs 0 and 16, so laptops get `1-15,17-31`). There is no
CPU quota; laptops share the remaining CPUs at their approved CPU weight. A host
whose only core is the first one reserves nothing.

The reservation is applied to the resource policy of each NEW laptop operation:
a newly approved employee, a laptop started after a rebuild, and a plan move.
It takes the reserved CPUs off the laptop's `allowedCpus` (the container's
`--cpuset-cpus`, confirmed by the usual cgroup readback). A laptop that may use
the whole pool CPU set gets the pool CPU set minus the reservation, so a smaller
reservation gives CPUs back; a laptop the owner limited to fewer CPUs keeps its
own set minus the reservation. The pool's `allowedCpus` is never changed: every
laptop of the box shares the one live pool cgroup, and a laptop CPU set is
always a subset of it. A laptop operation already on record keeps the CPU set
its owner approved and its policy digest; nothing is rewritten in place.

`GET /api/company/docker-resources/cpu-reservation` (signed-in owner only)
returns the host `topology` (`onlineCpus`, `firstCoreCpus`), the
`defaultReservedCpus`, the owner's `approved` decision or `null`, the
`reservedCpus` in force and their `source` (`default` or `owner`), the shared
`poolCpus`, and per employee the `operationCpus` of the laptop on record,
the `nextCpus` a new operation would get and a `state`:

- `applied`: the laptop on record already runs on that CPU set.
- `next-start`: no laptop operation is on record; the next start takes it.
- `rebuild-required`: the running laptop keeps its approved CPU set until it is
  rebuilt or moved to another plan.
- `refused`: the reservation would leave this employee no CPU (`code`).

`PUT /api/company/docker-resources/cpu-reservation` (signed-in, same-origin
owner; no worker, parent-session or service-token header) records a decision:

```json
{ "revision": "NEW_UUID", "expectedRevision": null, "scope": "all-employees", "reservedCpus": [0, 16] }
```

`reservedCpus` is a sorted list; `[]` reserves nothing. Every CPU must be online
(`DOCKER_CPU_RESERVATION_CPU_OFFLINE`) and at least one online CPU must remain,
also for every employee's approved policy
(`DOCKER_CPU_RESERVATION_LEAVES_NO_CPU`). `expectedRevision` is the
`approved.revision` the owner last saw, or `null` for the first decision; a
stale value is refused with `DOCKER_CPU_RESERVATION_CHANGED`. Decisions are
appended to the private `docker-cpu-reservation.jsonl` beside the company
store. An unreadable host topology offers no decision
(`DOCKER_CPU_TOPOLOGY_UNKNOWN`) and reserves nothing by default.

To move an existing employee onto the CPU set, rebuild the laptop once nothing
in it matters (`POST .../docker-rebuild/preview`, then `.../apply`), read
`GET .../docker-policy` (its `policy` and `policyDigest` now carry the new
`allowedCpus`) and continue the laptop with that `expectedPolicyDigest`; the
supervisor's own rebuild continues the same way. A plan move also takes the
current CPU set. A rebuild discards the laptop terminal's conversation; home,
memories, shared Nix store and session identity are kept.

Current gaps: there is no in-place re-enforcement of a running laptop's CPU set
and no GUI control. The pool cgroup and short-lived resource helpers still run
on the whole pool CPU set.

## Retained expert startup

After a reboot, the ordinary session restore banner and its API offer personal
sessions. The company lifecycle service owns recovery for employees, including
employees on vacation. Retired employee sessions stay out of the offer. The
automatic pinned-session restore checks this same boundary again before launch
in case an employee acquired the session after the offer was created.

The template-hiring API keeps employment (`active` or `retired`) separate from its
startup journal. New hires move from `prepared` to a durably recorded `issued`
before launch. `launch-returned` means the launch adapter returned; it is not
evidence that an employee is online or ready. A rejected launch keeps the same
employee, session, generation, rooms and hire record as `recovery-required`.
An identity-binding or pre-launch refusal can leave `not-issued`; it does not
authorize another launch. Notice and audit confirmations are reported separately
and never cause a launched employee to be deleted or stopped.

Owner-approved requests retain a closed creation reservation before invoking
session creation. `creation-issued` carries no SID and makes no claim that a
session exists; only `session-bound` carries the actual returned SID before
canonical employee creation. An unresolved reservation counts against
capacity. A linked approval cannot be approved again or declined to reset its
startup. Inspect `GET /api/experts` and the employee profile; use only existing
explicitly authorized recovery workflows. This journal neither enrolls a new
employee into an already-installed native pool nor grants resource authority.

The experts store reads version 1 records as `legacy` without inventing a launch
receipt. The next confirmed write uses version 2. The previous version-1 reader
rejects version 2 on a fresh load, but a previously loaded old process can cache
version 1: migration requires a single stopped old writer and one new writer.
Do not run an older console concurrently or downgrade it over the version-2
store. There is no cross-process CAS in this store.

A write rejection may occur after rename. An exact private authority refusal
from the canonical writer's pre-rename callback proves that publication did not
occur and leaves the writer usable. Other write failures remain ambiguous. The current process blocks further
hiring writes and session creation rather than overwriting disk with its older
cache. A fresh process reads the stored journal without replaying startup.
Cross-store creation is not atomic: session creation without a returned SID,
or canonical creation before its first hire-record write, can still require
supported reconciliation or idempotent creation. An empty current list cannot
clear or replay an uncertain creation. No SID, missing record or reservation
is treated as absence proof, launch permission or native enrollment authority.
Hire diagnostics and requests are filtered by exact owner scope, including the
template detail route. Missing legacy owner values remain unscoped; they are not
assigned to a named owner. Templates, settings and capacity limits remain
instance-wide, so global quota counts can exceed the caller's visible hire rows.
Both owner and delegate template hires carry a private, revocable creation fence
through the ordinary authenticated session API. The exact request, payload and
owner remain bound across preparation and the layout lock; owner credentials
are not replaced with delegate credentials. A refused, unregistered Session
disposes local trackers without provider or mux signals. An error response never
authorizes destructive cleanup of a returned session ID.
Template hires recheck the same admission predicate, original Session object and
owner inside the canonical company-store lock and again before employee-record
publication. Room invitations are awaited and any failure is observed before
startup; they do not trigger deletion of the published identity.

## Unconfirmed provider dispatch and held approvals

Mandatory workspace-hook preparation must finish before a provider launch. A
successful file write is configuration evidence, not provider readiness. The
local process adapter reports a separate dispatch boundary; a positive PID
without that boundary does not prove a successful launch. If dispatch may have
occurred but completion cannot be confirmed, the Session retains its attempted
configuration and exposes `providerDispatchHeld: true` in its state. That field
is a persisted denial, not a capability: omitting it or sending `false` cannot
clear the private hold on an existing Session. Automatic retries and ordinary
input are refused. Read-only viewer attachment remains separate.

The original employee/conversation launch reservation becomes nonexpiring while
dispatch is in progress or unconfirmed. A predecessor cannot release a newer
reservation. These reservations currently live in the console process; durable
before-dispatch journaling and crash reconciliation are still required. Inspect
the existing terminal and preserve the original Session identity. There is no
supported same-Session API to clear this hold. Restarting the console is not
proof that the original provider stopped and does not authorize replay.

`GET /api/approvals` and approval SSE events project `answerState: current` or
`answerState: held`, with a diagnostic `heldReason`. The server binds answer
authority to the original Session, provider epoch and owner account; the GUI
does not grant that authority. An answer that may have reached the terminal
stays held rather than being automatically resent. Human clients retain their
draft and disable answer buttons; API clients must inspect the conflict and
wait for a genuinely current prompt. Refreshing an inbox cannot certify an
unconfirmed answer as safe to repeat.

## Unconfirmed canonical replacement publication

Candidate cleanup on a failed replacement carries the original in-process
Session, owner, local transport record and PID identity through storage waits,
the owner layout lock, and process termination. Losing that identity refuses
cleanup; it does not authorize stopping a successor with the same session ID.
An unproved native/remote/container stop also refuses before changing running
intent. The API reports `candidate-cleanup-unconfirmed`, retains the original
replacement claim and intent, and requires recovery rather than replay.
Guarded cleanup preserves optional workspace/upload/subagent artifacts instead
of deleting them by session ID. It signals only the original verified local
process identities, requires observed pane death or absence, and preserves any
dead tmux pane rather than killing a potentially reused name. Live or unknown
readback requires recovery. This does not add native stop/reconciliation
authority or qualify the older unguarded cleanup paths.

Canonical employee replacement distinguishes a refusal before its current
rename was issued from an uncertain rename or later publication failure. The
current writer is held after uncertainty; it cannot overwrite the stored
binding from its previous cache. A known authority refusal before rename does
not poison that writer. This fence belongs to one process and is not a
cross-process exclusion or durable reconciliation journal.

Once a binding reservation has been published, a later room, validation,
publication or identity-notification error cannot authorize deletion of the
replacement Session, restoration of an older binding or rollback of running
intent. The API returns a conflict with `recoveryRequired: true`,
`reason: binding-publication-unconfirmed` and the original employee/session
identifiers. These are diagnostics: only the actual private service attempt
and original Session can produce the retained outcome. An obsolete attempt
never overwrites a newer Session or owner while persisting diagnostics.

A plan move receiving this conflict stays `recovery-required`, even when
creation did not return a candidate SID. It does not invent that SID, stop a
candidate, restore an old binding or offer another move. Human and headless
clients must preserve the operation and inspect the existing state. Supported
canonical binding reconciliation is not implemented. A restart, a fresh cache
or a readable row is not proof that an uncertain operation may be replayed;
coordinated old-writer exclusion and durable reconciliation remain required.

Fresh native-worker generation/configuration transport is not qualified by the
local process adapter tests or by Office header-forwarding tests. Native
enrollment, durable launch and canonical binding reconciliation remain release
blockers. Do not deploy this partial qualification
as proof of complete native employee recovery.

## Docker continuation correlation format

Version 2 keeps the original launch fingerprint and approved request unchanged,
and adds a separate fingerprint for observations of an existing provider. Only
the shipped native-thread codecs may omit runtime-owned conversation IDs from
that observational fingerprint. Owner, account, session generation, working
directory and provider configuration remain part of the binding. A fingerprint
never grants launch authority or replaces fresh container and native-process
identity checks.

Startup imports a version 1 record through the canonical company writer only
when its original fingerprint can still be reproduced. The narrow first-learned
Codex thread case also requires reproducing the exact original launch bytes;
unknown previous thread IDs are not guessed. This format import preserves the
request, resource approval, operation, credential, binding, phase and launch
fences. Each employee is migrated inside its own viewer-restoration boundary,
so a stale record remains held while unrelated viewers can reconnect.

Existing-provider correlation resolves an absent Claude permission mode through
the unchanged shipped protocol's selected default. Explicit permissions and tool
selections remain distinct; unknown or overridden protocols retain strict
comparison. Actual Session facts use a complete projection without view/runtime
getters, so checking a proof does not recursively invoke its serializer. The
original launch fingerprint remains unchanged and is still an additional check
before the first provider launch.

Both formats have explicit strict schemas. An older reader that does not
understand version 2 must refuse the store; it must not discard records or load
an older backup over them. Do not run competing old and new writers or downgrade
the data format by editing private files. These source contracts and synthetic
startup tests do not establish acceptance of a deployed image or grant recovery
of an uncertain paid launch.

## Reconcile a missing shared Docker pool acknowledgement

A completed pool helper can outlive the employee that originally owned its
journal row. The supported metadata-only observation path is
`GET /api/company/employees/:id/docker-pool/status`. A verified owner or an
agent with a current explicit `recoverEmployees` grant may inspect it. Existing
approved pool policy is required; this operation cannot approve or edit limits.

When the response offers `reconcile-pool`, submit
`POST /api/company/employees/:id/docker-pool/reconcile` with the returned
`sessionId`, `sessionGeneration` and `expectedScopeDigest` copied from
`scopeDigest`. The server repeats fixed-image/configuration, original successful
native log ACK, current anchor PID/birth, parent identity and pool-policy checks,
then records only global observation metadata through the canonical company
writer. It never creates or starts a helper, changes limits, launches a provider,
or clears an employee launch fence. No retired employee/session/origin UUID is
invented from helper labels. Multiple original successful helpers are accepted
when every discovered writer is fixed and terminal. An earlier epoch's ACK must
match a retained receipt for the same pool and policy. The current observation
requires a fresh ACK for the current native epoch. One verified task is selected
as new observation correlation, preferring an already retained proof; this is
not a claim about which historical operation caused the pool state.

`retained` reports the observation record, not permission to launch. Every
later resource use still needs its own fresh native proof. Running/unknown
writers, ambiguous or foreign helpers, changed epochs, missing original logs,
revoked authority and stale previews remain held. Unknown publication is not
silently retried. After restart, obtain the canonical record and original native
proof again.

Canonical company format 2 is published atomically when either retained pool
lineage or a re-earned observation becomes nonempty. Empty legacy format 1
remains readable; format 1 containing new retained pool metadata is rejected.

## Put approved limits back after a reload of the host service manager

A reload of the host's service manager (`systemctl daemon-reload`, and with it
every `nixos-rebuild switch`) makes systemd apply its own unit settings to
every cgroup again. Docker registers a laptop's hard memory and process limits
with systemd, so those survive. The limits that only the resource helper wrote
do not: the shared pool's memory, swap and process limits, and each laptop's
soft memory and swap limits, are back at "no limit". Nothing is stopped by
that, but no laptop reads as approved any more: every employee is held with
`DOCKER_CONTINUATION_POOL_UNCONFIRMED`, and once the pool is put right, with
`DOCKER_CONTINUATION_RESOURCES_UNCONFIRMED` (or
`DOCKER_RESOURCE_LEAF_ACK_MISSING` when the helper container that confirmed
the laptop's limits no longer exists).

The office repairs both in place, without stopping a laptop, and with the
supervisor on it does so by itself. The same two calls are open to a verified
owner and to an agent with a current `recoverEmployees` grant:

1. `GET /api/company/employees/:id/docker-pool/status` for an employee whose
   laptop is running. When it answers `held` with `allowedActions:
   ["repair-pool"]`, submit `POST /api/company/employees/:id/docker-pool/repair`
   with `sessionId`, `sessionGeneration` and `expectedScopeDigest` copied from
   `scopeDigest`. The office runs the pinned restore helper once (`restore-pool`
   with every running laptop bound by its process birth), reads the limits back,
   verifies the helper's acknowledgement and records the pool observation if
   none on record covers it. Sent again, it finds nothing to do and answers with
   the status. An empty running pool is written with `configure-pool` instead.
2. `POST /api/company/employees/:id/docker-continuation/repair` with the
   laptop's `operationId`, for each running laptop whose read offers `repair`.
   The office runs the leaf writer once (`restore-high`), which writes the
   laptop's approved swap, soft memory and CPU weight again and requires the
   limits Docker owns to be unchanged, then reads the laptop again. An agent
   that was refused only for its limits reads `ready` again and the office
   terminal is attached to it; nothing in the laptop is restarted.

   The writer sets the laptop's soft and hard memory limits (`memory.high`,
   `memory.max`) as well. Before it is issued, the office reads the laptop's
   own `memory.stat` inside the laptop and adds up what reclaim cannot give
   back: anonymous memory, shared memory (laptops have no swap) and the
   kernel memory that cannot be reclaimed (`kernel_stack`, `pagetables`,
   `sec_pagetables`, `percpu`, `sock`, `vmalloc`, `slab_unreclaimable`). Page
   cache is left out: a laptop that ran without its limits holds cache above
   them, and reclaim gives it back without harm. While what is held is above
   either limit, or cannot be read, nothing is written and no attempt is
   opened: the repair answers `DOCKER_RESOURCE_REPAIR_MEMORY_IN_USE`, with
   the numbers in the limits check's `detail`, or
   `DOCKER_RESOURCE_REPAIR_MEMORY_UNREAD`, and the supervisor's limits check
   asks again about every ten minutes. Above the soft limit the kernel would
   throttle the working agent and reclaim hard; above the hard one it would
   kill a process of the laptop. Once that has lasted an hour, the employee's
   report says so in `supervisor.limitsHeld`, with the numbers and since when; the
   same words are added to its `sentence`, so the company card of a laptop
   that otherwise runs shows “Running; limits not put back”, with the sentence
   in its tooltip;
   nothing is asked of anybody, and the laptop stays under the shared pool's
   limit meanwhile.

   For an employee who is stopped or out of the office the same route answers
   `{ operationId, limits }` with `unchanged` or `restored` and reads nothing
   else: a laptop set-up is never continued for such an employee, but a laptop
   that still runs keeps its approved limits. The same proofs hold (the finished
   record, the unchanged employee and policy, the record's image, ready storage
   and a confirmed pool), nothing is attached or started, and attendance is not
   changed. A laptop that is not running is refused with
   `DOCKER_CONTINUATION_CONTAINER_STOPPED`.

What these calls cannot do: they take no limit and no policy. The values come
from the laptop's own approved record, and a pool repair is refused for an
employee whose record does not name the one pool policy every employee is
approved with. Neither one creates, starts, stops or removes a laptop, launches
an agent or edits a laptop record.

Each repair keeps its own durable cursor in `docker-resource-repair.jsonl`
beside the company store, written before the helper is created and before it
is started. An attempt whose reply was lost is observed as itself: a helper
that was created is not created again, one that was started is not started
again. A helper that exited with an error is recorded as failed, it
acknowledges nothing, and the next request issues one new attempt from a
freshly read pool. A helper that may still be running holds every reader of the
pool until it has ended. The restore helper refuses by itself when a laptop
started or stopped after the office read the pool; that attempt is recorded as
failed and the next one names the laptops that run then.

The same repair is what the pool step of a laptop set-up uses when other
laptops already run in the pool. `configure-pool` only initializes an empty
pool; the office no longer issues it against one that has members. A set-up
whose own pool helper exited with an error is recorded as failed when the
request is sent again, and then continues.

Refusals worth knowing:

| Code | Meaning |
| --- | --- |
| `DOCKER_POOL_RESTORE_HELPER_REQUIRED` | Laptops run in the pool and the office has no `poolRestoreHelperImageId`. Nothing was written. |
| `DOCKER_RESOURCE_POOL_RESTORE_UNSUPPORTED` | The selected restore image is not built for restoring. |
| `DOCKER_RESOURCE_MEMBERS_CHANGED` | A laptop started or stopped while the pool was read. Repeat. |
| `DOCKER_RESOURCE_HELPER_FAILED` | The helper exited with an error; the attempt is recorded as failed. Repeat. |
| `DOCKER_RESOURCE_REPAIR_REVISION_PRESENT` | The laptop has an owner soft-memory revision on record; apply that revision again or rebuild. |
| `DOCKER_RESOURCE_POOL_WRITER_UNCONFIRMED` | A pool helper on record may still be running. Wait for it to end. |

Limits of this workflow, stated plainly:

- `restore-high` is a command of the resource helper that an image built
  before it existed does not have. The office issues it with the leaf writer
  image (`leafWriterHelperImageId`, or the baseline helper image when none is
  selected), so that image must be a build that carries the command. With an
  older image the helper exits at once, nothing is written, and the laptop
  stays held with the repair still offered.
- A release that rebuilt the leaf writer image pins a new
  `leafWriterHelperImageId`. The laptops already running were set up by
  writers of the earlier pin, and the office reads their acknowledgements only
  under images its runtime configuration names. That configuration therefore
  lists the earlier pins in `previousLeafWriterHelperImageIds` (at most eight).
  An acknowledgement written by one of them is checked exactly as before and
  keeps the laptop running; those images are never used for a new writer.
  A release that drops a pin from that list while a laptop it set up still
  runs leaves that laptop held with
  `DOCKER_RESOURCE_WORKER_HELPER_UNACKNOWLEDGED`.
- A repair helper container is kept: it is the acknowledgement. Once a newer
  repair of the same pool or laptop is acknowledged and read back, the office
  removes the earlier repair helpers of that target itself (exited ones only,
  never by force, and never one the company record names), so a host that
  reloads often keeps one per target. The helpers of a laptop's own set-up are
  not touched by this.
- A repair helper that was recorded as about to be created and that the
  Engine does not list was never created (the Engine refused it, or the office
  stopped first). The next request closes that attempt as never created and
  issues a new one; only a helper recorded as created is ever started.
- A laptop record whose own pool helper is recorded as failed cannot be read
  by an office build that predates this workflow, which knew that state for a
  laptop's own limits helper only. Do not return to such a build once one is
  recorded.
- A laptop of an employee who is out of the office is not repaired until they
  return: the pool's limits bound it meanwhile, its own soft memory and swap
  limits do not.
- `docker-resource-repair.jsonl` holds at most 512 KiB. A full file whose
  attempts have all ended is set aside as `docker-resource-repair.jsonl.previous`
  and a new one is started.
- After a restore image selection changes, an acknowledgement written under
  the earlier image is no longer read. The pool then reads as unconfirmed with
  intact limits, and the repair re-earns an acknowledgement under the new image.
- The observation record that plan moves read is written by the pool repair
  call. When the pool was put right by a laptop set-up instead, the status
  reports `reconciliation-required` and offers `reconcile-pool` as before.

This source and component coverage is not evidence of a restoration on a real
kernel; that is qualified on the selected images, as described under
[native helper acceptance](testing/memory-high-native.md).

## Recover the shared Docker pool after a host restart

With the supervisor on, the office does this by itself
([after a host restart](#after-a-host-restart)). The calls below are the same
ones by hand, and the only way with `supervisorAutoRepair` off.

Open Docker resources for an employee whose shared pool anchor is unconfirmed
and select **Review stopped pool recovery**. The verified owner can also call
`GET /api/company/employees/:id/docker-pool/cold-preview`. The preview checks the
exact stopped anchor, the approved shared policy, the selected workers and the
original resource writers. It is available when the worker pool is empty and
the prior writers can be accounted for.

Confirm with `POST /api/company/employees/:id/docker-pool/cold-recover` using a
new UUID as `operationId`, the returned `sessionId` and `sessionGeneration`, and
the returned `scopeDigest` as `expectedScopeDigest`. The backend starts the
existing anchor and uses the native helper to apply the previously approved
limits. It commits the new pool observation after fresh kernel readback. The
employee session remains under its original recovery operation.

The backend records the attempt before starting the anchor and records each
helper action before issuing it. If an outcome is uncertain, subsequent effects
stay held under the original operation ID. `retained` reports fresh pool proof.
Use the employee's existing recovery operation to continue its session.

A held attempt is finished with
`POST /api/company/employees/:id/docker-pool/cold-resume` (verified owner, empty
body), which the supervisor also calls. It issues nothing a second time:

- No helper on record and the anchor still stopped: when every native fact and
  the pool metadata are exactly what the attempt was issued for, and the caller
  is the employee it was issued for, its anchor start never took effect and it
  runs now, as itself. When they differ, or a laptop runs, it did nothing that
  lasts and is recorded as ended.
- No helper on record and the anchor running: the start took effect. Its helper
  was never issued and is issued now, once, and the pool is published.
- A helper on record: it is observed under its own cursor. One that was created
  and never started is started with the arguments it was created with, which
  the helper proves again before it writes. One that exited with an error is
  recorded as failed. A completed helper whose pool can be observed publishes
  it; otherwise the attempt is recorded as ended.

An attempt that is recorded as ended confirmed nothing and can write nothing
more. The pool is then read like any other: a stopped anchor can be previewed
again under a new operation, and a running anchor without limits gets them from
the pool step of the next laptop set-up. Only a helper that cannot be proved to
have ended keeps the attempt held. With no held attempt the call answers with
the pool status. An office build that predates this cannot read a journal that
holds an ended attempt; do not return to such a build once one is recorded.

While an employee has no laptop record because a rebuild retired it, the
retired record stands for the pool in these calls: it still names the box's one
anchor, and every native check is made against that anchor as it is now. A full
journal whose attempts have all finished is set aside as
`docker-pool-cold-recovery.jsonl.previous` and a new one is started.
Once format 2 is published, this writer refuses downgrades even if the arrays
later become empty. Older literal-1 readers must refuse the entire store rather
than strip fields. Do not run old/new writers together or restore an older backup
over current company data. This envelope upgrade does not change any employee,
session, binding, approved resource policy, operation or launch fence.

## Reprovision a laptop whose containers are absent

Use this when an employee's recorded Docker containers no longer exist in the
Engine, for example after an operator prune removed stopped containers. The
employee ID, session ID, generation, memories, approved resource policy,
private HOME/Nix directories and provider conversation are kept. Only the
container is replaced. Employees are never recreated or rehired.

The workflow is owner-only: a signed-in, same-origin owner request without
parent-session, worker-identity or service-token headers. No agent permission,
title or CLI reaches it. The GUI has no control for it yet; an authorized
headless client uses the same API.

Preconditions, checked at preview and again at confirmation:

- The employee exists once, is in the office, wants to run, and has no binding
  migration, pending owner stop or open recovery operation.
- One continuation record exists for the current session and generation.
- An Engine listing returns none of: the record's original and destination,
  the employee's bound container, a plan replacement's source container, any
  container labelled `reverie.boxed.employee` for this deployment, and any
  labelled `reverie.employee` for this deployment. A failed or errored Engine
  call is unknown, never absence. If anything exists, running or stopped, the
  request is refused and the ordinary recovery workflows own the laptop.
- No continuation is in flight. No plan move is being dispatched. An open
  native (Docker) plan move for the employee is closed by this operation; any
  other open move is refused.
- The saved session exists. Its boxed view, if any, names one of the absent
  containers. Its launch denial, if any, is a boxed (`docker`) launch with no
  live owner.
- A qualified source image is present: the manifest worker image, otherwise a
  listed source image.
- One per-worker office API network labelled `reverie.boxed.employee` for the
  employee survives with exactly the office attached. This workflow creates no
  network; deployment tooling owns those bridges.

Calls, in order, for employee `EID`:

1. `POST /api/company/employees/EID/docker-absent/preview` with
   `{ "template": TEMPLATE }`. It returns `mode`, `reason`, `sessionId`,
   `sessionGeneration`, `record`, `absent`, `present`, `account`, `home`,
   `nixSource`, `scratchSource`,
   `sourceImageId`, `network`, `networkCandidates`, `planMoves`,
   `templateDigest`, `scopeDigest` and `allowedActions`. It changes nothing.
2. `POST /api/company/employees/EID/docker-absent/reprovision` with
   `{ "operationId": NEW_UUID, "sessionId", "sessionGeneration",
   "expectedScopeDigest": scopeDigest, "template": TEMPLATE }`. It returns
   `{ operationId, state, code?, sourceContainerId?, sourceImageId? }`.
   `ready` means the record is retired and one stopped source laptop exists.
   `held` names the refusing step; send the same body again to resume.
   Before the source is created, the worker image's own networkless
   `reverie-nix-store-prepare` helper additively imports that image's closure
   into the Nix store, as the legacy broker's image preparation did; without
   it the image's tools are dangling links behind the store bind. The first
   call can therefore take a few minutes.
   Every reprovisioned laptop mounts one shared store, `<stateRoot>/nix`
   beside the `employees` directory, instead of a private store beside its
   home. The owner creates that directory once, owned by the laptop user.
   Laptops must not collect garbage in it: each laptop's profile roots live in
   its own home and are invisible to the others. The shared store counts
   against no employee's disk budget.
   A record that requested its destination lists its recorded containers under
   `discard` and still allows `reprovision`: each is removed, never by
   force, only when it is stopped or the Engine shows it hosts nothing beyond
   its own init. A laptop with a live provider is refused; stop it first. Home
   and scratch are binds and are kept.
3. `GET /api/company/employees/EID/docker-policy`. It now reports
   `state: "stopped"`, `operationId: null`, the new `containerId`, `imageId`,
   `destinationImageId`, `policyDigest` and `allowedActions: ["continue"]`.
4. `POST /api/company/employees/EID/docker-continuation` with
   `{ "request": { "operationId": ANOTHER_NEW_UUID, "sessionId",
   "sessionGeneration", "containerId", "imageId", "expectedPolicyDigest":
   policyDigest, "expectedDestinationImageId": destinationImageId,
   "enterOffice": false } }`.
5. `POST /api/company/employees/EID/docker-continuation/observe` with
   `{ "operationId": ANOTHER_NEW_UUID }` until `state` is `ready`. A `held`
   result with `allowedActions` containing `continue` is advanced by repeating
   call 4 with the same body. An unknown outcome is never repeated.

`TEMPLATE` is the owner-approved shared-drive layout:

```json
{
  "user": "1000:1000",
  "scratchRoot": "/HOST/SCRATCH/laptops",
  "mounts": [
    { "source": "/HOST/DRIVE", "destination": "/reverie_workspace", "readOnly": false }
  ],
  "workspaceAlias": true
}
```

`user` is a non-root `uid:gid`. `scratchRoot` must be named `laptops`; the
laptop receives `<scratchRoot>/employees/<employeeId>` as `/scratch` and its
`tmp` child as `/tmp`. Mount targets are limited to `/reverie_workspace`,
`/workspace`, `/projects`, `/projects/<name>` and the read-only operator set
`/host-published`, `/instances/default/tools`,
`/instances/default/console/statusline-exporter.sh` and `/run/reverie-model`.
Paths are absolute and normalized. Targets are disjoint. `workspaceAlias`
mounts the `/reverie_workspace` drive at `/workspace` as well. `network` names
one of `networkCandidates` when the preview reports more than one. The backend
derives HOME from the retired record and Nix from its sibling `nix` directory;
a template cannot name private storage, `/proc`, a worker capsule or an Engine
socket, and no drive may overlap the employee or scratch directories.

Effects of a confirmed request:

- An open native plan move is closed as `failed` with a `dockerAbandonment`
  record naming this operation. Its journal is kept verbatim and is immutable.
- One CompanyStore transaction moves the continuation record and the published
  binding verbatim into `retiredDockerEmployeeContinuations` and removes them
  from the employee. This history is append-only and publishes company format 2.
- The state service removes the saved session's stale boxed view, the holds
  that view carried and its boxed launch denial. A stopped viewer object for
  the session is discarded. Mode, working directory, model, recipe, thread and
  resume fields are unchanged, so the provider resumes the same conversation.
- The create intent is recorded, then one stopped container
  `reverie-boxed-source-<digest>` is created and its ID recorded. It uses the
  inert worker init, no command, the template user, a read-only root, no
  capabilities, `no-new-privileges`, no restart, no device request, no secret
  and no Engine socket. It is never started. The destination is built from it
  by the ordinary continuation, which adds the GPU profile and resource limits.

A lost create reply leaves the operation `held`. Repeating the same request
lists the source by its labels: an existing source is verified and recorded; a
create is issued again only when the Engine positively lists none. A repeated
request after `ready` returns the recorded result without Engine access. A
different operation ID then previews as a source replacement, described below.

### Provider account routing

The backend derives the source's account routing; a request cannot choose it.
The preview reports it as `account`, and it is part of `scopeDigest` and of the
journal entry.

- `generation-env`: a plan replacement still decides where the employee's
  sign-in is. The source carries one variable, `CLAUDE_CONFIG_DIR` (Anthropic)
  or `CODEX_HOME` (OpenAI), set to
  `/home/agent/.reverie/plan-moves/<that record's operationId>/generation-<projectionDigest>/<claude|codex>`
  inside the private home. No mount is added.
- `seat-mount`: the saved session's launch overrides, clamped as the provider
  launch clamps them, set `CLAUDE_CONFIG_DIR` or `CODEX_HOME` to
  `/instances/default/console/accounts/<id>` and `<id>` is the employee's
  current subscription profile. The source receives one read-write bind at that
  exact path. Its host directory is `<home>/.reverie/seat-auth/<id>`, or the
  template's `accountSource` when given; the directory name must be `<id>`. The
  variable is not added to the source, because the launch supplies it. This is
  the only writable path under the accounts root; `mounts` cannot name one.
- `none`: neither applies.

An override that names another profile, two seat overrides, or an
`accountSource` with nothing to route is refused.

Which plan replacement decides is read from the employee's laptop records,
newest first: the record that is being retired or superseded, then each
journal entry from the newest back. A plan replacement record decides, because
its move installed the sign-in in a folder of its own. An entry whose source
was routed as `seat-mount` or `none` decides too: the laptop built from it
left the folder of every earlier plan move, and a later laptop is not sent back
there. An entry whose source only repeats a `generation-env` is skipped and
the record behind it is read instead. The first record of the journal fixes
where the private home is and nothing else; for an employee who has changed
plan since, its folder is one they left.

If the plan that is selected for the employee is on another provider than the
plan replacement that decides, the preview and the request are refused with
`DOCKER_REPROVISION_ACCOUNT_PLAN_MISMATCH` before anything is discarded or
retired. The plan was then changed by something that is not a plan move, and
no record says which folder holds the sign-in. Move the employee to the plan
they should be on, then preview again.

#### The seat folder and its sign-in

The Engine refuses a bind whose host folder does not exist, and an empty seat
would leave the laptop at the provider's sign-in screen. For the default seat
(`<home>/.reverie/seat-auth/<id>`) the workflow therefore runs one fixed helper
from the worker image, as the laptop user, with no network and only the
employee's home writable. It runs before anything is discarded or retired and
again before each attempt to create the source:

- It creates `.reverie`, `seat-auth` and `<id>` with mode 0700 where they are
  missing. A directory that exists must be a real directory of the laptop
  user; a link, another owner or something that is not a directory is refused
  (`DOCKER_REPROVISION_SEAT_DIRECTORY_FOREIGN`). One of these three whose mode
  is merely too permissive (for example `drwxr-xr-x`) is narrowed to 0700
  through its held handle and read back, and so is an existing sign-in file
  that is not 0600; the receipt lists them as `tightened`. A mode that
  withholds the owner's own access, or a narrowing that does not take, is
  refused. The home itself is never changed: one that is not a private (0700)
  directory of the laptop user is refused (`..._SEAT_HOME_FOREIGN`).
- When the office holds a signed-in copy of that plan account, the helper
  places that copy as the seat's sign-in file (`.credentials.json` for
  Anthropic, `auth.json` for OpenAI). It is the same held account snapshot a
  plan move installs, it reaches the helper on stdin only, and the office
  accepts the result only when the helper reports the digest of exactly those
  bytes. This happens at every rebuild and reprovision, so a token the provider
  rotated at the office does not leave the laptop on a stale copy. A different
  sign-in that was in the seat is kept once beside it as
  `<file>.reverie-previous`.
- When the office is not signed in to the plan, a sign-in file the seat already
  has is left alone and the laptop is built with it.
- When the seat holds no sign-in file and the office is not signed in to the
  plan either, nothing is built: the request is refused with
  `DOCKER_REPROVISION_SEAT_ACCOUNT_SIGNED_OUT` and `seatProfile` names the plan.
  Sign in to it on the Plans page and send the same request again.

A folder named with `accountSource` is the owner's: the office neither creates
it nor writes a sign-in into it. If the Engine reports that a mount's host
folder is missing, the hold is `DOCKER_CONTINUATION_CREATE_BIND_SOURCE_MISSING`
and `missingMountTarget` gives the path of that mount inside the laptop.

#### Rebuilding the laptop of a session this office started

`POST /api/company/employees/:id/docker-rebuild/preview` and `.../apply` also
work while the office process still holds, in memory, the launch it made for
the employee's session. That launch blocks the absent-laptop workflow
(`DOCKER_REPROVISION_LAUNCH_INTENT_FOREIGN`), but not the rebuild, provided it
is owned by the live laptop viewer that the rebuild itself discards and that
viewer is not starting or attaching. The preview then reports
`viewer.ownsLaunch: true` and `requiresConfirmation: true`, and `apply` needs
`confirmDiscardRunning: true` even when the laptop container is already
stopped. A live launch owned by anything else is still refused before any
effect.

The order of effects is: stop and remove the listed containers; stop the
viewer; in one step without an await, release the viewer's launch and forget
the viewer; then the ordinary absent-laptop retirement. A failure before that
step leaves the viewer and its launch together, and one after it leaves
neither, which is the state the absent-laptop workflow handles. In both cases
a fresh preview followed by `apply` completes; the earlier request's
`expectedScopeDigest` no longer matches, because the containers are gone.

### Replace an unused source

The same two calls replace a source that was never started, for example one
created before account routing existed, or one made for an earlier laptop
image. Use a new `operationId`. The preview reports `mode`:

- `replace-source` (`reason: "source-replaced"`): the employee's newest journal
  entry is complete and no continuation record exists.
- `retire` with `reason: "source-superseded"`: one version 2 record was begun
  from that source and never requested a destination (`staged` to
  `pool-ready`, no destination, no binding, no saved boxed view). The record
  moves verbatim into the journal entry.
- `retire` with `reason: "recorded-containers-absent"`: the case above.

For both replacement reasons the Engine must list exactly one container for the
employee: the recorded source, with its recorded name, operation label, image
and network, in state `created` with no start time. Any other container
labelled for the employee, a started source, a later record phase, an open
plan move or a storage holder the journal does not own is refused. The preview
adds `previous: { operationId, sourceContainerId }` and `helpers`.

A storage holder is owned when one of the employee's laptop records lists it,
current or retired. It is also owned when it is listed by the laptop record
that a finished plan move replaced. That record exists in the move's journal
only; a plan replacement that the employee's own journal retired names it by
move, operation and digest, and the move's copy must match all three. Its
laptop was the source of the move, which the Engine listed as absent before
the plan replacement was retired. Any other holder is refused with
`DOCKER_REPROVISION_HELPER_FOREIGN`, and `foreignHelpers` names it. The
rebuild makes this check in its preview, before it discards anything.

A source is created from the laptop image of its day. Once the office runs
another laptop image that does not descend from it, the unused source cannot
be built on: the policy read and a start request answer
`DOCKER_CONTINUATION_SOURCE_IMAGE_OUTDATED` with the two rebuild calls, and
replacing the source makes one from the current image. The image rule itself
is unchanged, and a laptop that is not that unused source keeps
`DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED`.

A laptop image must carry the worker tools (tmux under
`/opt/reverie-worker-tools`): the office starts and reads every agent through
them. A laptop made from an image that was built without them starts and can
host nothing. The office therefore decides which image it makes laptops from
(`apps/web/src/docker-laptop-image-selection.ts`), at start and before every
laptop it makes:

- The image its runtime configuration names is used when it is usable: the
  Engine has it, it carries the `org.reverie.worker-tools.manifest` label the
  image builder writes with a verified capsule, and an agent can be started and
  read in it. That last part is known from a laptop of the image that has
  answered the office's presence read, or else from a probe: one throwaway
  container of the image (no network, no mounts, read-only root, no
  capabilities) in which the office runs that same presence read and
  `tmux -V`. A probe that could not run leaves the label to decide.
- When that image is not usable, the office makes laptops from the newest
  laptop image it has used before that passes the same checks. It keeps a
  private record of the images in which a laptop answered
  (`docker-laptop-images.json` beside the company record) and also looks at the
  images of the laptop records it holds. It logs the decision and says it once
  in the owner's office room. Nothing needs doing: a laptop that was made from
  the unusable image reads as one of an image no longer in use
  (`DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED`) and is rebuilt like any such
  laptop. The cleanup of superseded images never offers an image of that
  record.
- Only when no usable image is left does the office hold:
  `DOCKER_CONTINUATION_WORKER_TOOLS_MISSING`, with the reason for the
  configured image and for each earlier one it looked at. It makes no laptop,
  rebuilds and moves nobody, leaves every laptop that runs as it is, looks
  again every minute and carries on by itself once a usable image is on the
  host.

A laptop that answers that it has no tmux overrules the label and the probe:
its image is not used again, across restarts.

A rebuild and an absent-laptop reprovision ask for that decision first, before
the seat is prepared, before the caller's last word and before any container
is stopped or removed, so a laptop that works is never given up for one in
which no agent can run. A plan move asks in its preflight, before the source
laptop is stopped. While the office makes laptops from an earlier image whose
worker client is not the one the office was built with, a plan move is refused
in that preflight with a sentence that says so: the plan generation could not
be installed in such a laptop, and the employee keeps the one they have.
Rebuilds are not affected.

When a read or a step of a laptop fails without a code, the line
`[docker-employee-continuation] recovery held` in the office log carries in
`said` the last error line that the failed Engine command printed.

Effects: a new journal entry naming the previous operation is recorded first.
Then the old source is removed by ID, without force, and only while the Engine
still reports it never started. Then the new source is created as above. A lost
removal reply is settled by listing: an absent source is recorded as removed, a
present one is re-proven unused before removal is requested again.

A superseded record's storage holder (`reverie-boxed-storage-<digest>`,
labels `reverie.box.storage.*`) and exited ephemeral helpers
(`reverie-boxed-ephemeral-<digest>`, labels `reverie.box.ephemeral.*`) are left
in place by this workflow. The exited helpers are removed later by the owner's
[leftover cleanup](#remove-superseded-laptop-leftovers). No workflow stops a
storage holder, so this one does not either. A holder keeps read-only directory handles and its name belongs to the
retired operation, so the next continuation creates its own. The shared pool
anchor and pool helpers are not touched; their lineage stays in
`dockerSharedPoolLineages`.

This workflow never starts a container, launches a provider, edits a resource
policy, creates a network, deletes journal history, or changes an employee's
identity, session, generation or account. It removes only a never-started
reprovision source. Rebuilding deleted worker images is separate. Installed
qualification on a real Engine is still required.

## Remove superseded laptop leftovers

Laptop setup leaves stopped helpers that keep their images on the host.
The Office can remove superseded setup helpers, storage holders that have
ended and are no longer referenced, and unused laptop images. Use the
supported cleanup operation. The Office still reads some stopped containers,
so pruning them by hand can interrupt recovery.

Both calls are owner-only: a signed-in owner request without parent-session,
worker-identity or service-token headers, and the second one same-origin. No
agent permission or title reaches them. There is no GUI control yet; an
authorized headless client uses the same API.

`GET /api/company/docker-resources/leftovers` reads only. It lists the
Engine's complete container inventory twice (the two listings must agree),
classifies every container, and returns:

- `containers.remove`: the helpers one apply removes, at most 48, each with its
  kind, employee and operation. `containers.deferred` counts further superseded
  helpers that a later report will offer.
- `containers.kept` and `containers.keptByReason`: everything else, with the
  reason it stays.
- `images.remove` (at most 8) and `images.kept`, for images tagged
  `reverie-boxed-worker:*` or `reverie-boxed-source:*` only. Other images are
  not listed.
- `sourceImageIds`: which entries of the runtime configuration's approved
  source list are `unneeded` (no laptop record, binding, waiting source or
  remaining container uses that image), which are `absent` from the host, and
  which are `needed` and why. The list is capped at 32 entries and is produced
  outside the office, so this is a report for the next build: drop the
  `unneeded` entries there. The office does not edit its own configuration.
- `docker`: the image and container lines of `docker system df` as Docker
  printed them, with the same figures in bytes. `reclaimableImageBytes` is the
  sum of the bytes Docker attributes to the listed images alone. Laptop images
  share most of their layers, so this is usually far less than their nominal
  size: layers shared only among the removed images are freed on top of it, and
  layers shared with an image that stays are not freed.
- `digest`, which binds exactly the removals listed, and `allowedActions`.

`POST /api/company/docker-resources/leftovers/apply` with
`{ "expectedDigest": "<digest>" }` computes the report again and refuses with
`DOCKER_LEFTOVER_SCOPE_CHANGED` unless it is the one the owner saw. It then
removes the listed helpers one at a time, and after them the listed images. It
answers `state: "complete"`, or `state: "incomplete"` with a `code` and the
list of what was removed before it stopped. Repeat from a fresh report; each
step only removes, so repeating converges.

### What counts as superseded

The Office removes an ephemeral-directory helper, identity installer or
leaf writer only when all of these conditions hold.

- A laptop record in `retiredDockerEmployeeContinuations` names that exact
  container. The office writes such an entry only after the Engine positively
  listed the laptop of that record absent. The record names its
  ephemeral-directory helper (`reverie-boxed-ephemeral-<digest>`), its identity
  installer (`reverie-boxed-identity-<digest>`) and its leaf writer
  (`reverie-boxed-leaf-helper-<digest>`).
- The container's name, image and labels are the ones that record and this
  box give it, and its state is `exited`.
- No current laptop record, employee binding, pool record or unfinished cursor
  names the container or its operation.
- The employee has nothing in flight: no laptop operation or reprovision in
  this office process, no reprovision whose source is not created yet, and no
  open plan move. Without the plan journal nothing is removed.
- For an identity installer: the installer of the employee's current record is
  still listed. The office treats "no installer of this employee exists" as a
  fact of its own, so the others stay until that one is back.
- For a leaf writer: the laptop it wrote to is neither listed nor recorded.

Storage holders have a separate rule. An abandoned setup can leave one
without a retired laptop record. The holder must belong to this box, have
the expected name and employee and operation labels, and be exited or
created with no running process. The Office keeps paused, restarting or
dead containers. It also keeps holders referenced by a current record,
binding or pending operation, and holders whose employee has work in
flight. Removing a holder leaves the employee's bind-mounted files intact.

The report explains why it kept each container.

| Reason | What it covers |
| --- | --- |
| `storage-holder` | The Office could not confirm that the storage holder had ended. A running holder keeps the employee's directories identified. |
| `shared-pool` | The pool anchor and pool writers. Pool reconciliation reads their logs again. |
| `laptop` | Laptops and their never-started sources, running or not. Only the laptop rebuild removes one. |
| `current-operation` | A helper that a laptop on record still names. The office reads its exit state and log again, and can start an ephemeral helper again. |
| `operation-in-flight` | See above; `detail` says which. |
| `not-terminal` | Created, running, paused, restarting or dead. |
| `unrecorded`, `record-mismatch` | A boxed helper no retired record names, or one that differs from its record. |
| `installer-inventory`, `worker-present` | The two special rules above. |
| `unclassified` | A boxed name with no rule here, for example a seat or Nix preparation helper. |
| `foreign` | Anything else on the host, including another box's helpers and the office's own deployment containers. |

Volumes and networks are never touched, nothing is stopped, and no removal is
forced: a helper that is running again is refused, and it is left as it is.

An image is removed only when it carries nothing but laptop image tags, is not
the configured laptop image or a helper image, is named by no current record,
binding or waiting source, has no remaining container, and is named by a
retired laptop record. That last condition keeps an image that was built for
the next update and has not run a laptop yet (`never-recorded`). The Engine
port removes the image's tags without force, so the Engine itself refuses the
last one if a container still uses the image. Rebuilding a removed laptop
image is a build, as before.

Removing a leaf writer changes the box-wide listing of leaf writers. A resource
observation of another employee that runs at that same moment can be refused
once (`DOCKER_RESOURCE_LEAF_CENSUS_CHANGED`) and succeeds when repeated.

The cleanup leaves running storage holders alone. It also excludes the
deployment tool's stopped containers (`reverie-before-front-*` and
`reverie-candidate-*`) and their Office images, which are outside the scope
of `prune-deployments`. The retired-record journal is append-only and
holds at most 256 entries.
