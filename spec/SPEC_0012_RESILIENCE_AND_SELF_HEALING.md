# SPEC_0012: Resilience and Self-Healing

## Status

DRAFT

## Summary

Reverie recovers by itself. A fault in one part never takes down the others,
every stuck state has an automatic way forward, and the office keeps as much
working as it can while it repairs the rest. Giving up is never an outcome.
The owner is asked only for what no software may do for him.

## Specification

### Degrade, never die

| Rule | Owner/Where | Brief justification |
| --- | --- | --- |
| An optional part's failure never ends a part that does not need it | Every supervisor | One fault must not become an outage |
| Only the office website's own exit may end the office container | Container runtime | The office is the recovery agent |
| Supervise every optional part: restart with backoff, publish its state | Container runtime, office | A failed part comes back by itself |
| Start without an unavailable resource rather than not start | Office, laptops | Partial service beats none |
| Restore a missing resource automatically once it returns | Owning supervisor | Degraded mode is temporary |
| Show what is degraded, why, and when it is tried again | Owner API and GUI | Degradation is visible, never silent |

A GPU, a local model, a network path, a helper image or a single laptop are
optional to the office as a whole. Losing one degrades only what depends on it.

### Never give up

| Rule | Owner/Where | Brief justification |
| --- | --- | --- |
| Every condition has an automatic next step or a timed wait | Supervisor policy | No dead ends |
| Rate-limit retries; never end them | Supervisor ladders | Limits slow recovery, never stop it |
| Restart an exhausted ladder after a long backoff | Supervisor history | Causes change; try again |
| Escalate to an agent when fixed rules cannot resolve a problem in bound | Supervisor escalation | Unknown faults still get handled |
| Treat an unknown read as unknown, then find another way to learn it | Every reader | Unknown is neither success nor failure |
| Measure every bound from a run this process observed | Supervisor clocks | Downtime must not fake a stall |
| Record each automatic step, its proof and outcome in the audit trail | Office audit | Self-repair stays accountable |

`needsHuman` is information shown while the office keeps working on the
problem. It is never a stop.

### Repair safely

| Rule | Owner/Where | Brief justification |
| --- | --- | --- |
| Prefer the least destructive step that works | Supervisor ladders | Keep work and context |
| Never discard an agent in the middle of a turn | Rebuild, move, restart paths | A turn is unrecoverable work |
| Re-prove the reason immediately before any destructive step | Driver and the step itself | Facts change while waiting |
| Brake shared causes: one destructive repair at a time, probe first | Office-wide brake | One fault must not destroy everything |
| Never repeat an effect whose outcome is unknown | Journals and fences | Exactly once beats fast |
| Never spend money, widen access, or sign in on the owner's behalf | Every automatic step | Those are the owner's decisions |
| Never delete an employee's home, history, plans or identity | Every repair | Data outlives any fault ([SPEC_0007](SPEC_0007_DATA_COMPATIBILITY.md)) |
| Take standing decisions from owner settings with safe defaults | Company settings | Decide once, recover forever |

### What remains the owner's

Signing a plan in, buying or subscribing, and changes to the host itself. For
each, the office detects the need early, keeps everything else working, says
once what is needed and why, and resumes by itself when it is done.

### Evidence

Supervisor rules: `apps/web/test/employee-supervisor*.test.ts`,
`docker-employee-supervisor-laptops.test.ts`, `employee-supervisor-pool.test.ts`.
Runtime supervision: `crates/reverie-container-runtime/tests/`. The model
container that holds the GPU so that the office starts without it:
`crates/reverie-container-runtime/tests/lifecycle.rs`,
`apps/web/test/office-model-container.test.ts` and the deployment tool's
`model::model_container` and `service::apply::restore` tests in
`crates/reverie-deployment`; detail in
[the model container](../docs/container-gpu.md#the-model-container). Operating
detail: [owner operations](../docs/owner-operations.md).

A plan at its usage limit and a plan on course to it: the office reads a
five-hour window a fresh reading does not name as empty and takes a plan with
no reading as the last resort (`apps/web/test/plan-fallback-policy.test.ts`,
`apps/web/test/plan-fallback.test.ts`); it moves everyone off a plan at its
limit with the reset more than half an hour away, between turns and without
answering the limit menu, tells the office room and the coordinating agents
once, escalates an employee it cannot move and tells the owner only when no
plan can take them (`apps/web/test/plan-limit-policy.test.ts`,
`apps/web/test/plan-fallback.test.ts`); and it projects each plan's windows to
their resets and spreads just enough employees, in advance, to plans of the
same provider that keep room with them (`apps/web/test/plan-forecast.test.ts`,
`apps/web/test/plan-fallback.test.ts`). Detail:
[an employee whose plan reached its usage limit](../docs/owner-operations.md#an-employee-whose-plan-reached-its-usage-limit)
and [ahead of a plan's limit](../docs/owner-operations.md#ahead-of-a-plans-limit).

An agent parked on a provider start-up screen: once the day's two rebuilds are
spent, the office rebuilds a parked laptop again three hours after its last
rebuild instead of a day later (`apps/web/test/employee-supervisor-policy.test.ts`,
`apps/web/test/employee-supervisor-signin.test.ts`); the proof that a pane is
parked survives an office restart, which only attaches to running panes
(`apps/web/test/session-first-run-screens.test.ts`,
`apps/web/test/employee-supervisor.test.ts`); Claude's usage-limit menu is
named with the reset it states, and the agent is not restarted before that
reset while the plan fallback moves the employee to a plan with room
(`apps/web/test/employee-supervisor-policy.test.ts`,
`apps/web/test/session-first-run-screens.test.ts`); Claude's question about a
conversation from another account is answered "copy" by default, the move
being the owner's consent, and never "Exit" or "Go Back"
(`apps/web/test/cross-account-resume.test.ts`); and an escalation that ran
to its deadline with nothing changed is followed by another agent fifteen
minutes later (the same agent after six hours), with one line in the office
room and what the agent did on record (`apps/web/test/supervisor-escalation.test.ts`).
Detail: [provider start-up screens](../docs/owner-operations.md#provider-start-up-screens)
and [another agent is asked](../docs/owner-operations.md#when-the-fixed-rules-are-not-enough-another-agent-is-asked).

A laptop whose `reverie` client is older than the office: the office serves
its own client to the laptops' agents and a laptop's client runs it in place
of its own whenever the two differ, falling back to its own when the office
cannot hand it over (`apps/web/test/worker-client-follow.test.ts`); a command
a client still lacks names the route form, which `reverie agent api` calls with
the laptop's own credential, and the escalation brief names each step's route
(`apps/web/test/cli-agent-api.test.ts`); and a laptop whose client is from
before laptops followed the office is rebuilt for it between turns, only while
the employee is healthy and nothing else runs in the laptop
(`apps/web/test/worker-client-refresh.test.ts`,
`apps/web/test/docker-employee-supervisor-laptops.test.ts`). Detail:
[the reverie command in a laptop](../docs/owner-operations.md#the-reverie-command-in-a-laptop).

A GPU that cannot be attached no longer keeps the office from starting once its
next update has moved the GPU to the model container, and a local model that
cannot be set up no longer ends the office container. Gaps remain where an
optional part still ends its container or a fault still needs host hands, for
example a host folder the office mounts that is missing when Docker starts it;
this spec stays DRAFT until those are closed and tested.
