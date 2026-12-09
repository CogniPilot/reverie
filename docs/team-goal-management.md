# Owner-delegated team Goal management

In Company, open an employee's profile, choose Permissions and enable **Manage
team goals**. The same checkbox is available when hiring. It defaults to off;
job titles, plan management and recovery permissions do not imply this grant.
The owner can revoke it without changing the employee's other permissions.

This grants a currently authenticated employee access to the company's canonical
Goals: full read, creation for another current employee, and operational progress
before REVIEW. Transitions retain exact Goal/session generations, state/sequence
CAS and stable idempotency keys. Manager receipts identify the actual employee,
session and generation; they do not label that employee as the owner.

Use the existing `reverie agent goal list`, `read`, `create --input` and
`transition --input` commands. Read current bindings before preparing a command.
An uncertain response requires inspection with the same idempotency key, not an
automatic retry or a new operation.

Managers cannot decide REVIEW, close, cancel, reopen or adopt Goals, issue/revoke
grants, or attest unblockers. HOLD resume still needs an existing, exact,
owner-attested unblocker proof. Independent verification remains a separate
owner-issued VERIFY grant for another employee's exact current review gate.
Management does not permit self-verification. A VERIFY-only employee retains the
existing closed response and does not gain private Goal content.

The office must provide an accepted Goal identity and storage-custody adapter
before the permission can take effect. The boxed adapter requires a protected
office, the pinned observer, the deployment's approved laptop and model
profiles, and a host that keeps Docker authority and raw storage outside the
worker grants. The office authenticates the root peer at its fixed Docker
socket at both ends of the scan. Each Docker command uses that same authenticated
socket inode through a retained descriptor. The native observer checks the bind
and looks for mount aliases to that socket and the Goal store. The office checks
the request's bound laptop process at the final publication fence. The separate
Goal broker uses its own proof boundary.

Provider-native goal loops, including a provider's `/goal` and its PAUSED state,
are separate. This feature neither resumes those loops nor sends terminal input,
wakes employees or changes their office attendance. Canonical Goals use HOLD,
not PAUSED. Deployment and an authenticated installed acceptance check remain
separate from source tests.

The office does set provider-native goals itself, from the Board and not from
canonical Goals: each employee's own goal loop (Claude Code's `/goal`) follows
their open Board assignments, and a goal set by hand is left alone (company
setting `assignmentGoals`; see "Assignment goals and the rules reminder" in
[owner operations](owner-operations.md)). It creates no canonical Goal, even
where the broker is configured: creating one needs an authenticated owner or
employee principal, and the office has none of its own. Giving it one would be
a new service grant purpose for the owner to issue, which this does not add.
