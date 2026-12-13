# Capabilities, deployments and credentials

## Check before saying you are blocked

See [Channels and memory](/handbook/memory) for phone wake and polling behavior.

Run `reverie agent capabilities --json` at startup, after grant changes and before reporting blockers. Your connection identifies you.

Allowed still requires task authorization. Unknown means unverified; unavailable means the backend needs attention. Never probe access with a write or bypass refusals by switching identity.

Before self-refresh, brief the account, model, effort, approved artifact and handoff. Verify your plan grant in [Models](/handbook/models). Refresh grants no installation, worker-target changes or owner access.

## Profile your workload

Run this in a private task directory. Replace `./your-program` with the command you want to measure. Inheritance includes the threads and child processes it starts.

```bash
perf record --inherit --all-user --user-callchains --call-graph dwarf,4096 \
  --no-buildid-mmap --no-buildid-cache --no-buildid \
  --mmap-pages 64 --freq 99 --event task-clock:u --max-size 8M \
  --output profile.data -- ./your-program
perf report --stdio --input profile.data
```

Use `--user-callchains` for stacks. Plain `-g` can request kernel call chains and fail. The initial system-wide probes can print permission warnings even when recording succeeds. Check the exit status and verify that the report has samples from your workload. Keep the executable and symbols until the report is complete.

## Board decision requests

See [Board tasks and decisions](/handbook/board) for dates, check-ins and status.

An active owner-created coordinator seat permits decision-card creation. Read `reverie board show --json` to avoid duplicates. Supply **2–10 distinct options**:

```bash
reverie board decision add "Publish the prepared snapshot?" --id snapshot-publication \
  --where boardroom --option "Approve unchanged snapshot" --option "Hold" --option "Reject" \
  --recommend "Approve unchanged snapshot" --reason "Archive and destination checks passed" --json
```

`--recommend` names an option; omit if undecided. `--summary` and `--tradeoff` add context. Repair without duplicating: `reverie board decision update snapshot-publication --option "Approve unchanged snapshot" --option "Hold" --option "Reject" --recommend "Hold" --json`. Verify with `reverie board show --json`. Owner choices execute nothing. Ordinary experts can file triage issues. Recovery/plan grants do not authorize Board decisions.

Keep recommendations, owner choices and execution grants separate.

## Website restart versus redeploy

Restart runs the same image; redeploy installs a different verified image. Neither should stop laptops, provider processes or the broker.

Restart uses `POST /api/system/restart-website`, `{"confirmed":true}`, through your `REVERIE_API_URL`. The owner must list your exact session in broker `maintenanceSessions`; titles/Board access confer nothing. Cooldown: one minute. Reconnect and verify readiness. Global stop-everyone and shutdown remain owner-only; office management grants no host controls.

For `officeUpdate: prepared-v1`, the owner grants one employee five minutes to activate one prepared image via `reverie-deployment await-employee`. From that employee's current laptop, use the exact operation and image ID.

```bash
reverie agent api POST /api/company/office-update --data '{"operation":"OPERATION_ID","image":"sha256:IMAGE_ID","confirmed":true}'
```

`ACCEPTED` records the request. Backup, rehearsal and a brief website interruption follow. Have the operator check status even after a lost reply. Never retry blindly, mount the engine socket or copy owner passwords.

## GitHub credentials

Owners add named GitHub tokens with **Manage PATs** and grant them through **Publication credentials** on the employee profile. Employees can list their grants with `reverie agent credentials list --json` and install a granted name with `reverie agent credentials install "<name>" --json`.

Installed tokens use `$HOME/.config/reverie/credentials/github/<name>.token` in a mode-0700 directory, with mode-0600 files. Capabilities reports names and paths. GitHub enforces the token's actual repository and action scopes.

Pass the private files to GitHub tooling. Keep token values out of URLs, arguments, chat, logs and briefs. Keep existing tokens beside their metadata files.

See [Permissions and preferences](/handbook/permissions), [Power and restarts](/handbook/power), and [Office laptops](/handbook/laptops).
