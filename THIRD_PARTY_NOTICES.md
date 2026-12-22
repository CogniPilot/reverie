# Upstream credit

The optional Rust front uses Tokio 1.54.1 (MIT) and command-fds 0.3.3
(Apache-2.0, copyright 2021 The Android Open Source Project). Their upstream
sources are https://github.com/tokio-rs/tokio and
https://github.com/google/command-fds/. Cargo.lock pins the source checksums.
The front uses command-fds' single owned fd mapping to fd 3; its reviewed
pre-exec syscall boundary stays in that dependency. The front's packaging gate
must retain the upstream licenses and any notices alongside the executable.

The Rust front uses Tokio Tungstenite 0.30.0 under MIT, and selects MIT from the
MIT or Apache-2.0 grants for Tungstenite 0.30.0, futures-util and futures-sink
0.3.34, rand 0.10.5, rand_core 0.10.1, getrandom 0.4.4, and chacha20 0.10.2.
The distribution retains their upstream license texts in
`share/licenses/reverie-front`. Cargo.lock pins the upstream source checksums.

The release tooling's name gate (`crates/reverie-namegate`, run through `cargo namegate`)
uses unicode-normalization 0.1.26 and unicode-properties 0.1.5 (MIT OR Apache-2.0;
their Unicode data tables are under Unicode-3.0) and tinyvec 1.13.3 (Zlib OR
Apache-2.0 OR MIT). It is a development tool and is not part of the runtime package.
Cargo.lock pins the source checksums.

The native Docker mount reader uses ICU4X collation and locale fallback data
2.4.0 (Unicode-3.0, Copyright © 2020-2024 Unicode, Inc.). The UTF-16 helpers
`utf16_iter` 1.1.0 and `write16` 1.0.0 are used under the MIT license,
Copyright Mozilla Foundation. The native listener and add-on packages include
the [ICU4X license](crates/reverie-contracts/licenses/ICU4X-LICENSE.txt) and
[UTF-16 helper license](crates/reverie-contracts/licenses/ICU4X-UTF16-LICENSE-MIT.txt).

Chat code highlighting includes highlight.js 11.12.0 (BSD-3-Clause), copyright
2006 Ivan Sagalaev. Its license is retained at
`apps/web/src/web/public/vendor/highlight-LICENSE.txt`; pinned inputs and hashes
are in `vendor/chat-highlighting.json`. The Modelica grammar is project source.

The optional chat math plugin includes KaTeX 0.19.0 (MIT), with its license at
`apps/web/src/web/public/vendor/katex-0.19.0/LICENSE`. Its local JavaScript,
WOFF2 fonts and CSS come from the reviewed Reverie chat rendering packet;
`vendor/chat-math.json` records the upstream package integrity and asset hashes.
KaTeX renders math in the browser. It does not run a TeX compiler.

Reverie is a fork of Codeman by Ark0N and the Codeman contributors:
https://github.com/Ark0N/Codeman

The locally modified session manager is maintained in `apps/web` and built
from this repository. The container does not install the upstream npm package.
Its original license is retained in `apps/web/LICENSE`; source provenance is
recorded in `apps/web/UPSTREAM.md`. The following MIT notice is reproduced
for credit.

MIT License

Copyright (c) 2024-2026 Codeman Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

The optional `codexObserver` Nix candidate fetches OpenAI Codex 0.163.0 at
commit `83086188ae0614bd882818ff1aa23f3194962012` from
https://github.com/openai/codex under Apache-2.0. The exact observer patch,
source checksum and locked dependency provenance are retained under
`nix/codex-observer/`; its package retains the upstream LICENSE and any NOTICE.
This optional candidate is separate from the default provider CLI installer.

The native CDI compatibility constructor/resolver follows PyYAML 6.0.3 (MIT),
copyright 2017-2021 Ingy döt Net and 2006-2016 Kirill Simonov. The upstream notice
is retained at `crates/reverie-contracts/src/gpu_access/cdi/PYYAML_LICENSE.txt`.
The underlying safe Rust grammar parser is the pinned `libyaml-safer` dependency;
no Python interpreter is used by the native CDI reader.

The native memory output-policy compiler uses the standalone RustPython SRE
matcher and lossless WTF8 utility pinned to
`d02d81e740e67496a70579282c848358e461d0d0` (MIT). Exact source changes, licensing,
dependency scope and the non-default Unicode trim feature are recorded in
[vendor/README.md](vendor/README.md). No RustPython interpreter or Python
parser/compiler is included. The native compiler follows CPython 3.13.15 grammar
and emission rules; its PSF/CNRI licenses and original SRE notices are retained
in `crates/reverie-python-regex/`. Core's additional frozen text facts use the
same CPython/Unicode provenance as its existing text facts. Maintained
`unicode_names2` 1.2.2 supplies Unicode 15.1 names/aliases (MIT/Apache-2.0), with
the exact CPython algorithmic-name lexical check in Core. Its source-data-driven
Rust code generator is build-time tooling, distinct from runtime name lookup.

The optional voice acceptance environment uses Whisper.cpp (MIT) and its GGML
conversion of OpenAI's Whisper Tiny.en weights (MIT). The Nix lock pins the
native implementation and `scripts/voice-ci/whisper-model.json` pins the exact
checkpoint published by the Whisper.cpp project.

## Rust front TLS dependencies

The Rust TLS adapter uses rustls (Apache-2.0 OR ISC OR MIT), tokio-rustls
(MIT OR Apache-2.0), rustls-pki-types (MIT OR Apache-2.0), rustls-webpki
(ISC), and ring (ISC with its upstream third-party notices). Their sources and
license texts are retained through Cargo/Nix source dependencies. ring's
code sourced from BoringSSL uses Apache-2.0 or ISC as stated in each file;
its once_cell-derived code uses Apache-2.0/MIT notices. See ring's LICENSE,
LICENSE-BoringSSL, LICENSE-other-bits and src/polyfill/once_cell license files;
these upstream notices remain applicable. The front
selects ring explicitly and does not include a second TLS implementation.

## Kokoro speech

The vocabulary in `crates/reverie-kokoro/src/vocab.json` is the vocabulary from
`kokoro-onnx` 0.6.1's `config.json`. The upstream MIT license is retained
in `crates/reverie-kokoro/LICENSE-kokoro-onnx`. Inference calls Microsoft ONNX
Runtime through the Rust `ort` binding (MIT or Apache-2.0). Nix supplies the native
ONNX Runtime (MIT) and eSpeak NG (GPL-3.0-or-later) from the pinned package set.
The eSpeak NG adapter uses the published C phoneme API in a subprocess. The existing Kokoro model and
voices remain versioned, checksum-pinned downloads.

## Docker speech recognition and Piper

The optional loopback speech service uses Whisper.cpp and FFmpeg from the
pinned Nix package set. The native C++ CLI is built from the GPL-3.0-only
[OHF-Voice Piper v1.8.0 source](https://github.com/OHF-Voice/piper1-gpl/releases/tag/v1.8.0).
Piper and Kokoro share Nix's ONNX Runtime and eSpeak NG libraries.
Voice and recognition checkpoints are selected separately by the operator.
