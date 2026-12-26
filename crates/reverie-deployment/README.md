# Registered console deployments

This crate is the reusable local owner bootstrap application API and its thin
Clap/JSON client. It reads the existing private `deployment.json`, uses the
existing deployment lock and retains durable attempts under `runtime/update-state`.
It does not execute request-supplied programs, change the broker generation, or
wake all employees. A future authenticated HTTP/GUI adapter must use this same
application service and its scoped authority, rather than duplicate the workflow.

The default adapter supports an ordinary Docker console, default bridge
networking and existing bind mounts. Other network and volume layouts refuse
before the live stop. Preview carries forward the running office's private HTTPS
enablement, hostname and web port, including values inherited from its image.
For other environment settings, preview refreshes image defaults and preserves
values that differed from the previous defaults.
Private environment values remain in the owner-only operation record.

## Delegating activation of one prepared release

The boxed single-user office and host client must both support the prepared
update protocol. Use the normal owner preview, review and prepare steps first.
Check the exact image, source, recovery limits, networks and profile. To let
one employee choose the moment to proceed, run the following in the foreground
instead of applying directly. Supply an empty private rehearsal directory.

```console
reverie-deployment --root ROOT await-employee OPERATION_ID --employee EMPLOYEE_UUID --rehearsal-root DIR --cutover-budget-seconds 120
```

For five minutes the host holds the deployment lock and listens on the existing
private control mount. The selected employee may confirm the exact operation and
image through the [office API](../../apps/web/src/web/public/handbook/operations.md#website-restart-versus-redeploy).
The host verifies the running office process as peer. It trusts that office to
authenticate the current laptop and assert the employee and session. The grant
follows the employee across laptop sessions during this window. It gives no
authority to build, choose another image, skip a backup or admit live account
writers. No listener service is installed.

The wait expires without a change if nobody accepts. An interrupted listener
can leave a socket name occupied. Inspect the operation before recovery and
never unlink a live socket. Once accepted, leave the host command running.
The one-use acceptance record precedes the reply and live backup. If interrupted,
inspect `reverie-deployment --root ROOT status OPERATION_ID` and the operation's
`employee-accepted` receipt. Acceptance can survive a lost reply or precede a
failure to start the backup. Only the normal deployment result establishes
readiness. Existing rollback limits apply.

Deployment status reports `employee_readiness: ONE_SEAT_VERIFIED` when
the ready receipt includes the protected candidate's verified employee trial
on its original boot. Earlier releases may report `PENDING_ONE_SEAT_TRIAL`.
The field is omitted when a historical receipt lacks an observation and
after the original Office is restored.

## Image and device compatibility

The existing GPU image has one fixed entrypoint ABI: `tini -g -s --`, the
immutable `reverie-container-runtime` executable, then
`/usr/local/bin/reverie-start`. Updating that profile may refresh the runtime's
Nix store hash from the exact owner-selected image. The source entrypoint must
match its original image, both runtime package versions must agree, and every
other argument and the command must remain unchanged. This does not admit an
arbitrary entrypoint, change the GPU device grant or qualify a new image.

An office that requests exactly one NVIDIA CDI device for its own local model
(`REVERIE_LOCAL_MODEL` is set) is recorded without that device request and with
`REVERIE_MODEL_CONTAINER_GPU` naming the device; nothing else of it changes. The
new office then makes and supervises its model container, which holds the GPU
(`docs/container-gpu.md`), so neither the update nor a later start of the office
needs the GPU. The tool creates no model container and carries none over: the
office derives it from its own image, user, folders and key, as it makes each
new employee's network. Preview shows `model_container` (`name`, `gpu`,
`moved_from_office`), and the plan check derives it again from the recorded
request; plans recorded before this change, which kept the device, stay valid.
Any other device request is kept as it is. A rollback or automatic restore to
an office that requests the GPU itself first stops the newer office's model
container, only the one under `<office>-model` with the office's labels, never
removing it; a failure to stop it never keeps the original office down, and its
outcome is journaled as `model-container-stop`.

`preview --preserve-network-grants` selects the checked original dynamic bridge
networks and aliases. The operation records exact native network IDs and
configuration, reobserves them before effects and verifies the candidate's
complete network set. Static addressing, custom driver options and non-bridge
drivers remain unsupported. CREATE sends original `NetworkID` values rather
than selecting a newly reused name; allocated endpoint IDs, addresses and DNS
names are not replayed. This is an immutable version-four operation: older
clients refuse it. The default preview and its network refusal are unchanged,
and this selection does not permit live account writers or waive verified backup.

The exact-ID lookup follows Moby's
[`getNetworkID` in docker-v29.6.1](https://github.com/moby/moby/blob/docker-v29.6.1/daemon/container_operations.go#L1083).
Built-in `bridge` remains name-selected by Docker, so independent native ID and
configuration revalidation remains required for it as well.

`preview --image sha256:IMAGE_ID --profile protected-website` explicitly selects
the fixed website security profile through the same application service. It
retains the original numeric non-root user, command, real bind grants and
unrelated host configuration; image defaults and differing environment overrides
follow the ordinary preview policy. The candidate uses a read-only root, drops
all capabilities, adds none, enables no-new-privileges while retaining existing
security options, and uses private PID/IPC
namespaces. Its only additional ephemeral mounts are `/tmp` (256 MiB,
mode 1777, nosuid/nodev) and `/run` (16 MiB, mode 0755, nosuid/nodev/noexec,
owned by the selected UID/GID). Existing binds at `/`, `/tmp` or `/run` refuse
rather than being hidden. Other binds, including all their write and propagation
grants, remain pinned and are compared before and after activation.

This selection is recorded in an immutable version-two operation; older clients
refuse that version. Ordinary previews keep the version-one representation.
Future protected updates require the explicit protected selection and must
observe the same two-entry tmpfs configuration and complete security settings. No
arbitrary tmpfs or generic validation exception is accepted. Shared-writer
refusal and verified snapshot/rehearsal requirements remain unchanged. Website
facts nomination and resource-owner approval are separate operations; a protected
candidate alone establishes neither.

The request uses Docker's legacy `HostConfig.Tmpfs` option map. On
[Moby 29.6.1](https://github.com/moby/moby/blob/docker-v29.6.1/daemon/container/container_unix.go#L381-L422),
the inspect mount-point list and legacy tmpfs map are separate representations.
The exact two-entry option map is always required; top-level `Mounts` may contain
no tmpfs rows or the complete two fixed corroborating rows. Partial, extra or
changed rows refuse. See Docker's [tmpfs option forms](https://docs.docker.com/engine/storage/tmpfs/).

Preview pins the old container/configuration and candidate image. Prepare creates
and inspects a sleeping candidate. Apply observes the exact source stopped,
captures and verifies its console data, rehearses extraction, rechecks the
source, and only then swaps names and starts. Readiness requires the HTTP status
and an actual Rust-front/Node process relationship. This remains hybrid readiness;
the one-employee message, laptop, perf and restart trial is separate acceptance.

## What the office is stopped for

The verified backup needs the office stopped. The archive, its comparison with
the console and the restore rehearsal are one proof about one set of bytes, and
that proof holds only while nothing writes the console. Running the copy while
the office is up would need a frozen view of the data, such as a filesystem
snapshot or a reflink clone taken during a brief stop; the tool has neither.
The `--live-account-writers-fix-forward` plan copies without stopping and its
copy is unverified for that reason.

Preview therefore states the cost. Its `stopped_backup.estimate` gives the
console's entries and bytes, the space the archive and the rehearsal need, and
`bytes_written_while_stopped` and `bytes_read_while_stopped`. A verified update
writes the data twice and reads it back about nineteen times across the console,
the archive and the restored copy, which is why a 27 GB console took about
fourteen minutes. The figures are measured while the office runs; if the
console cannot be measured, `estimate_refusal` gives the code instead.

## Checks before the stop

Apply decides everything it can while the office is still running. After the
candidate, bind, network and shared-writer checks it refuses, without stopping
anything:

- a rehearsal root that is missing, not a directory, reached through a
  symbolic link, not owned by you with mode 0700, not empty, or a view of the
  console or operation storage (`DEPLOYMENT_REHEARSAL_ROOT_REFUSED`; the
  snapshot code says which, for example `SNAPSHOT_REHEARSAL_ROOT_MISSING`);
- a backup destination that already exists or whose parent others can write
  (`DEPLOYMENT_SNAPSHOT_REFUSED`);
- a console with more entries or deeper nesting than the capture accepts
  (`DEPLOYMENT_BACKUP_ESTIMATE_REFUSED`);
- too little free space (`DEPLOYMENT_BACKUP_SPACE_INSUFFICIENT`). `detail`
  lists each filesystem, the copies it will hold, and the bytes required and
  available. The requirement is the estimate plus one sixteenth plus 256 MiB,
  plus a reserve that must still be free once the copies are written
  (`reserveBytes`): one thirty-second of the filesystem's size, at most
  64 GiB. An update is refused before it can be what fills a disk.
  The archive and the rehearsal are added together when they share a
  filesystem. The size of a compressed archive is not known in advance and is
  not part of the requirement.
  Before apply refuses for space, it removes the backups of older updates
  that retention no longer keeps (see "Removing old backups") and measures
  once more. A refusal that remains gives the bytes removed as
  `detail.prunedBytes`. `check-storage` never removes anything.

- data the new image cannot start on (`DEPLOYMENT_DATA_CHECK_REFUSED`: the
  check ran and the new version could not read the data), or a check that
  could not run to its end (`DEPLOYMENT_DATA_CHECK_FAILED`: it ended without
  its report, which says nothing about the data; `detail.cause` says why, for
  example a check that was killed, exit code 137, or an image that cannot run
  its check, exit codes 125 to 127).
  Every apply, with or without a backup, first runs the candidate image's
  `reverie-start --check-data` in a throwaway container: the console data
  mounted read-only, no network, a read-only root, no capabilities and none of
  the office's ports or other mounts. It reads company.json and the image's
  runtime configuration with the code the new office starts with. `detail.problems`
  names each file and the reason. The container is removed afterwards. An image
  without the `org.reverie.website.data-check` label predates the check and is
  updated as before.

`reverie-deployment --root ROOT check-storage [--rehearsal-root DIR]
[--compress-backup | --archive-on-rehearsal-disk]` runs the same storage checks at any time, including before
preview, and changes nothing.

## The laptop image of the new office

A boxed office (`REVERIE_RUNTIME_BACKEND=boxed-docker-v1`) makes every laptop
from the one image its `/etc/reverie/boxed-runtime.json` names as
`workerImageId`. It starts and reads an agent in a laptop through tmux, which
the worker-tools capsule puts under `/opt/reverie-worker-tools`. A laptop image
built without that capsule makes laptops in which no agent can be started, for
every employee. Preview, prepare and apply therefore each refuse such an office
image, before an operation is recorded, before the claim and before any stop:

1. the candidate image's runtime configuration is read through the Engine out
   of a container that is created from the image and never started;
2. the laptop image it names must be on this host and carry the label
   `org.reverie.worker-tools.manifest` (the digest of the capsule manifest),
   which the image builder writes when it copied a verified capsule;
3. `/opt/reverie-worker-tools/bin/tmux -V` is run in a throwaway container of
   the laptop image (no network, read-only root, no capabilities) and must
   answer.

Both containers are removed afterwards. A laptop image that fails 2 or 3 is
refused with `DEPLOYMENT_WORKER_TOOLS_MISSING`; `detail.workerImageId` names it
and `detail.cause` says which step failed. A runtime configuration that names
no laptop image is `DEPLOYMENT_WORKER_TOOLS_UNCONFIRMED`. The running office is
not read or changed by the check. An office that is not boxed makes no laptops
and is not checked. `scripts/build-boxed-worker-image.mts` no longer builds a
laptop image without `--tools` and `--tools-digest`.

The operation directory is
`runtime/update-state/console-deployments/<operation>/` under the installation.
Ordinary apply keeps the archive and extracted rehearsal there. To put the
extraction on a separate filesystem, pass `--rehearsal-root /absolute/private/directory`
to apply. Create it first, for example with `mkdir -m 700`. Any name is
accepted; it does not have to match the operation. Choose a directory outside
worker mounts.

Add `--compress-backup` to stage both the raw tar and its extraction on the
rehearsal disk. Budget for both copies there. The operation directory then
holds `snapshot/console.tar.gz`. Before the swap, the updater reads back the
complete gzip file and compares its decoded length and SHA-256 to the tar
that passed the restore rehearsal. The snapshot receipt records both checksums.
For an ordinary update, capture, restore verification, and compressed publication
each have up to 30 minutes. An explicit initial-operation deadline still limits
the entire update.
The retained-copy workflow still writes its copy under `retained-copy/`.

An image archive can be staged on scratch. Importing it still requires space
in Docker's image storage for new layers. When Docker and the operation directory
share a filesystem, leave room for the image import and the backup together.

### A cutover budget with live backup

`apply --live-backup --rehearsal-root DIR --cutover-budget-seconds 60`
performs the main backup and its rehearsal while the office runs. The
cutover clock starts just before the stop attempt. Forty seconds cover the
stop, stopped-data delta, container swap and candidate readiness. The final
twenty seconds are reserved for recovery of the original office. Both
phases use the original clock for Engine calls and readiness checks.

The running backup can copy recently written files into the base archive.
After the stop, the updater reads those files again and compares them with
the verified extraction. It adds entries that differ to the delta and checks
the final restored tree against the stopped Office.

For a separately provisioned backup disk, add `--archive-on-rehearsal-disk`
to `apply --live-backup` or `await-employee`. Use the same flag and
`--rehearsal-root DIR` with `check-storage` before preparing the rollout.
The selected disk must accommodate both copies and its free-space reserve.
Keep the directory available as durable backup storage. The base archive,
delta archive and removal list go under `DIR/snapshot`, beside the verified
extraction under `DIR/rehearsal`. The operation records the directory identity
and archive paths for recovery and retention.

Before the stop, images that offer `boot-check` also run the real website
with temporary data, a private loopback listener and no host mounts or network
grants. The updater checks the HTTP routes and the Rust-front process tree,
removes the rehearsal container, and records the tested image. A failed boot
rehearsal leaves the original office serving. Live-data compatibility still
uses the data check and backup. The rehearsal cannot prove the outcome of a
later boot with live mounts.

The updater records the rehearsal name and configuration before Docker create.
After an interruption it inspects that same rehearsal and checks its identity
before cleanup. A create or removal with an unconfirmed outcome is never
reissued. The operation can continue from an existing readiness receipt once
Docker confirms the exact rehearsal container is absent.

If the rehearsal is unsettled, status reports `BOOT_REHEARSAL_UNSETTLED` and
the claim stays with that operation. Rollback can reconcile its isolated
container even if backup preflight is unavailable. Once the rehearsal is
closed, rollback can verify the original office is still serving and close
the operation without stopping or starting either office.

The stopped delta runs on a separate worker that holds backup handles only.
If the forward deadline expires while it is blocked, recovery can proceed
while the updater retains the unfinished backup and rehearsal files. Pruning
requires an acknowledged close from the worker.

The updater usually restores only before the candidate's first start. A
release producer can qualify one exact previous image through
`mkBoxedWebsiteImage { compatibleRollbackSource = "sha256:…"; }`. The
immutable candidate label then names that previous image. Qualification
requires evidence that the previous release can resume after completed or
interrupted writes and startup effects from the candidate, using the same
deployment profile, mounts and worker integrations. A boot rehearsal alone
does not qualify the pair.

With that declaration, a verified live backup, a completed isolated boot
rehearsal and a settled start, the bounded updater can stop a candidate that
fails before readiness and restore the original within the reserved recovery
window. This path excludes model GPU relocation and requires Docker restart
policy `no` or `unless-stopped`. The prepared trial starts with restart
policy `no`. After observing readiness, the updater restores a planned
`unless-stopped` policy with one journaled update before publishing the
ready receipt. If the trial fails before readiness, recovery confirms one
short stop and the same stopped process epoch before starting the original.

Compatible boxed images that offer the employee trial require the bounded
live-backup workflow. Before accepting requests or restoring the rest of the
employee viewers, the candidate Office chooses one idle employee with no
open plan move. It attaches that employee's existing viewer and verifies the
live pane and empty composer without sending input. The updater verifies the
proof from the prepared candidate's own Office process and binds it to the
current container boot. A failed or missing proof enters the same bounded
return to the original Office.

A missing acknowledgment blocks further effects, including from a fresh
invocation. Both profiles assume
the deployment service controls lifecycle mutations through the handover.
Manual rollback remains an owner action with its ordinary bounds.
When the deadline expires with an uncertain effect or after the candidate
has started, the operation retains the evidence and reports that recovery
is unconfirmed. The budget can expire with the office still unavailable.
A fresh invocation refuses rollback or retained activation while a bounded
cutover has an unacknowledged Docker mutation. Inspect the operation status
and Docker before attempting another effect.

## Mounts during the backup

The backup proves that its destination is not a view of the console, and that
proof is read from the kernel mount table. The table is read again around every
verification. A mount is compared when its mount point is, lies above, or lies
inside one of the paths the backup uses: the console data root, the directory
holding the archive, a separate rehearsal root, the compressed-backup
directory, `/proc`, and `/nix/store` where the installed tools and their
libraries live. For each such mount the identity, parent, device, root, mount
point and filesystem type must be unchanged, and none may appear or disappear.
A change refuses with `SNAPSHOT_MOUNTS_CHANGED`.

Mounts elsewhere are ignored. Another container starting or exiting, an image
build, or a removable disk no longer fails an update. Mount options are not
part of the comparison because the shared mount parser does not record them;
they were not compared before either.

## When apply fails

If apply fails after it has stopped the office, it starts the original console
again itself. This is the same checked rollback as the `rollback` command: one
journaled attempt, fresh inspection of both containers, the bind and network
checks, and a readiness check before the `restored` receipt. The output keeps
the original failure in `code` and `diagnostic` and adds `sourceRestore`:

- `RESTORED`: the original console is running and answered its readiness
  check. The operation is closed; begin a new preview after fixing the cause.
- `NOT_ATTEMPTED`: no restore request was issued and `sourceRestore.code`
  says why. The office may be stopped. `sourceRestore.command` is the rollback
  command to run once the cause is understood.
- `UNPROVEN`: the one rollback attempt was used and its result could not be
  confirmed. The office may be stopped. `sourceRestore.command` is the same
  rollback command; see below for what it does after an attempt.

For a release without a qualified pair, automatic restore requires the Engine
to show the new console still in the `created` state. Once it has started,
returning to the old code stays the owner's decision
(`DEPLOYMENT_AUTOMATIC_RESTORE_CANDIDATE_STARTED`). A lost
Engine response also stops the restore, because the container may still be
changing (`DEPLOYMENT_AUTOMATIC_RESTORE_OUTCOME_UNKNOWN`). In both cases the
output and `status` name the rollback command.

The Docker Engine can restart while the office is stopped, for example when a
host upgrade restarts `docker.service` during the backup. The check that
follows then fails, typically because the frozen default bridge no longer
exists. Before it restores, apply looks for the signs of a restart: the Engine
socket file it holds is no longer the one at `/run/docker.sock`, or, once the
Engine answers again, the default bridge has another ID. It waits up to five
minutes for the Engine to answer. When either sign is seen, the failure is
reported as `DEPLOYMENT_ENGINE_RESTARTED`, with the original failure beneath
it in `diagnostic.error.finalization` and `detail` saying which signs were
seen (`engineSocketReplaced`, `defaultBridgeRecreated`, `engineAnswered`).
The restore then returns to the original office across the restart, as
described in "After a Docker Engine restart" below, and the output's
`recovery` says that nothing needs fixing: begin a new preview. A response
lost to the restart stops this restore, as any lost response does, unless
nothing can still come of it: the stop was the last effect the update
journaled, and the lost request went through the socket file the Engine has
since replaced, so no daemon can still accept it (each request that changes
something notes the socket file it connected to). Once a rename or the
candidate start was sent, a restarted daemon can show a candidate as `created`
although it ran and was killed, so the return stays the owner's decision. The update itself never continues after a restart.

The decision is journaled as `automatic-restore` before any restore effect and
appears in `status` as `automatic_restore`, with the cause and the outcome.
This behaviour is part of apply and has no switch: a restore only starts the
original container, every journal, container and backup stays in place for
review, and it refuses by itself in the cases above.

After an automatic restore the operation is closed, so `activate-retained` no
longer accepts it. To fix forward with an unverified copy, prepare a fresh
operation and use `activate-retained --stop-running-source`. That command
restores the original console the same way if it fails after its own stop.

The bounded initial rollout (`rollout_initial_website` and
`update_uninstalled_website`) is unchanged. It settles its own failure under
one deadline and does not restore the console.

Rollback addresses only the original retained container identities. It retains
both containers, never bulk-wakes employees and never automatically restores data.
It checks the binds and networks before it journals its one attempt, so a
refusal that is already visible does not use the attempt up. An attempted effect
is not automatically retried after a lost response. After the attempt, running
`rollback OPERATION` again issues no request: when it observes the original
console running under its own name and ready, with the candidate stopped, it
records `restored`; otherwise it refuses with
`DEPLOYMENT_ROLLBACK_ALREADY_ATTEMPTED`. The registered active-operation fence
and private receipts stay available for review.

### An original office that is already running again

An update can stop the office and get no further, for example when the Docker
Engine restarts under it. If the original office is then started again by
someone else (`docker start`, say), `rollback OPERATION` closes the operation
without sending Docker any request that changes a container. It records
`restored` with `"observedExternalStart": true`, the office's new process
(`observedPid`) and its start time (`observedStartedAt`), after observing all
of the following twice, before and after it journals its one attempt:

- the journal shows the stop and nothing after it: no rename, start, `started`,
  `ready`, rollback or handover record;
- the candidate is still `created` under its temporary name, has never run and
  matches the plan;
- the original container, under its own name, has the planned ID, image,
  configuration and mounts, is running, answers its readiness check and shows
  the planned process tree;
- every bind is the file or directory saved at preview, with the same device,
  inode, owner and mode (a bound file the office writes may have another size
  and times; the Engine socket may have been created again, see below);
- every user-defined network of the preview is unchanged (the default bridge
  may have been recreated, see below), except that an employee's bridge the
  office has left since, as when a laptop is removed, is accepted as gone; an
  employee's bridge is known by its `reverie-boxed-api-` name, its employee
  label and the office's alias on it. A bridge the running office has joined
  since, as it does when an employee enters, is accepted only when it passes
  the checks a ready handover applies to it (`networks/worker.rs`) or, when
  its laptop is stopped and the office is its only member, carries an
  employee's bridge name, the employee label as its only label and the
  office's alias. Every other network must match exactly. An office may be on
  up to 64 networks; the bound only keeps each check to a fixed number of
  Engine reads;
- for an office that requests its GPU itself, the newer office's model
  container is absent or stopped.

If the second round fails after the attempt is journaled, a later `rollback`
runs every check again, from the start, and only then writes the same
`restored` receipt with `observedExternalStart`.

Anything else refuses before a record is written, with the code of the
failed check, for example `DEPLOYMENT_CANDIDATE_ALREADY_STARTED`,
`DEPLOYMENT_BIND_CHANGED`, `DEPLOYMENT_NETWORK_CHANGED`,
`DEPLOYMENT_SOURCE_CHANGED`, `DEPLOYMENT_READINESS_UNCONFIRMED`,
`DEPLOYMENT_MODEL_CONTAINER_RUNNING` or
`DEPLOYMENT_EXTERNAL_START_LIFECYCLE_UNCONFIRMED`. Its output is the ordinary
status: `stage: "RESTORED"` and `external_start` with the observed process and
start time. `automatic_restore.outcome` stays `NOT_ATTEMPTED`, because the
apply did not bring the office back. This is part of `rollback` rather than a
command of its own: it is the command `status` and a failed apply already name
for this stage, and it decides from what it observes, as it does after its own
attempt.

A later update takes the claim over from such an operation as from any
restored one. As for a ready predecessor, the default bridge may differ as
described below and checked worker bridges the office joined are carried
forward. While an earlier update still holds the claim and has not ended,
`prepare` refuses with `DEPLOYMENT_PREDECESSOR_NOT_TERMINAL` before it changes
anything:
`detail.operation` and `detail.stage` name that update, and the output's
`rollbackCommand` is the command that closes it. Run it, then run `prepare`
again; the new preview stays valid as long as the office was not restarted in
between. A journal record that a step needs and that does not exist is
reported as `DEPLOYMENT_RECORD_MISSING` with `detail.record` naming it, not as
a general `DEPLOYMENT_IO_UNAVAILABLE`.

### After a Docker Engine restart

Restarting the Engine (a host upgrade restarting `docker.service`, for one)
stops every container and changes two facts frozen at preview, neither of them
a grant. It binds `/run/docker.sock` again, so the socket has a new inode, and
it recreates the built-in `bridge` network under a new ID. A container created
or stopped before the restart still names the old bridge; one started after it
names the new one. A return to the original office (`rollback`, the automatic
restore after a failed apply, and the readiness observation in `status` of a
restored operation) accepts both:

- The Engine socket is captured again with every existing check: the same
  source path and read-only destination, the canonical `/run/docker.sock`
  reached through root-owned directories that no group or other user can
  write, a socket owned by root with the saved device, group and mode. Only
  its inode may differ. Since only root can replace a file there, and every
  Engine request still authenticates its peer as root, the new socket grants
  exactly what the saved one did. A container started after the restart is
  given the new socket, and that is what is compared inside it. Every other
  bind keeps its exact device, inode, owner and mode; the size, times and link
  count of a bound file, which the office changes as it writes it, are not
  compared, neither against the preview nor while the return holds its pins.
- The recreated bridge is accepted when it is the Engine's default bridge
  (`com.docker.network.bridge.default_bridge`) and every setting other than
  its ID and creation time is unchanged. This is the same tolerance a claim
  handover already applies. User-defined networks keep their exact IDs and
  configuration.

Nothing is rewritten: the plan keeps its frozen values. Preview, prepare and
apply keep the exact checks, so an update never continues across a restart;
apply returns to the original office instead (see "When apply fails").

`status` adds `recovery` and `rollbackCommand` when an operation is left at
`STOP_UNCONFIRMED`, `SNAPSHOT_VERIFIED`, `SWAP_UNCONFIRMED`,
`START_UNCONFIRMED` or `ROLLBACK_UNCONFIRMED`, for example after the updater
process itself was killed.

## Removing old backups

Each verified update keeps a full archive in its operation directory and a
full extracted copy in the rehearsal location. For a 24 GB console that is
about 48 GB for every update.

An apply that ends ready removes the copies of older updates itself. It keeps
those of the update now serving and of the one before it, and lists what it
removed and what it kept under `backup_retention` in its output. A removal
that fails is reported there and does not fail the update. The bounded initial
rollout leaves the removal to the next update.

`reverie-deployment --root ROOT prune-deployments` reports what earlier
operations still hold at any time, and with `--apply` removes it. Apply runs
the same code with the default `--keep`, so the rules below hold for both.

The command follows the journaled claim handovers back from the active
operation. It does not list directories or match names. For each operation it
considers only the `snapshot` and `retained-copy` directories inside that
operation, and the `rehearsal` and `snapshot` directories inside a separate
rehearsal root that the operation journaled before writing there. The
rehearsal root itself, anything else in it, the operation journals and both
containers are kept.

An operation's storage is removed only when the operation ended ready, restored
or refused and a later operation took over its claim. The active operation is
always kept. So are the `--keep` most recent operations that hold storage,
counting the active one (default 2), and any operation that did not close.
History stops at the first operation the installation cannot read, and nothing
older is considered. A rehearsal root that has been replaced, or that a newer
operation used again, is not attributed to the older operation.

Apply journals the rehearsal root from this version on. A rehearsal copy made
by an earlier version was not journaled and is not removed; delete it by hand
once the report shows the operation as closed.

Run `reverie-deployment --root ROOT status` to inspect the operation holding
the installation claim. This works after losing the operation ID. A preview
without a claim still needs its explicit ID. An installation with no claim
returns `DEPLOYMENT_NO_ACTIVE_OPERATION`.

Run `reverie-deployment --root ROOT status OPERATION` after a lost response.
The Rust client can read the registered journal while the Docker socket is
unavailable. An outstanding stop attempt, for example, still reports
`STOP_UNCONFIRMED`. If a terminal receipt exists but live verification fails,
`stage` is `READINESS_UNCONFIRMED`, `readiness_failure.recorded_stage` gives
the historical stage, and `readiness_failure.diagnostic.error.code` identifies
the failed check. Reading status never repeats an operation.

`confirm OPERATION` explicitly reinspects the recorded sleeping candidate after
a refused validation. It does not repeat container creation. `activate-retained
OPERATION --accept-unverified-backup` is an explicit owner fix-forward recovery
while the original console is stopped and the checked candidate has never run.
It retains an ordinary archive-mode copy using the installer-selected copy
program, preserves all existing mounts and both containers, and uses the same
checked swap. The copy is not a consistent snapshot: status and the readiness
receipt report `backup_verified: false` / `backupVerified: false`. No recovery
path automatically extracts data onto the live company. Returning to an older
console can fail after newer schema writes; this mode accepts fixing forward.

For a fresh prepared operation, add `--stop-running-source` to that command
to stop the running console before retaining the copy. The deployment tool
checks the original container incarnation, candidate, bind grants and shared
writers before recording and issuing the stop.

The snapshot is a verified copy of the observed stopped console subtree. Other
worker-writable account paths require an explicit writer/consistency disposition;
the shared deployment lock alone does not establish whole-company quiescence.
This source is under qualification and is not an installed deployment claim.

`preview --image sha256:IMAGE_ID --preserve-network-grants
--live-account-writers-fix-forward` explicitly selects a different disposition.
Its version-five private plan lists the exact active writer container IDs,
immutable images, process incarnations and mounts. Only canonical direct
`console/accounts/PROFILE` directory binds qualify; console roots, ancestors,
metadata, aliases and other overlapping writers refuse. Prepare, website STOP,
candidate START and readiness publication recheck that inventory. Employees
receive no stop, start, pause, input, mount or network changes.
Every observed other active host-writable ordinary-data bind or volume is first
matched to its actual mounted inode through an anchored process-root descriptor
and a directory walk that refuses symlinks. A changed source pathname cannot make a
retained console bind appear disjoint. Unprovable bindings refuse. This finite
Docker observation also maps held FD mount IDs through the existing kernel
mount-table parser to compare physical backing paths. Current aliases of the
console, its ancestors or metadata are not disjoint. Nested host mounts under a
writable directory refuse with `DEPLOYMENT_LIVE_ACCOUNT_HOST_MOUNT_UNSUPPORTED`.
This does not certify absence of independent host-process, open-descriptor or
hardlink writers, and never certifies a consistent backup.

Root-owned helpers whose writable mounts are exclusively real cgroup2 directories
may instead earn a separate virtual-filesystem observation. Held source FDs must
actually belong to cgroup2 and have a different filesystem from the ordinary
console. The target's real kernel mount table must match each exact destination,
device and backing root, a visible mount-parent chain and no nested overlay. Process birth, the complete
Engine identity and the exact target mount table are rechecked around the reads.
Missing or contradictory evidence refuses. No process-root permission check is
waived for ordinary data, no cgroup is written, and a cgroup-looking pathname or
root user label cannot select this proof. The three host-cgroup tests run as an
explicit mandatory Rust CI step outside Nix build sandboxes; selection asserts
all three pass and never silently skips an unavailable prerequisite.

Apply first retains an ordinary full console copy while the website and account
writers may be active. This copy is **unverified**; no consistent backup or
automatic data restore is promised. Its receipt and status report
`backupVerified: false`. The preview also reports that code rollback compatibility
is not guaranteed: even a version-one to version-two company publication can
make the retained old console unable to read current data. Both containers and
the live source data remain retained for inspection and fixing forward. Normal
preview/apply and the ordinary rollout skip-backup path retain their writer refusal.

For an already prepared live-account plan, the owner can run
`reverie-deployment --root ROOT apply OPERATION --skip-backup` to omit the live
copy. The same writer, mount and container checks apply, and the previous
console container and live data are retained. The activation receipt records
`backupCreated: false` and `backupVerified: false`. This flag requires a
live-account plan.

Older plan readers refuse version-five effects rather than silently dropping
this disposition.
