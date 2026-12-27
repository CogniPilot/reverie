# Reverie specification index

Specs are numbered sequentially in adoption order. The initial Rumoca-derived
set was renumbered once at the owner's request; adopted IDs now remain stable.
Rumoca provenance retains its original identifiers. Applicable source policies
came from CogniPilot/rumoca at `0bab7e08c42dced38488abd298a4b9bb77d2b0cc`.

| Spec | Topic | Status |
| --- | --- | --- |
| [SPEC_0000](SPEC_0000_SPEC_GUIDELINES.md) | Specification guidelines | ACCEPTED |
| [SPEC_0001](SPEC_0001_OWNER_OPERATIONS.md) | Owner API and runtime architecture | DRAFT |
| [SPEC_0002](SPEC_0002_CODE_COMPLEXITY.md) | Maintainability and determinism | ACCEPTED |
| [SPEC_0003](SPEC_0003_REVIEW_PROCESS.md) | Evidence and adversarial review | ACCEPTED |
| [SPEC_0004](SPEC_0004_CRATE_BOUNDARIES.md) | Crate boundaries and single ownership | ACCEPTED |
| [SPEC_0005](SPEC_0005_DEVELOPMENT_PROCESS.md) | Portable development workflows | ACCEPTED |
| [SPEC_0006](SPEC_0006_VALID_BY_CONSTRUCTION.md) | Valid-by-construction contracts | DRAFT |
| [SPEC_0007](SPEC_0007_DATA_COMPATIBILITY.md) | Existing plans, experts and data | ACCEPTED |
| [SPEC_0008](SPEC_0008_SCRIPT_POLICY.md) | Rust/TypeScript and script migration | ACCEPTED |
| [SPEC_0009](SPEC_0009_PORTABILITY.md) | Cross-platform boundaries | ACCEPTED |
| [SPEC_0010](SPEC_0010_AGENT_OFFICE_INTERFACE.md) | Agent CLI, welcome, hooks and memory | DRAFT |
| [SPEC_0011](SPEC_0011_BROKER_ERROR_ISOLATION.md) | Broker error scope, containment and diagnostics | DRAFT |
| [SPEC_0012](SPEC_0012_RESILIENCE_AND_SELF_HEALING.md) | Resilience and self-healing | DRAFT |
| [SPEC_0013](SPEC_0013_FIRST_DO_NO_HARM.md) | First, do no harm. A reliable web terminal and optional Office features | ACCEPTED |

ACCEPTED means a contributor requirement. DRAFT identifies intended design with
implementation gaps. Neither status is installed-release evidence.
The [Rust inventory](../docs/rust-overhaul.md) tracks replacement work.
Specifications own rules; other documents link to them.
