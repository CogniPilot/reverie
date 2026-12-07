> Current deployments use the Docker-contained runtime described in the
> [README](../README.md) and [runtime boundaries](host-runtime-retirement.md).
> Host broker/model/viewer service commands below are historical migration records.

# Reverie manual

Operator and contributor reference for published images and source development. Start with the
[README](../README.md) for installation and Tailscale access. In the running
office, open **Office → Handbook** for everyday employee and company workflows.

## Published image installation

The [README](../README.md) documents the supported Docker quick start.
Use the same engine, container name and port throughout an installation.
The standalone `setup.sh` stores company data in `NAME-data`, private tool homes
in `NAME-home`, and image history under `REVERIE_ROOT/runtime/setup`.
Its `--version`, `--rollback`, `--name` and `--port` options apply to this layout.

For private GHCR credentials, architectures and detailed prerequisites, see the
[image guide](image.md). Keep provider credentials separate from registry login.

Do not run the standalone installer over a custom bind-mounted company or an
isolated-laptop deployment: its managed named volumes are a different layout.
Preserve the existing mount sources, configuration, profiles and recovery evidence
when recreating a custom container. Use the
[registered Docker deployment workflow](../crates/reverie-deployment/README.md) and
the [agent workstation workflow](#agent-workstations) for coordinated deployments.

### Scratch and shared projects

For a custom engine deployment, grant scratch and project directories with explicit
bind mounts. Select an owner-writable scratch directory and ensure its disk is
mounted. A project bind mount exposes the host files directly; it is not a copy.
Keep the original company data/home mounts and the container UID/GID when updating.
Never mount personal instance data into a development or shared test container.

The source launcher below supports `--scratch`, `--project` and `--force` for
Nix-built development deployments. Those flags are not standalone installer flags.

### Developing Reverie with its own employees

Keep the office on a pinned, tested release. Give employees separate Git worktrees
through explicit project drives. Use `nix develop` for local builds and checks,
with synthetic company data in isolated test deployments. Do not use the live
company database as a test fixture.

Push work through branches and pull requests. CI checks and builds the candidate
without publishing it. After review, publish a GitHub release from a `vX.Y.Z` tag
and include `Reviewed commit: <40-hex commit SHA>` on its own line in the release
notes. The image workflow verifies that the tag points to that commit before
building, testing and publishing `X.Y.Z`, `X.Y` and `latest` to GHCR. It also
attaches `setup.sh` and the offline installation bundle to the release. Pushing a
tag alone does not publish an image.

Promote that version through a controlled update retaining data, mounts and rollback.
Coordinate server/worker compatibility when changing laptop images. A writable
source mount does not automatically deploy edits to the running office.

## Build from source with Nix (development)

The image and voice workflows reuse the Nix store through
`nix-community/cache-nix-action`, backed by GitHub Actions cache storage. Only
main saves caches; pull requests restore the accessible main cache without
creating large copies scoped to each PR. Before saving, garbage collection
targets an 8 GiB image store or a 4 GiB voice store, retaining rooted application
and development outputs. These are collection targets, not hard limits: rooted
closures cannot be removed. The image transport tar is uploaded as an artifact
and is not kept as a cache root.

Nix still runs the complete acceptance checks for changed inputs. The console
depends on its web source and explicit Python, skill and test fixtures; unrelated
documentation or workflow changes reuse its checked output. GitHub's cache is
available to workflows, while local builds reuse the workstation's own Nix store.

### Building without the test suites, and running them separately

By default every package runs its test suite inside its own build, so
`nix build .#dockerImage` builds and tests everything the image contains. One
argument, `runChecks`, selects the same recipes without their test phases.
`nix/build-policy.nix` owns what it changes.

```bash
# The same package names, without test phases.
nix build .#unchecked.dockerImage
nix build .#unchecked.workerImage
nix build .#unchecked.workerClientCapsule
nix build .#unchecked.docker-leaf-writer-helper-image
nix build .#unchecked.deployment

# Every suite those builds skipped, as separate builds side by side.
nix build .#checks.x86_64-linux.deployPathSuites --keep-going --print-build-logs
```

`lib.mkContainerGpuImage`, `lib.mkBoxedWebsiteImage`, `lib.workerDockerImage`,
`lib.workerDockerImageProvenance` and `lib.workerChildImageAnnex` accept
`runChecks = false` for the same purpose. The argument selects each function's
default inputs. An image you pass in, such as `baseImage`, keeps the variant it
was built with, so give the argument to every call in the chain.

The suites run in the same Nix build sandbox as before. `--keep-going` builds
every suite that can still be built and names each one that failed. Inside a
suite, the console runs every batch and lists each failed command at the end,
and a Rust package runs every test binary. `nix flake check --keep-going` runs
the same suites together with the flake's other checks.

A checked build and an unchecked build of the same source are different
derivations. The office and laptop images contain the store paths of the
packages inside them, so the two variants never share an image ID. Use one
variant for every image whose ID a deployment records. The unchecked build
does not show that the suites pass: run `deployPathSuites` on the same commit
before you treat an image as released.

Reverie does not require NixOS or changes to a personal host configuration.
The flake provides the application, tools and launchers. The native service runs
as your user; container mode uses an existing container engine. Privileged host
cleanup and its service adapters are separate, opt-in features, never prerequisites
for starting the website or agents. Unsupported optional host features stay
unavailable rather than adding host configuration during ordinary startup.

From a clone, start the default Docker deployment with:

~~~bash
nix run .#start
~~~

Optional [HTTPS laptop previews](laptop-previews.md) run as a separate
Nix-built host service with a dedicated wildcard domain. The owner opens selected
laptop ports from **Office → Laptop previews**; no ports are exposed by default.

This builds the current flake image and creates an editable ~/reverie/deployment.json
only on first run. Company state and provider logins live under
~/reverie/companies/default; working projects live in ~/reverie/workspace.
~/reverie/scratch is the default scratch drive. To select a directory on another
disk at launch, use:

```bash
nix run .#start -- --scratch /path/to/scratch
```

The launcher creates the directory if needed, mounts it at `/scratch`, uses it
for image-build temporaries and saves the path in `deployment.json`. Later starts
reuse that path without repeating `--scratch`. The disk must already be mounted
and writable by your user. This selects a path; it does not mount a disk or move
existing scratch files. To change the scratch path of an existing ordinary
deployment, stop it and add `--force --scratch /new/path`.

You can also point the default scratch directory at an owner-selected symlink.
You can edit the validated paths, port, container name,
memory limit and process limit in deployment.json. Existing containers are retained;
the launcher refuses mismatched settings rather than silently replacing them.
See [existing-install recovery](#recover-from-an-existing-install) below.

The optional `adminPhoneWake` boolean in `deployment.json` defaults to `false`.
Set it to `true` to enable automatic Admin Harness channel replies under the existing
phone and membership policies. Existing deployments apply the selected startup setting
through their normal reviewed update workflow; a Docker restart alone does not change
container environment. See [runtime configuration](runtime-configuration.md).

Source code, host configuration and host update requests are not exposed by default.
To explicitly expose a chosen project on the first launch:

~~~bash
nix run .#start -- --source /absolute/path/to/project
~~~

The ordinary workspace is /reverie_workspace. To explicitly grant a project and
add a link to it from that workspace:

~~~bash
nix run .#start -- --project reverie=/absolute/path/to/reverie
~~~

This mounts only the selected directory at /projects/reverie and creates
/reverie_workspace/reverie pointing to it. No source checkout is mounted by default.
This is a writable bind mount, not a copy: edits in the container change the same
files in the host checkout.
A link alone cannot expose host files through Docker; the explicit mount grants
access. Removing the link does not revoke the mount; recreate the container without
that project grant to revoke access. The older --source option mounts its selected
project at /workspace without changing the default working directory.
Add --allow-updates only when you also configure the owner-controlled host updater;
this exposes only its request directory, not a Docker socket or host configuration.
Use --root /absolute/path to select another contained deployment directory.

### Isolated laptop broker

The isolated laptop broker has a separate owner-only service installer. Select
the private configuration prepared by `nix run .#isolate -- prepare`, then run:

```bash
broker_config="$HOME/reverie/runtime/worker-isolation/broker.json"
nix run .#worker-service -- --config "$broker_config" check
nix run .#worker-service -- --config "$broker_config" install
nix run .#worker-service -- --config "$broker_config" start
```

The installer requires a supported local Linux engine with bounded admission
policies, pins its Nix closure, and installs without starting the broker or
waking employees. The explicit `start` command starts the broker; employee stop
and vacation choices still apply. See [service setup](services.md) for boot
and login behavior, container controls and platform limits. This setup does not
require a personal NixOS repository or host rebuild.

The host broker's GC root is `~/reverie/runtime/services/worker-broker/root`.
Set `REVERIE_ROOT` to select a different durable Reverie root. Existing service
installations need a coordinated migration of their recorded roots; these defaults
do not move live state.

### Recover from an existing install

To replace an old **stopped** website container with the current build and settings:

```bash
nix run .#start -- --force
```

`-f` is an alias for `--force`. It builds and loads the image before removing the
old container, retains mounted data and volumes, and recreates the website using
`deployment.json` and the arguments supplied now. Files stored only in the old
container's writable layer are discarded. Existing project mounts are not copied
automatically; include the grants you want, for example:

```bash
nix run .#start -- --force --scratch /path/to/scratch --project reverie="$HOME/git/reverie"
```

That exposes the checkout at `/projects/reverie` and links it from
`/reverie_workspace/reverie`. Use `--source "$HOME/git/reverie"` instead if you
want the older `/workspace` mount. On later launches without `--force`, repeat the
same project/source/update arguments to reuse the container.

Use the same Docker context, ordinary host user and `--root` (or `REVERIE_ROOT`)
as the original deployment. Keep `deployment.json` when retaining a company;
`--force` does not reset accounts or credentials. It recreates missing first-run
directories, but cannot recover deleted data or restore a disconnected disk.
It refuses a running container: use the owner's **Stop Reverie** action first so
agents and laptops stop too. Isolated-worker and optional website runtimes keep
their existing coordinated update workflows; `--force` does not replace those.

For other startup errors:

- **“Existing container differs from this deployment”** means its recorded settings
  do not match this launch. Repeat the original arguments to reuse it, or use
  `--force` after stopping it to apply the new settings.
- **A missing bind-mount source**, such as `scratch/agents`, prevents an existing
  container from starting. Check `docker inspect CONTAINER` and restore any missing
  disk or symlink target first. Restore company data, provider homes and projects
  from durable storage or backup before launching if you need the old company.
- **“Port is already allocated” / “address already in use”** means another website
  owns the configured port. Stop the old deployment or select an unused port in
  `deployment.json`. For a previous native installation, use `reverie service status`
  and `reverie service uninstall`; uninstall preserves its data. Review any separately
  installed container supervisor, such as `reverie.service`, before retiring it so
  it cannot restart the old website. See [service controls](services.md).

There is no need to delete `~/reverie`, remove volumes, prune Docker globally or
garbage-collect Nix to resolve an existing-container conflict. Existing isolated
deployments use the paired [prepare/activate workflow](#agent-workstations).

## Agent workstations

### Delegate stuck-agent recovery

The owner can grant **Recover employees** for viewer reconnects, **Move own plan**
for self transfers, or **Manage team plans** for colleague transfers and recovery
of existing transfer journals. **Manage office attendance and restarts** separately
controls entry, exit and same-recipe restarts. Titles confer none of these grants.

Delegated viewer and forced-transfer recovery requires compatible website, broker
and laptop CLI versions plus an explicitly prepared private recovery connection.
On the owner host, select the existing private broker configuration:

```bash
nix run .#worker-service -- --config "$broker_config" prepare-recovery-auth
```

This creates a private, purpose-specific issuer and durable replay ledger beside
the console's canonical data. It grants no employee permissions and starts or
restarts nothing. Load it through the normal coordinated broker transport upgrade;
preparation alone does not change already-open office connections. Never mount
these files into laptops or a shared development container. Missing, changed or
partially prepared state refuses delegated recovery; do not delete a pending
ledger update or retained history to bypass a refusal. Set the grants in the
employee profile, then use `reverie agent capabilities --json` and the
[recovery handbook](../apps/web/src/web/public/handbook/recovery.md) for commands.

Viewer recovery attaches to the existing provider. Forced transfers can interrupt
active work and require a truthful caller handoff and stable operation ID. Inspect
the same journal after an unconfirmed reply; recovery never treats HTTP success as
proof of chat acceptance or clears unknown deliveries blindly.

### Request a runtime refresh with an older laptop CLI

Check `reverie agent plan-move request --help` before using `--restart`: updating
the website does not update installed laptop CLIs. An older CLI can request through
its existing agent context after the website supports refresh. This remains
self-only and requires the current Move own plan or Manage team plans grant,
the current account, one-time expert approval and a safe handoff. Substitute the
actual employee, account and stable request IDs:

```bash
node --input-type=module <<'JS'
import {httpRequest,resolveAgentContext} from '/opt/reverie/console/dist/cli-agent.js';
const ctx=resolveAgentContext(),id='STABLE_REQUEST_ID';
console.log(JSON.stringify({id}));
const r=await httpRequest(ctx,{method:'POST',path:'/api/plans/agent-requests',body:{id,employeeId:'OWN_EMPLOYEE_ID',sessionId:ctx.selfId,toAccount:'CURRENT_ACCOUNT_ID',purpose:'runtime-refresh'}});
if(!r.json?.success)throw Error('Refresh request refused; inspect before retrying');
console.log(JSON.stringify(r.json.data));
JS
```

Then use the existing approve command. Keep your own office connection; this
fallback supplies no owner cookie, borrowed identity, extra grant or worker-image
installation. Inspect the existing request after an unconfirmed response.

For a deployment running autonomous agents, use a separate worker container for
each employee. Think of these as the experts' office laptops: each has its own
running tools, private home and restart boundary. Explicit project mounts are
shared drives; the console is separate office infrastructure.

Each employee name must be unique within its company, including names that
normalize to the same spelling or case-directory component. New employees use
name-based case folders, such as `cases/expert-alex`. Hiring refuses an existing
folder or symlink instead of adopting its contents. Changing a display name
preserves the saved working directory; existing role- or ID-based folders require
an explicit migration.

For an isolated deployment, the broker binds its configured mount sources into
the admission policy. Editing the mount JSON alone cannot relocate a shared
directory. The owner-host commands `prepare-mount-relocation` and
`apply-mount-relocation` support a same-filesystem directory rename while the
website, laptops and broker are stopped and task leases are released. Preparation
uses a private selection JSON containing exactly `oldSource` and `newSource`; the
destination must be absent. After preparation, rename the original directory and
place an exact absolute compatibility symlink at its old path. Apply requires the
returned plan SHA-256 and verifies the original directory identity, stopped fleet,
leases, configuration and retained journals before changing the source binding.
It never starts a laptop, copies files, deletes old paths or changes private homes.
An interrupted attempt stays fenced for owner review. Keep the compatibility link
until all website/laptop definitions and saved working directories use the new
location; a historical log mentioning the old path does not by itself require it.

Worker images include Nix with an independent writable store and database for
each laptop. For example, `nix profile install nixpkgs#openssh` installs an SSH
client, and `nix develop` works in a mounted project. The `nixpkgs` registry follows
the release's flake lock. Profiles are on the laptop's private home drive; its
store and database are under its private durable state directory
(`stateRoot/employees/<employeeId>/nix`) and survive container replacement and
plan changes. Session IDs identify terminal connections; permanent employee IDs
identify laptop data. Build caches,
temporary files and downloads stay on scratch. Existing scratch-backed stores
require an explicit offline copy; the broker refuses an empty replacement.
See [the staged Nix storage migration](worker-nix-migration.md) for inventory,
broker activation prerequisites, per-laptop checkpoints and rollback.
An unprivileged, networkless helper seeds and updates the store from the immutable
image before starting the laptop. It preserves installed packages and roots the
image's runtime so ordinary garbage collection cannot remove it. The host's Nix
daemon, database and store are never mounted into the laptop. Nix builds use the
laptop container as their isolation boundary, with one build job and four cores
by default; the host's Nix sandbox configuration is unchanged.

Nix builds both images and the host broker. CPU is uncapped by default: an idle
laptop lends its capacity to a busy one. The default MVP admits laptops against
an owner-sized memory budget, with a 4 GiB hard ceiling per laptop and no swap.
The console has its own 8 GiB ceiling; the host retains additional headroom.
Use `prepare --budget-mode pool` with the NixOS module for a shared memory pool
with reclaim pressure and a hard aggregate ceiling, allowing idle laptops to lend memory too. Each workstation has an init process and a hard task limit
(threads count), so orphaned or runaway tools cannot fill the console's process
table. Optional per-worker CPU and memory caps remain available.

In admission mode, optional employee soft-memory and swap policies supplement
the hard ceilings and admission budget. A soft limit controls reclaim pressure;
it does not expand the pool or remove a hard cap. The root helper requires its
separate supported host installation before these policies can be applied.
The [owner operations architecture](owner-operations.md) describes the target
GUI/API workflow and the remaining installation and rollout gaps.

Prepare a migration of the current bind-mounted Docker deployment with:

```bash
nix run .#isolate -- prepare
```

This builds and scans matching server and worker images and writes an owner-only
configuration at `~/reverie/runtime/worker-isolation/broker.json`. The default
admission mode starts an ordinary owner user service without administrator activation.
Pooled mode also writes `nixos.nix`: include it in the host configuration and activate
it normally first. Then run:

```bash
nix run .#isolate -- activate
```

Activation verifies the enforced host budget and broker before stopping anything,
backs up private state, preserves mounts, accounts and vacation choices, and
retains the previous stopped container for rollback. Only experts already marked
as desired-running and not on vacation are eligible to resume. An absent broker
or host resource budget fails closed; agents never fall back into the console.
Later image changes use this paired preparation/activation workflow too.

Laptops keep their terminal programs running through website restarts. Reconnecting
attaches to the same terminal; it does not launch the command again. A host-side
watchdog stops all laptop containers after **10 minutes without a reachable office
API**. Its outage timestamp survives broker restarts. Once the API returns, the
normal desired-running and vacation rules apply again.

The gear beside your name opens quick Office navigation. Its adjacent owner-only power button offers three actions, each requiring confirmation. The inherited console preferences are under **Terminal settings**:

- **Stop Reverie** stops all agents and laptops before stopping the website.
- **Stop all agents** stops laptops and keeps the website open.
- **Restart website** keeps laptop programs running; chat briefly goes offline.

Stop actions record intentional employee stops before executing them. Maintenance
restarts leave running intent alone. Only the owner may stop everyone. An owner
may explicitly grant a maintainer session with `prepare --maintainer-session UUID`;
that agent may call `POST /api/system/restart-website` with `{ "confirmed": true }`.
The host checks the fixed caller identity, permits only website restart, and limits
restarts to one per minute. A title grants no restart or shutdown permission.

The host broker grants fixed mounts and accepts only worker execution requests;
neither the console nor workers receive the engine socket. Workers cannot reach
the broker socket. The console's private company state is not mounted into laptops. Only selected provider
accounts and explicit project drives are mounted. Each laptop has its own internet
bridge, private home and labelled scratch directory; there is no peer laptop LAN.
The office HTTP connection fixes caller identity and retains existing API permissions.
Automatic scratch pruning is deferred; use leased workspaces and save a handoff
before releasing disposable task data. Project mounts retain their current trust model: sharing a writable directory still permits edits to its files. Use
separate Git worktrees for concurrent source changes. Resource isolation is not a
promise that shared writable files are protected from another expert.

## Optional Linux perf profiling

If you want to use `perf`, check the host's performance-counter policy:

```bash
cat /proc/sys/kernel/perf_event_paranoid
```

`1` permits per-process profiling, including kernel events; `2` permits
user-space per-process profiling. These settings apply to the host kernel used
by the laptops. See the [kernel's perf permissions guide](https://docs.kernel.org/admin-guide/perf-security.html).

On NixOS, declare this in your own host configuration and activate it normally:

```nix
boot.kernel.sysctl."kernel.perf_event_paranoid" = 1;
```

On other Linux hosts, an administrator can apply it once and persist it for boot:

```bash
sudo sysctl -w kernel.perf_event_paranoid=1
echo 'kernel.perf_event_paranoid = 1' | sudo tee /etc/sysctl.d/90-reverie-perf.conf
```

This is optional host setup; Reverie does not change the host setting at startup.
Container profiling also needs `perf` installed and a container syscall policy
that permits `perf_event_open`. Every laptop the office creates has both: the
laptop image carries `perf`, and the office image carries the per-task profile
it gives each new laptop ([per-task perf policy](worker-task-perf.md)). A laptop
created before the office image carried that profile gains it when it is next
rebuilt; no laptop is restarted for it. No per-run `sudo` is needed.

## Office handbook

Open **Office → Handbook** from the nameplate gear, or `/handbook`, for searchable
pages shared by humans and agents. Start with [Getting started](../apps/web/src/web/public/handbook/getting-started.md),
then use the short guides for [profiles](../apps/web/src/web/public/handbook/profiles.md),
[plans](../apps/web/src/web/public/handbook/models.md),
[files and scratch](../apps/web/src/web/public/handbook/work.md),
[recovery](../apps/web/src/web/public/handbook/recovery.md) and
[optional plugins](../apps/web/src/web/public/handbook/plugins.md).
The same packaged Markdown is available through
`GET /api/handbook` and `GET /api/handbook/:slug` using the normal scoped office API.
Expert context includes these lookup pointers and the current recovery grant.
The handbook explains procedures; it does not grant permissions. Source pages live
in `apps/web/src/web/public/handbook/` and ship in the native flake package.

For room attachments, `reverie agent chat read --room ROOM` prints authenticated
API links. Download with `reverie agent chat fetch ROOM FILE_ID --output NAME`;
the output must be a new filename in the current directory. See the
[bounded attachment CLI guide](../apps/web/docs/chat-attachment-cli.md) for size/deadline
options and refusal behavior. This does not grant room or filesystem access.

Company preference checkboxes save each field immediately with confirmation or an
error. This includes Sleep, Dream and explicit recovery/plan grants; a failed or
unconfirmed request cannot silently appear saved. Older deployments with a
Save preferences button still require that button until updated.

## Access over Tailscale

Install and sign in to [Tailscale](https://tailscale.com/download/) on the host and
on devices that need access. Keep Reverie listening at `http://127.0.0.1:3000`,
then run on the host:

~~~bash
sudo tailscale serve --bg --https=443 http://127.0.0.1:3000
tailscale serve status
~~~

Open the HTTPS address printed by Serve, such as
`https://your-machine.your-tailnet.ts.net`. Port 443 needs no port suffix. Serve
manages HTTPS and background mode survives host restarts; enable tailnet HTTPS
certificates if Tailscale prompts you. Sign in with your Reverie owner account.
Access remains limited to devices and people permitted by your Tailscale policy.
See the [Tailscale Serve documentation](https://tailscale.com/docs/reference/tailscale-cli/serve).

If port 443 already serves another app, review `tailscale serve status` before
replacing it. To deliberately discard all old Serve/Funnel routes, run
`sudo tailscale serve reset`, then run the Serve command above. To keep other apps,
choose an unused HTTPS port instead and include it in the address.

For embassies, enter this same HTTPS origin in **Embassies → Invite a company →
Shareable HTTPS address**. The other company must be able to reach this host through
Tailscale, using a permitted tailnet membership or shared device. An invitation
still requires explicit pairing approval; it does not grant company administration.
Serve is private to Tailscale; public internet hosting through Funnel is a separate
choice.

## Code and instance data

Keep the clone shareable. REVERIE_ROOT defaults to ~/reverie; setting it selects another
contained deployment root. The default layout is:

~~~text
~/git/reverie/                         source checkout
~/reverie/deployment.json              editable deployment settings
~/reverie/companies/default/data/      console, identity and memory state
~/reverie/companies/default/home/      agent tool settings and provider logins
~/reverie/workspace/                   working projects and cases
~/reverie/runtime/                     host helpers, controls and engine state
~/reverie/scratch/                     scratch drive (directory or owner-selected mount)
~~~


Copy `examples/shared.json` to the chosen instance's `config/instance.json`,
then set its identity, initial commitments, persona and data directory. Relative
paths resolve against the configuration file. Missing or invalid explicit config
fails rather than selecting another instance. Generic defaults do not inspect the
original persona's caches or history. Keep private directories
mode 0700 and credentials outside the repository and image.

The shared deployment gets its own configuration, data, credentials and sessions.
Mount only the selected instance. Copy reviewed project findings into it; never
mount a personal memory database or raw chat/transcript directories into a shared
container. A hidden DM or an addressed public message is not an isolation boundary.

A model switch retains the same memory database, self-model, plan, lifecycle ballots
and skill access. Save a compact task handoff before switching. Recent remembered
exchanges are bounded using the selected model's context/output limits and prompt
occupancy, with space reserved for tools. The portable byte estimate is conservative;
provider tokenizers and the harness still enforce the final context window.

## Reverie container

The Nix-built image contains the console and memory runtime. Provider CLIs are
installed on first start into persistent private tool storage; they are not
distributed in the image. Native and container installations use the same pinned
installer. Provider sign-in and company state survive container replacement.
Each image selects its own pinned Codex release under the persistent tools directory.
This lets retained workers keep using their installed release when a newer website
or worker image starts. An employee adopts a new client when it starts on an
updated worker image. The signed-in provider account determines available models.
Managed sessions wait for their provider installation to finish before launching,
and suppress the provider's automatic update prompt. To retry an installation
after a network failure, run `reverie-install-clis` in a Reverie terminal.

Open **Company → People +** or **Hire** to choose an expert's role, customize
their profile and review the hire. Choose a provider plan or local model profile;
model and effort use its defaults. Change Plan, Harness, Model and Effort later
from the expert's runtime settings. Each expert has a persistent identity and
memory. Choose an illustrated avatar, upload a photo, or use initials.
Explicit permissions control orchestration independently of organizational titles.
Drag an expert onto another plan to request a move, including between Codex and
Claude. The destination selects its native harness; changing providers uses that
provider's model and effort defaults. The expert prepares a handoff and approves
the request before the replacement starts. Replacement metadata is reserved,
the source's cleanup is verified, then the replacement starts and is checked
before receiving the handoff. The two runtimes never share a writable home concurrently.

Grant **Move own plan** or **Manage team plans** on an employee's Company card
or during hiring. A CTO with Manage team plans can read team plan usage and request
moves for other experts; a title alone grants no permission. From an authenticated
expert session, use `reverie plans --json` for account IDs, then
`reverie agent plan-move request <account-id> [--employee <employee-id>]`.
The affected expert still supplies its own handoff and runs the approval command.
These permissions grant no account login, account deletion or general session creation.
They default off and currently apply to single-company deployments; multi-user
account delegation remains disabled.

An authorized Codex or Claude expert can request a fresh runtime on its current
account with `reverie agent plan-move request <current-account-id> --restart`.
It still prepares a handoff and approves the one-time request. The explicit
refresh preserves the selected account, harness, model, effort, permission policy
and working directory, while starting a fresh provider conversation and session
binding. Changed settings or grants invalidate the request. Ordinary same-account
moves remain refused. This does not install packages, change the worker image
target, wake vacationing experts, or support Hands/custom harnesses.
Older laptop CLIs need the scoped API bootstrap in the Models handbook; a website
update alone does not add their `--restart` parser.

The Rust Kokoro service uses eSpeak NG for phonemes and ONNX Runtime for speech synthesis.
The web launcher starts it in the background; its pinned, checksum-verified models
are downloaded on first start into the instance's `data/voice/kokoro` directory.
Once ready, its voices appear in **Expert profile → Voice**, with **Play sample**
to preview them. A saved choice applies across devices and remains independent
of pronouns. Models and saved selections survive image updates.
Set `REVERIE_KOKORO_ENABLED=0` to disable the bundled service, or set
`REVERIE_KOKORO_URL` to use an existing compatible service. For a standalone native
service, run `nix run .#kokoro`; it listens only on `127.0.0.1:8091`.

Nightly research is owner-configured, normally 60 minutes per employee, with an
IANA timezone and morning coordinator briefing. Each cycle runs real tools in a separate
session/workspace, with persisted launch ownership and deadline enforcement.
Restart recovery never blindly repeats uncertain work. Reports and failures appear
in Company; imagination and unverified findings remain hypotheses. Existing private
memory and personal reflection retain their separate storage and lifecycle.

See [setup and operations](setup.md) for recovery, source mounts, reproducible
image updates and optional development-container workflows.

[Optional chat plugins](chat-plugins.md) add owner-enabled shared LaTeX tools and
explicit local Python/Pyright and Modelica/Rumoca snippet assistance. They default
off; language servers are separate optional packages and never run user code.

## Native adapter and memory skill

From an environment where this package and OpenCode are installed:

```bash
reverie-opencode --install /path/to/runtime \
  --instance /path/to/instance/config/instance.json --model provider/model
```

The installer copies the memory skill into `.agents/skills`, `.claude/skills` and
`.opencode/skills`, and records the explicit instance path in bridge metadata.
Read [reverie-memory](../crates/reverie-admin-memory/opencode-assets/skills/reverie-memory/SKILL.md) for the portable lookup/write
workflow. Use concise, verified project handoffs with source receipts. Private
notes stay private; dream ideas are unverified hypotheses until checked.

Runtime rules, current identity, core-value votes, vacation and publication proposals
remain readable. Existing personal self-models survive installation and model changes.
Full dream narratives are temporary; only bounded summaries and candidate ideas are
retained. Normal conversation/memory writes do not train or change model weights.

## Runtime selection and recovery

The [reverie-runtime skill](../crates/reverie-admin-memory/opencode-assets/skills/reverie-runtime/SKILL.md) covers Reverie backend
handoffs. Configure `examples/runtime-policy.json` outside the repository, with
actual enabled model IDs and a verified adopted case. The generic image installs
`reverie-backend`; configure Reverie's per-mode commands to `reverie-backend opencode`,
`reverie-backend codex` or `reverie-backend claude` after installing and signing in the
corresponding CLI. This wrapper reads the session's actual model setting and passes
it to the CLI; it does not infer model IDs from display names. Install a dedicated
instance workspace before launching an agent runtime. `reverie-runtime switch` and
`reboot` save a handoff and provision a candidate via Reverie's API. Verification,
role transfer and activation precede closing the original session. The Python
`watch` command provisions a local fallback after abnormal exits, with bounded
retries. It does not treat idle, clean exit, approval dialogs or deliberate removal
as reasons to keep spawning. This is not enabled automatically on existing agents.

The current native adapter automatically records OpenCode turns. Other CLI
adapters can use the same memory and handoff skill, but full automatic recording
and uninterrupted chat-role transfer still need integration. Reverie currently
reserves appointing a room coordinator for the owner; this code respects that gate.
Keep the watcher and its authority-bearing state outside writable agent mounts.

Model weights remain fixed. There is no nightly backpropagation or automatic
fine-tuning. Reflection and dreaming write external agent memory. The former standalone
training and adapter-swap utilities have been retired.

## Agent context preparation

Use `reverie-context --instance /path/to/instance.json` from the installed
runtime to read an instance's identity, plan and continuity guidance.
The command defaults to shared work context. Select `--channel private`
inside a private conversation. It reads existing memory and history in place.
If an older generated workspace instruction uses the Python module command,
use `reverie-context` with the same instance and limits. The OpenCode workspace
installer writes the updated command when it refreshes the workspace.

An owner-appointed coordinator with explicit orchestration permission curates each
worker's short-term context: task, acceptance checks, constraints,
verified findings with sources, relevant files/tools and targeted memory queries.
Use [reverie-context](../crates/reverie-admin-memory/opencode-assets/skills/reverie-context/SKILL.md) and `reverie_tools` action `brief`.
The builder budgets against model context/output limits and occupied prompt space,
preserves complete required instructions, and reports omitted optional items. If the
essentials do not fit, split or shorten the task. It never injects private histories
or entire long-term stores. The coordinator improves selection from worker feedback; model
quality and available evidence still limit how good a brief can be.

## Local GPU keep-alive

The Nix host local-model launcher keeps its build root under
`~/reverie/runtime/local-model/runtime` and native model controls and API key under
`~/reverie/runtime/local-model/control`. `REVERIE_ROOT` selects another durable root.
Container inference continues to use the container's explicitly selected control
mount. Updating these defaults does not move existing keys or live sockets.

Users can select an OpenAI-compatible local GPU server, model ID, context limits and
fallback profile. Set the provider/model ID explicitly, for example `local_agent/MODEL_ID`. Model weights are installed/served by
the operator; this package does not download weights or allocate a GPU automatically.
A server may run on the host GPU or an authorized remote GPU. From a container, use
a reachable scoped endpoint instead of assuming `127.0.0.1` reaches the host.

Install the selected provider into a dedicated runtime workspace:

```bash
reverie-opencode --install /path/to/runtime --instance /path/to/config/instance.json \
  --model local_agent/MODEL_ID \
  --api-base http://MODEL_HOST:8080/v1 --context-window 32768 --output-tokens 4096
reverie-runtime --policy /path/to/config/runtime-policy.json local-health
reverie-runtime --policy /path/to/config/runtime-policy.json watch
```

Configure `keep_alive` in the external policy using `examples/runtime-policy.json`:
`model_api_url` must match that provider's endpoint and `model_id` its model.
`api_key_env` optionally names a credential environment variable; credentials are
never copied into the image or policy. `poll_seconds`, `probe_timeout_seconds` and
`max_recoveries` bound monitoring and recovery. The lightweight Python watcher probes
the model catalogue before creating a fallback; an unavailable/unregistered model
blocks creation without spending the restart budget. A catalogue entry is a preflight
check, not proof that inference/GPU allocation will succeed.

The local recovery agent reads the saved identity/plan/handoff, checks actual provider
usage and availability, then requests an enabled stronger model or continues locally.
It must inspect real usage responses; an enabled profile alone proves no remaining
subscription capacity. Recovery currently creates a candidate: verified memory/chat
handoff and activation still precede closing the old session. Provisioning the GPU
server at boot and running the watcher as a supervised service are operator setup.
The watcher never restarts the host machine or overrides an owner pause/stop.

## Task cleanup

The native `nix develop` shell defaults `REVERIE_LEASE_DIR` to
`${REVERIE_ROOT:-$HOME/reverie}/runtime/leases`, retaining an explicit override.
All launchers and cleanup tools sharing a workspace must select the same registry.

Scratch directories can stay on separate drives. For native tasks, select the
location with `reverie-workspaces --root /path/on/drive create TASK`; set `TMPDIR`
and compiler cache variables per task as needed.

The optional development container accepts any number of additional scratch mounts:

```bash
scripts/reverie-container --scratch-mount /path/on/drive2 /scratch2 --scratch-mount /path/on/drive3 /scratch3 up
```

Sources must already exist. Destinations are `/scratch2`, `/scratch3`, and so on.
The default `/scratch` location still uses `REVERIE_WORKSPACE`. Reusing a container
requires exactly the same image and mounts; choose a new container name after a
mount change. The launcher does not mount physical drives or pool their storage.

Task scratch is owned separately from source, private data and shared caches:

```bash
reverie-workspaces create compiler-check
reverie-workspaces run compiler-check -- command-for-this-task
reverie-workspaces finish compiler-check --handoff 'Verified project handoff receipt'
reverie-workspaces clean compiler-check
reverie-workspaces clean compiler-check --apply
```

`clean` previews by default. The admin can apply cleanup after a task is complete,
its handoff is saved and its lease is released. A live lease blocks cleanup; source
checkouts, unowned roots and symlink task roots are refused. A symlink inside scratch
is removed without following it. Failed/unfinished work, project repositories,
memories and shared caches are not part of this cleanup. This is a task-level tool;
it does not perform global Docker/Podman pruning or run a nightly scheduler.

For separate root-controlled dry-run cleanup observations, see
[disk cleanup](disk-cleanup.md) and the opt-in, reboot-persistent
[NixOS module](disk-cleanup-nixos.md). Production live cleanup remains
unqualified.

## Validation

Run the Rust workspace gate and OpenCode plugin tests in the pinned environment.
Use a task-specific Cargo target directory. Custody-sensitive fixtures manage
their own trusted directories.

```bash
nix develop --command cargo xtask verify
nix develop --command nix shell .#reverie.runtime.adminMemory --command node --test tests/test_opencode_plugin*.mjs
```

Tests cover memory, reflection, dreams, deliberate values, scope isolation, lifecycle
archives, model continuity, context budgeting and scratch leases. Test histories are
synthetic fixtures. Keep migration receipts and operational logs in private instance
storage; do not commit them with the shareable source.

Run the stale-session fixture controls separately:

```bash
nix develop --command node --test scripts/acceptance/stale-busy-spec.test.mjs
```

These controls do not start the native fixtures. The native runners' `--help`
describes their explicit package/tool pins and fresh leased workspace inputs.
They exercise isolated test accounts and programs; their results distinguish
component acceptance from production agent authentication or laptop replacement.

## Proposed memory design

Open the standalone [memory explorer](memory-explorer.html) from a local checkout in your browser.

The demo contains only synthetic records and shows a self-organizing tag tree, typed
associations, human-inspired consolidation and bounded task-context selection.
This is a design visualization; the production store has not yet adopted this
richer schema or tag reorganization. No live or private memory is loaded.

## Automatic startup

The Nix Docker launcher creates the website with `--restart unless-stopped`.
Enable the host Docker service at boot and arrange for selected disks to be
mounted before it starts. An explicit website stop remains stopped. The default
Docker deployment does not need a second native website service.

See the [README](../README.md#automatic-startup) for the initial host command.
Employee laptop intent, vacation and broker lifecycle are separate; follow
[service setup](services.md#isolated-laptop-broker) for the existing broker.
