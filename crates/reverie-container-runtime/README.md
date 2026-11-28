# reverie-container-runtime

Linux startup and supervision for the office images. The normal and GPU images
use the same `reverie-container-start` executable to prepare the mounted instance
directory and exec the console. It creates the private runtime credential only
when needed, backs up console state before advancing the image version, and leaves
owner account and policy files to the backend. It uses the Linux system random
source for first-start credentials.

The optional GPU supervisor manages the website, selected llama.cpp server,
private model relay and display-only GPU publisher. The crate runs inside the
container without invoking Nix, Docker, systemd or a host command. Docker owns
restart and explicit-stop policy.

Model configuration comes from operator-selected deployment environment values.
Inputs are existing read-only weights, an optional vision projector and a private
API key retained in instance storage. The default socket belongs to that storage;
a migration may retain the existing shared socket used by employee containers.
The crate reuses `reverie-local-model` for sampling presets, key custody and safe
abandoned-socket recovery. It does not implement model computation.

`config.rs` validates model settings. `local.rs` makes the local model an
optional part: a missing model file, an invalid setting, a socket still in use
or a key that cannot be written is published as the `model` part failing, set
up again with backoff, and never stops the website. `main.rs` owns process and
signal lifetimes and the private disposable runtime directory, which is always
made in the container's own `/tmp` (not in `TMPDIR`, which may be on a scratch
disk). A helper failure or website exit
settles siblings before exit; Docker applies its declared restart policy.
`model/` loads the llama.cpp server on demand: it owns the configured model
socket, holds a request there while the server loads, serves the website's
`start`, `stop` and `status` control socket in the private runtime directory,
and restarts a server that exited with backoff. The model server is not such a
helper: its exit never ends the container.

Where the office container requests no GPU (`REVERIE_MODEL_CONTAINER_GPU` is
set), the same executable runs with `--model-only` in a model container that the
office starts through its Engine port. That mode runs no website: it serves the
model front and the control socket in the directory it shares with the office
(`REVERIE_MODEL_SHARED_DIR`, mounted into no laptop), keeps llama.cpp on a
socket in its own private directory, writes GPU telemetry there, and stops a
loaded server once the office has sent no command for 15 minutes. It reads the
office's key read-only and never writes one. The office runtime then keeps the
key, binds the configured model socket and relays every request to the shared
front, holding it while the model container is not running; it checks none of
the model's own settings and runs no GPU telemetry.

`reverie-gpu-publisher` queries the local NVIDIA driver with a deadline and a
bounded response. It publishes the console's `updatedAt` and `gpus` JSON
through a directory descriptor and an exclusive temporary file. Container
telemetry uses `--output` and clears the reading when the driver is
unavailable.

The `test-fixtures` feature enables native Rust child fixtures, excluded from the
default package. The startup test uses a PATH with no interpreter to check
credential retention, simultaneous first starts, backup retry, provider ordering
and speech startup. The GPU supervisor tests use an empty PATH and check
a model that cannot be set up reported and tried again while the website runs,
optional inference, credential retention, helper failure
and reaping, and with a native llama-server stand-in the lazy start, a request
held while the model loads, a stop refused while a request is open, and a crash
restarted after its backoff. The model-container tests run `--model-only`
beside an office without its GPU: the shared front and telemetry, a request
held by the office until its model container listens, an office restart while
the model container keeps its loaded server, a key it never makes, a lapsed
office `start`, and a shared directory refused inside the laptops' mount.
The same feature tests the publisher with a native driver fixture, including
invalid and oversized output, timeouts, private directory and link handling.
Real GPU/image acceptance is separate; see `docs/container-gpu.md`.
