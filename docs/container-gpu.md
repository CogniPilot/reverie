# Self-contained Docker GPU runtime

The optional GPU image runs the website, llama.cpp inference and GPU display
telemetry. In a fresh Compose deployment all three run in one container. In a
boxed office (one whose laptops run in Docker), llama.cpp and GPU telemetry run
in a model container of their own, made from the same image, that the office
starts; the office container then requests no GPU and starts whatever the GPU
does ([the model container](#the-model-container)). Docker owns their lifetime
and restart policy. No Reverie package belongs in the host's personal Nix profile, and no
Reverie systemd service or host telemetry publisher is required.

The host supplies Docker, its NVIDIA driver and NVIDIA Container Toolkit/CDI.
Grant only the selected GPU device to the container. The website receives no
Docker socket or host service-control capability.

## Build and start

Docker is the preferred setup engine. When the selected image includes the GPU
publisher, `scripts/setup.sh` checks for a single NVIDIA CDI UUID and tests it
in an isolated container before passing it to the office. Use `--no-gpu` to
opt out. Missing or ambiguous devices leave the office on CPU. Use the Compose
profile below to select a specific card. The published CPU image stays CPU-only.
Use the [registered deployment client](../crates/reverie-deployment/README.md)
for existing boxed installations so the model container, laptop networks and
protected website profile survive the update.

`mkBoxedWebsiteImage` selects the GPU overlay when the runtime configuration
includes `workerGpu`. An explicit base image still takes precedence. GPU builds
use the Nixpkgs CUDA architecture defaults unless you supply `gpuCapability`
for a boxed image or `capability` for the overlay. This packaging choice
does not grant a laptop access to a device.

Build the image for the selected GPU compute capability, for example `8.6`:

```bash
nix build --impure --expr '(builtins.getFlake (toString ./.)).lib.mkContainerGpuImage {
  system = "x86_64-linux";
  capability = "8.6";
}' --out-link result-gpu
docker load --input result-gpu
```

The Nix build is a packaging step. The running container never invokes Nix,
Docker, systemctl, downloads a model, or installs software on the host. CUDA
and llama.cpp are included in the image. `capability = ""` selects a CPU build.

Use the repository's `docker/compose.gpu.yml` for a fresh deployment. Select
`REVERIE_GPU_DEVICE` (a CDI name such as `nvidia.com/gpu=GPU-…`),
`REVERIE_MODELS_DIR` (an existing host directory) and `REVERIE_MODEL_FILE`
(the GGUF filename within it). The model mount is read-only. Optional values
select the model alias, context, matching vision projector path under `/models`,
and sampling profile. KV cache defaults to `f16` for model compatibility;
`REVERIE_MODEL_CACHE_TYPE=q8_0` selects the smaller quantized cache for models
whose attention dimensions support it. Then run:

```bash
docker compose -f docker/compose.gpu.yml up -d
```

The website listens on host loopback port 3000. Inference listens only on
container loopback port 8092 and requires its API key. The key is generated
privately under `/instances/default/runtime/model/api-key` and retained in the
data volume. `REVERIE_LOCAL_MODEL_KEY_FILE` may select an existing private key
when migrating an already configured local plan. Preserve that key and the
existing model alias rather than changing employee or plan identities.

The model is not loaded at container startup. The runtime creates the API key
and binds the configured model socket (`REVERIE_LOCAL_MODEL_SOCKET`, by default
`runtime/model/default.sock` in the instance) itself, and starts llama.cpp only
when it is needed. llama.cpp listens on a socket in the container's private
runtime directory; the runtime relays each connection on the model socket to
it. A connection that arrives while the server is stopped or loading waits
until the server answers `GET /health`, for at most 3 minutes, and the runtime
starts the server for it. The supervised loopback HTTP relay on port 8092 and
the laptops' own relays use the model socket unchanged, so no laptop or helper
image changes.

The website receives `REVERIE_MODEL_CONTROL_SOCKET`, a socket in the same
private directory (mode 0700, never mounted into a laptop; peers of another
user are refused). It accepts one line, `start`, `stop` or `status`, and answers
with one JSON line: `state` (`stopped`, `loading`, `ready`, `stopping`,
`restarting`), `wanted`, `connections`, `waiting`, `restarts`, `nextStartAt`,
`lastExit`, `since` and `accepted`. `stop` is refused (`accepted: false`) while
any connection is open on the model socket; otherwise it stops the server with
SIGTERM and, after 25 seconds, SIGKILL. Before it counts the connections it
publishes `stopping`, so that a connection that arrives in that moment never
reaches the server being stopped: it waits, under the usual three-minute hold,
for the server to start again for it. The office decides when to send them;
see [owner operations](owner-operations.md#the-office-model-server-loaded-on-demand).

A server that exits on its own, fails to start, or does not answer its health
check within 15 minutes is started again while the office wants it or a
connection waits, after 5 seconds, doubling up to 5 minutes; a server that has
answered for 10 minutes, or one the office stopped, starts again from 5 seconds.
Its exit never ends the container. `REVERIE_LOCAL_MODEL_SOCKET` can retain an
existing shared model socket location for isolated employee containers during
migration.

Only the website's exit ends the container, with the website's own exit status,
and Docker then applies the declared restart policy. An explicit Docker stop
remains stopped. The local model, the loopback model relay, GPU telemetry and
private access (Tailscale) are optional parts: none of them can end the
container or the website. A model or projector file that is missing, a model
setting that is not valid, a model socket still in use or a key that cannot be
written makes the part `model` fail with that reason; it is set up again with
the backoff below, and the Plans page shows the model as unavailable with the
reason until it is. The runtime's private directory (its sockets, part states
and GPU readings) is always made in the container's own `/tmp`, whatever
`TMPDIR` the website is given. A part that exits, cannot be started, or (for GPU
telemetry) writes nothing for 90 seconds is started again after 5 seconds,
doubling up to 5 minutes, and from 5 seconds again once it has run for 10
minutes. It is tried again for as long as the container runs. A GPU that fails,
is removed or loses its driver therefore makes the local model and the GPU
readout unavailable and nothing else. `REVERIE_GPU_TELEMETRY_STALE_SECONDS`
changes the 90 seconds.

The runtime publishes the state of every optional part in a private file,
passed to the website as `REVERIE_RUNTIME_STATUS_FILE`: for each of `model`,
`relay`, `telemetry` and `tailscale` its `state` (`starting`, `running` with `since`,
`failing` with `reason`, `failures`, `since` and `nextTryAt`, or `stopped`).
Telemetry reads the passed GPU directly and is consumed from a private container
runtime file. On every pass, every 15 seconds, it writes either the readings or,
with no GPU listed, `unavailable`: why there is none (`nvidia-smi` missing,
failing, hanging or answering something that is not a reading). It needs
neither `/host-published` nor a host publisher. `GET /api/system/gpu` answers
`available: false` with that `reason`, or the telemetry part's own failure,
and the status bar shows the GPU as unavailable with it.

## When the GPU cannot be attached

Laptops do not depend on the GPU to start. When the container engine refuses a
laptop its GPU, the office makes that laptop again without it and gives it the
GPU back later, between its agent's turns; see
[owner operations](owner-operations.md#a-gpu-that-cannot-be-attached).

### The model container

A boxed office whose deployment sets `REVERIE_MODEL_CONTAINER_GPU` requests no
GPU itself. Its llama.cpp server and GPU telemetry run in the model container,
which requests that GPU, so a GPU fault can no longer keep the office from
starting: at worst Docker refuses to start the model container, and the office
shows the model and the GPU as unavailable with the reason and tries again.

**What it is.** The office makes it itself, through the same Engine port it
uses for laptops, never through a host script. It is named after the office
container with `-model` added (`reverie-model` for `reverie`) and labelled
`org.reverie.purpose=office-model-v1`, `reverie.office.model.office=<office>`
and the digest of its definition. Everything in it comes from the office's own
container: its image (which carries llama.cpp and the GPU publisher; no
separate image is built or loaded), its user, its `reverie-container-runtime`
run with `--model-only`, the folders that hold the model and projector files
(read-only, at the same paths), the office's API key file (read-only, at
`/run/reverie-model-key/api-key`), and the one directory it shares with the
office (`REVERIE_MODEL_SHARED_DIR`, writable, at `/run/reverie-model-shared`).
It requests the selected CDI device and has no network, no capabilities, a
read-only root, a small `/tmp`, no restart policy of its own and none of the
company data, the laptops' model folder, the Engine socket or any other
credential. The image is the office's own because the model needs exactly the
inference runtime and the publisher the office image already contains, and a
model container made from it always matches the office's runtime.

**The shared directory.** By default it is `model-container` beside the
laptops' model socket folder, for example `/run/reverie-control/model-container`
beside `/run/reverie-control/models`; the runtime refuses one inside the folder
the laptops mount. The office's runtime makes it (mode 0700). In it the model
container serves its front (`model.sock`) and control socket
(`model-control.sock`), and writes GPU telemetry (`gpu.json`) and the state of
its parts (`runtime.json`). Its llama.cpp server listens on a socket in the
model container's own private directory.

**The office side.** The office's runtime keeps the API key, binds the model
socket at its configured path (unchanged for laptops) and relays every request
to the model container's front. A request that arrives while the model
container is not running waits there for at most 3 minutes. The website's
`REVERIE_MODEL_CONTROL_SOCKET`, `REVERIE_GPU_STATUS_FILE` and
`REVERIE_MODEL_RUNTIME_STATUS_FILE` point into the shared directory. The office
runs no GPU telemetry of its own.

**Supervision.** Every 10 seconds the office makes sure its model container
runs: missing, it is made; stopped, it is started. A start the Engine refuses
(for the GPU: “the GPU is unavailable: the container engine could not resolve
the GPU device (CDI)”), or a model container that exits, is tried again after
10 seconds, doubling up to 10 minutes, and from 10 seconds again once it has run
for 10 minutes. This never ends. A model container made from another definition
(the office now runs another image, or the deployment selected another GPU) is
replaced, stopped, removed and made again, once its server has no open request.
A container under that name that the office did not make is never touched; the
model is shown as unavailable while it is in the way. Each creation, start and
replacement is in the admin audit log (`model_container_create`,
`model_container_start`, `model_container_replace`).

**Kept running, loaded on demand.** The office keeps the model container
running whether or not the model is loaded. Without the server it holds no GPU
memory, it keeps GPU telemetry for the status bar, and it loads the model for a
request at once without waiting for the office. The office loads and unloads
the server in it as before
([owner operations](owner-operations.md#the-office-model-server-loaded-on-demand)).
The office leaves the model container running when the office itself stops or
restarts, so that a restarted office finds the model still loaded. A model
container whose office has sent no command for 15 minutes (it is stopped for an
update, or for good) unloads the model once no request is open.

**What is shown.** While the model container is not running, the Plans page
says “Model unavailable: (reason); the office tries again within … min.” and
`GET /api/system/gpu` answers `available: false` with “the model container that
holds the GPU is not running (reason); the office tries it again at …”. While
it runs, the GPU readout comes from its telemetry, and a failing telemetry part
says why.

**Moving the GPU there.** The next ordinary update does it; no owner step is
needed. When the office container requests exactly one NVIDIA CDI device and
has a local model, the deployment tool records the new office container without
that device request and with `REVERIE_MODEL_CONTAINER_GPU` naming the device.
Every other grant, folder, network, setting, identity and key is kept, including
the API key file, the model alias and the model socket path. The preview shows
it as `model_container` (`name`, `gpu`, `moved_from_office`). The update
creates no model container: the new office makes it when it starts. The office
update therefore no longer needs the GPU to work. An office that requests its
GPU in any other form, or has no local model, is updated as before and keeps
the GPU in its own container. A rollback to an office that requests the GPU
itself stops the model container of the newer office (only that one, never
removed) before starting the original, so the model is not held twice in GPU
memory; see `crates/reverie-deployment/README.md`.

**What still needs the host.** A host folder that the office container mounts
and that is missing when Docker starts it, for example a scratch disk that was
mounted too late at boot, still keeps the office from starting: Docker refuses a
container whose bind source does not exist and does not try again. The forms
Docker offers to avoid that each break a rule: letting Docker create the missing
source (`CreateMountpoint`) writes scratch data onto the root disk beneath the
mount point, and binding the always-present mount point instead grants the
office the whole scratch disk and changes the scratch custody of every laptop.
The deployment tool refuses both. The fix is the host's: start Docker only
after that disk is mounted (for example `RequiresMountsFor=` on the Docker
service, or the mount's own `x-systemd.before=docker.service`).

## Existing offices and updates

The boxed image builder accepts a deployment-wide `runtimeConfiguration.workerGpu`
profile. Set `device` to the deployment's selected NVIDIA CDI UUID and
`driverStorePaths` to the installed driver's exact runtime closure on NixOS.
Each listed store output must exist on the Docker host. Reverie passes the
selected card and mounts those outputs read-only when it creates or replaces
an employee container, except while the container engine refuses that card
([when the GPU cannot be attached](#when-the-gpu-cannot-be-attached)). A
listed store output that is gone counts as such a refusal. On platforms where CDI supplies the full driver runtime,
use an empty list for `driverStorePaths`. An office without a worker GPU profile
uses its existing device configuration.

The website and existing employee containers have independent Docker device
assignments. Deploying a new website image preserves existing worker containers.
A worker receives the deployment profile when the managed lifecycle creates its
replacement. GPU memory is shared among the model server and all assigned
workers.

The example Compose volumes describe a new office. An existing deployment must
retain its accepted data/home volumes or binds, workspace, scratch, employee
controller connections, identity and resource limits. Do not start a second
website writer against live company data. Use the reviewed deployment workflow
to preview, stop, retain and replace the existing container with the GPU image.

`lib.mkContainerGpuImage` also accepts an immutable `baseImage` archive and its
`baseConfig`. This supports a GPU-only rollout of an accepted application image
without implicitly upgrading the website or migrating company data.

Both image factories accept `runChecks = false` to build without the packages'
test suites. Pass it to `lib.mkContainerGpuImage` and to
`lib.mkBoxedWebsiteImage`: an explicit `baseImage` keeps the variant it was
built with, and on the website factory the argument selects the default client
capsule. A capsule you pass yourself should come from the same variant
(`legacyPackages.SYSTEM.unchecked.workerClientCapsule`). See
[building without the test suites](manual.md#building-without-the-test-suites-and-running-them-separately).

An existing Docker employee office also needs its immutable
`/etc/reverie/boxed-runtime.json`. Package that configuration with
`lib.mkBoxedWebsiteImage { system = "x86_64-linux"; baseImage = gpuImage;
runtimeConfiguration = pairedConfiguration; }`, where `gpuImage` is the
result of `lib.mkContainerGpuImage`. The factory preserves the image command,
user, GPU runtime and configuration values, adds a root-owned read-only
configuration file and the current source's protected worker API client capsule,
and selects the Docker backend. It refuses a configuration whose
`clientManifestDigest` differs from that actual capsule's manifest. It does not read or edit a
running instance. The build-time URL subset accepts HTTP(S) DNS/IPv4 endpoints
with an optional port/path and excludes credentials, query strings and fragments.
Select a future `workerImageId` built with that same current capsule and its exact
manifest digest before constructing the website. This is an explicit new default
target selection, not a rewrite of existing employee bindings. Keep the accepted
global helper image, existing source image IDs and other configuration values;
include the retained worker image among allowed source IDs for future moves.
Existing Ready employees retain their own worker image and manifest bindings. A
website update does not replace their immutable clients or qualify them for a
future plan transfer. Their agent and board commands run the office's own
client, which the office serves from this capsule; a laptop whose client is
from before that is rebuilt between turns by the supervisor (see
[the reverie command in a laptop](owner-operations.md#the-reverie-command-in-a-laptop)).

The capsule files are copied as root-owned read-only regular files. An
[OCI opaque directory marker](https://github.com/opencontainers/image-spec/blob/v1.1.1/layer.md#opaque-whiteout)
hides all lower-layer capsule children, so upgrading a base with an older capsule
cannot retain unlisted stale files. Image construction is not physical runtime or
old-worker compatibility acceptance.

`nix build .#workerClientCapsule` exposes the same canonical capsule used by the
website factory. Its manifest is at `opt/reverie-worker-client/manifest.json`;
`workerNativeClient` is a different artifact. The capsule build selects Chalk,
Commander and Zod from the web lockfile and bundles the worker CLI directly.
It can build independently of the console and its browser assets. The maintainer adapter
`scripts/build-boxed-worker-image.mts` replaces the whole client directory in an
immutable worker base before copying the new capsule. Its fixed build-only
root step runs `/bin/rm` with an exact argument vector, then restores the
inspected numeric `UID:GID`. Unsupported or empty source users refuse before
image tagging or building. The worker-tools capsule is required: `--tools` and
`--tools-digest` must be given, and the built image is refused unless it
carries the `org.reverie.worker-tools.manifest` label. A laptop image without
that capsule has no tmux, so no agent can be started in any laptop made from it.
The adapter still verifies the entire target configuration and ordered source
layer prefix. Artifact construction does not qualify a running worker, native
plan protocol, provider readiness, or an old employee client.

After verifying the container's local-model endpoint and fresh GPU readings,
retire any legacy host `reverie-local-model`, GPU telemetry and source-updater
services. Keep model files and credentials. The old host services are not part
of this deployment and must not be required for container restart.

Updates use Docker image replacement, retaining the same deployment definition
and persistent volumes. A host update daemon and a writable host request mount
are unnecessary. The container is not granted a Docker socket to replace itself.

## Local speech for Office voice turns

Set `REVERIE_VOICE_ENABLED=1` on the office container to run its loopback speech
service on port 8090. Keep that port inside the container. An existing
`REVERIE_VOICE_TURN_URL` continues to select the operator-configured service.

Reuse the voice assets in the mounted console data directory under `voice/`,
or set `REVERIE_VOICE_DIR` to their container path. The default files are
`ggml-base.en.bin`, `en_US-amy-medium.onnx` and
`en_US-amy-medium.onnx.json`. Set `REVERIE_WHISPER_MODEL` and `REVERIE_VOICE` to
select other installed checkpoints. The service uses CPU inference, advertises
installed Piper voices and keeps new reply audio in a bounded temporary cache.
The Office API handles room membership, transcripts and linked employee replies.
