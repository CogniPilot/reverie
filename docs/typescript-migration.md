# Seven-day Rust office roadmap

The browser and native CLI should give the same answer to “What needs me?” and
“Did that operation finish?” Rust owns identity, permissions, validation,
workflow state, storage and effects. TypeScript owns browser presentation,
keyboard and pointer handling, drafts and local view state. The Clap CLI owns
argument parsing, formatting, exit codes and interactive selection. Both use
the same versioned API. An employee title confers no permissions.

## Finish line

The office must boot in Docker without the browser or CLI. Rust alone serves
the API, checks grants, owns persistent state, orchestrates work, supervises
sessions and publishes events. The browser and CLI can submit a typed request,
display progress and reconnect by operation ID. Neither can open an office
database, decide who may act, choose a plan, drive Docker or retry an uncertain
effect on its own. Browser JavaScript, CLI presentation, build tools and
employee-selected applications are outside the backend boundary.

Run the same acceptance cases against the API alone, through the compiled CLI
and through the browser. Compare decisions, error codes, receipts and resulting
state. Inspect the actual runtime process tree and packaged dependencies. Count
the migration complete only at **zero** backend operations owned by TypeScript,
zero duplicate writers and zero unclassified service entry points.

## Seven-day integration plan

This is a stretch target. It assumes four concurrent workstreams and a reviewer
who can integrate and test daily. These are proposed responsibilities. They
confer no access or authority to change a running office.

| Day | API and CLI | Collaboration | Runtime and storage | Integration and acceptance |
| --- | --- | --- | --- | --- |
| 1 · Dec 13 | Map the public commands and reuse the existing Clap client | Capture inbox, Board and journal behavior | Map session, plan, Docker, job and storage writers | Land PR 1. Inventory every route, stream, timer, child process and store. Assign the miscellaneous files now |
| 2 · Dec 14 | Land PR 2. Establish shared identity, error and operation types | Prove mention ordering, visibility and notification semantics | Replay redacted move and restart fixtures in isolated stores | Freeze API examples. Compare a browser read and CLI read to an API-only read. Review PR 3 |
| 3 · Dec 15 | Land PR 3. Exercise denial and revocation without Node | Land PR 4. Prepare check-in, journal and correction cases | Build supervisor and session adapters against the agreed types | Test authentication and delivery end to end. List every remaining Node-owned read and write |
| 4 · Dec 16 | Wire Board and memory commands to the same endpoints | Land PRs 5 and 6. Verify idempotency and immutable receipts | Exercise graph sampling, plan holds, input and reconnect | Run the collaboration suite with the browser closed, restart, then compare browser state |
| 5 · Dec 17 | Remove client-side decisions for moves and wake actions | Complete media and integration endpoints assigned on day 1 | Land PRs 7 and 8. Verify simultaneous plan and session failures | Run upgrade rehearsal with synthetic existing data. Freeze schema changes and reconcile the inventory |
| 6 · Dec 18 | Check command discovery, machine errors and recovery by operation ID | Remove remaining background policy and duplicated delivery paths | Land PRs 9 and 10. Test one laptop, then a small isolated fleet | Build one release candidate. Exercise real GPU and perf, blocked moves, restart and backup verification |
| 7 · Dec 19 | Prove all supported workflows through the API and clients | Verify no browser-only operation or unclassified task remains | Boot fresh and upgraded offices without the Node backend | Land PR 11 only if all gates pass. Compare container identities, first useful output, data hashes and operation history before any wider rollout |

Develop against agreed contracts in parallel. “After” below governs merge
order. Keep an integration branch for the combined checks, rebase each bundle
onto its actual landing tip, and run the affected tests after every substantive
change. Batch commits into a reviewed push instead of spending an image build
on every intermediate edit. Do not serialize all work on the shared build host.

At each daily review, report operations moved versus inventoried, remaining
writers, passing client/API cases, cold and warm CI duration, unresolved holds
and the next blocking decision. If a gate fails, keep the last qualified release
serving the office. Publish the specific remaining operations and failed cases,
even on day seven. Do not delete the last working implementation to meet a date.

## What has to move

At `ce3615e6`, the console had **271,457 candidate lines across 834 files**.
These are physical lines including comments, interfaces and whitespace.
Retiring adapters and sharing contracts should remove part of that work.

| Area under apps/web/src | Files | Lines |
| --- | ---: | ---: |
| HTTP, WebSocket and server ports under web, excluding public | 145 | 53,615 |
| Laptop, Docker, worker, resource, recovery and pool modules | 148 | 49,757 |
| Company, sessions, plans, employees, supervisor and owners | 104 | 37,347 |
| Chat, notices, assignments, Board, goals, memory and journal | 58 | 18,485 |
| Other server modules and shared code | 271 | 83,453 |
| Types and configuration | 63 | 10,301 |
| CLI and terminal UI | 45 | 18,499 |

The count uses tracked JS and TS source, grouping CLI and TUI first, then
directory and filename prefixes. It excludes public assets, vendor code,
tests, separate packages and build tooling. Keep the 113,800 lines of browser
source under public and use the web tests as behavior evidence. Classify the
shared files by their actual imports before assigning them to a migration.

### Dec 13 progress and remaining work

The first API inventory found **671 route registration sites in 101 files**.
They include 273 GET, 288 POST, 57 PUT, 40 DELETE, 8 PATCH and 5 generic
registrations. Of these, 643 use a literal path. Review the other 28 by
expanding their loops and checking each method and path at startup.
One registration can serve multiple paths or delegate to Rust already.
Do not calculate a completion percentage from these counts.

This snapshot used TypeScript call expressions in tracked sources outside
the public browser directory, excluding top-level CLI and TUI files. It
counted registrations on the application and scoped route objects, excluding
four unrelated map operations. It also flagged 241 timer calls, 115 child
process calls, 306 filesystem or database calls and 62 stream or socket
references for review. Aliases and wrappers can hide effects. Follow each
effect to its owner before retiring a service.

| Path | Rust owns now across the migration branches | Remaining work |
| --- | --- | --- |
| Office reads | Clap commands for identity, channels, human inbox and employee lookup use the existing authenticated transport | Port server identity and visibility checks. Exercise an installed employee capsule |
| Terminal chat reads | Clap handles current, unread and exact chat reads. The existing agent command sends and displays the same Rust workflow, including explicit exact-read acknowledgement | Move laptop TLS and local attachment presentation into the native client, then retire the transitional agent transport |
| Plans terminal reads | Host and boxed HTTP laptop clients share the Rust Plans command and scoped endpoint. MCP uses the same Rust report. A repeated label asks for a plan ID | Move HTTPS laptop certificate handling into the native client and retire the transitional transport |
| Channel directory | Room membership filters, company scope, reply lookup candidates and public discovery use one framed Rust handler | Move authenticated caller resolution, reply visibility and the room store into Rust |
| Room lifecycle | Live room registry and reconciliation, channel and direct-message creation, pair lookup, sidebar order, channel settings, read-cursor advance, membership transitions and profile validation | Replace the web service's room and member projections with native state and move route authorization and delivery into the standalone Rust application |
| Settings and subscription profiles | Settings reads, profile discovery, add, rename, remove and atomic catalogue publication | Move settings writes, CLI mode registry observations and request authorization |
| Plan catalogue | Discovery, canonical login paths, account aliases, session assignment and the explicit catalogue's discovery boundary | Move owner operations and provider observations |
| Plan usage and forecasts | Admit readings, publish fixed five-minute samples, and calculate weekly pace, per-agent burn, backtests and move previews. Classify account-wide limits, assess fallback destinations, forecast rebalance needs, and order staff by disruption | Move provider and cost telemetry, terminal notice parsing, and execution of plan moves |
| Mentions | Matching, paging, and indexed SQLite history reads over one read-only snapshot. Rust returns just the selected message fields | Move membership and the recent in-memory window into Rust |
| Owner account | Current account snapshot under the existing flock, first-setup claim, atomic account writes and policy marker reconciliation | Move the paired public owner and account endpoints into the Rust listener |
| Invited account administration | The Rust account service owns invitations, resets, profile and grant changes, session revocation and read cursors. Its public roster and channel catalog read the existing roster and committed chat database. The installed People page and Clap roster command use that API | Retire the unpaired development writer |
| Shared human channels | Rust checks grants, projects committed room detail and the latest 200 messages, tracks browser attendance and redacts private message fields. The installed browser and `reverie chat read --shared-office` use the same history API | Move message posts, live agent name observations and delivery into the Rust application. Retire the unpaired development adapter |
| Employee journal | Rust validates drafts and citations, owns the existing SQLite journal, and commits entries, corrections, outcomes, indexes and attempt receipts in one transaction. It assembles scoped recall, receipt, map and brief responses, including quote withholding and promise state. The standalone shared Office serves the owner journal page and the Clap journal command uses that API. | The paired Office also uses Rust for current employee eligibility, journal requests and the bounded startup brief. The installed transport supplies authenticated terminal, chat and Board observations. Move worker admission and those live observations into the standalone Rust service. |
| Password credentials | Salt generation, scrypt derivation and verification for owner and invited users, using the existing stored credential format | Retire the direct-development command adapters after it boots through the Rust account service |
| Owner retries | Rust owns admission, source and device buckets, backoff, failure and success accounting, and limits concurrent credential verification | Move admission at the remaining paired public endpoints into the Rust listener |
| Owner password sign-in | Both listeners use Rust to select the account, enforce network and device retry limits, verify the password and decide whether to issue a challenge or browser session. Rust rechecks a remembered device before bypassing the second factor | Move the paired public HTTP endpoint into the Rust listener |
| Owner second-factor challenges | Both listeners use the same Rust challenge store and session issuance. Rust binds the proof to the account and authenticator, retires a used challenge and can issue a remembered device. The native browser registry holds admission during invited roster updates | Move the paired public HTTP endpoint into the Rust listener |
| Browser sessions | The installed Rust front owns token issuance, expiry, revocation and resource-registration continuity for the primary and invited accounts. It resolves the shared HTTP browser principal against the current account and roster, admits limited browsers and revokes the exact credential at sign-out | Move the remaining caller observations into the native service |
| Owner browser streams | Rust binds an admitted owner session to the accepted transport and closes it on sign-out or account revocation. Completed SSE responses release their binding for connection reuse. The front rechecks the account and roster without refreshing the browser idle deadline | Move stream request parsing and subscription state into the Rust HTTP service |
| Office self-identity | The Rust front returns the `/api/office/me` identity from the same browser observation used by shared HTTP admission. The web adapter supplies request headers, in-flight roster change scopes and the primary display profile | Move the remaining profile and human routes into the native service |
| Standalone Office HTTP | The packaged front serves opt-in first setup, password sign-in and rotation, authenticator and recovery-code management, account status, Office identity, device management, sign-out and sign-out everywhere on loopback. It reads the primary display profile from installed company settings | Connect the website to the native endpoints and move the other caller kinds before changing the default launcher |
| First owner setup | Rust owns setup availability, source-based retry limits, password rules, the one-time claim under the installed account lock, audit and browser-session issuance. The paired read and command channels share the same closed-setup state. Both HTTP listeners still return the existing setup response and cookie | Serve the setup endpoint through the Rust public listener when the installed HTTP transport moves |
| Password changes and sign-out everywhere | Both listeners call one Rust implementation to check the current password and optional authenticator, commit the new credential, and revoke older sessions and remembered devices for the selected account. The installed listener sends these commands over an asynchronous inherited socket using the existing Rust session registry. The private read channel continues serving browser observations during credential verification | Move the paired public endpoints into the Rust listener |
| Account audit | The standalone server, paired server and host CLI publish account audit records through one native writer. The writer preserves the existing JSON-lines format and account paths and rejects symlinks, nonregular files and writable log targets shared with other users | Move the remaining audit event decisions alongside their account workflows |
| Authenticator management | Both listeners use the same Rust browser authority, retry history and account transaction to enroll or replace an authenticator, return its URI and QR code, rotate recovery codes, and remove the factor. Rust rechecks the browser before committing and verifies the password for removal. The installed listener carries these commands asynchronously on the private account socket | Move the paired public endpoints into the Rust listener |
| Account status and devices | Both listeners admit the browser and project status and remembered-device metadata from one account snapshot. Device revocation checks the current browser again before publishing. The installed listener also asks Rust if first setup is still available, using the launcher's opt-in and the durable account marker | Move the paired public endpoints into the Rust listener |
| HTTP route access | Exact route matching, browser and limited-account admission, owner origin requirements, restricted credentials, service exclusions, admin route grants and agent session scope. Fastify supplies observed credentials and maps decisions to HTTP responses | Move live identity, delegated grant observation and HTTP transport into the standalone Rust service |
| Session relations and Board grants | Recorded ancestry, watcher lineage for upward input, room-seat authority, keeper/admin list matching, grant precedence and effective Board permissions | Move observation of live session, company and room state and the watcher file to the Rust application service |
| Board cards and publication | Rust owns the Board document, issue and decision rules, PR tracking, schedule pace, assignment queues, resume card selection and the stored-state refresh key. The standalone listener serves exact and filtered issue reads, exact decision reads, and primary-owner issue, PR and decision writes. All standalone writes share the Board lock, revision checks and audit writer. The Clap client handles card writes, PR tracking, and decisions, including exact reads, body digests and choice keys. The paired command forwards to the same Rust client. | Move the live Board observations and full response, remaining commands and imports, and live worker admission into the standalone Rust application. |
| Request principals and worker credentials | Rust selects the caller, retains the private worker key file and verifies signed requests. The installed Office uses Rust to fingerprint saved provider recipes and continuation data, match each published laptop to its employee and check the current terminal. Rust also selects reboot targets and projects the native thread configuration. | Move the actual stock registry and live laptop and terminal ownership into the Rust application. Feed current observations to the standalone listener before enabling its worker routes. |
| Service authentication | The Rust handler checks named service tokens against the private account file and returns a generation-bound principal through the internal channel | Move request custody and the remaining human and employee authenticators into the native server |
| Chat reads and guarded posting | Same-company room admission, own-DM history selection, recent and unread pages selected from the live registry, guarded posting, exact live and indexed historical access, and single-use exact-read receipts bound to the session instance and message version | Move message presentation, live caller observations and durable delivery into the standalone Rust application |
| Chat database and message lifecycle | Opens, validates and backs up installed SQLite. Owns the committed window, rollback, archive transaction, full-text projection and bounded reads. Plans posts, edits, deletions, restores, polls, pins and reactions. Writes the existing audit log before publishing audited changes | Move live message projections, HTTP authorization and delivery orchestration into the Rust application |
| Weekly chat archive and recovery | Rust owns live journal records, compensating voids, compaction fencing, overflow retries, journal inspection and replay, database import and rebuild, and startup receipt reconciliation. Rebuilt databases retain the receipts needed on restart | Move owner-calendar projection and legacy baseline publication into Rust. Move application alerts and retry scheduling to the Rust service |
| Pending terminal deliveries | Validate and reopen the existing SQLite queue, preserve unknown or corrupt databases, and commit queued and uncertain delivery receipts atomically | Move delivery decisions and terminal effects into the Rust application service |
| Last seen and digest positions | Rust owns the in-memory cursors, advance rules, eviction, save batching, and guarded publication of the two existing JSON documents | Supply room observations and retire the locale comparator when the full digest moves to the standalone Rust service |

The native cursor store keeps new reads in memory if a cursor document is
invalid, has changed unexpectedly or lacks private storage permissions. Confirm
the directory is private (0700) and both files are owner-only (0600) before
deploying the cursor change. Preserve the original documents on a refusal.

For isolated qualification, start the checked Linux package with
`reverie-front --office-listen 127.0.0.1:0 --data-dir /absolute/fixture-directory`.
Use a synthetic directory with the installed account format. The front prints
the bound URL and can serve TLS with the same paired certificate and key flags
as the installed launcher. The login endpoints return the normal browser
session cookie. Supply it through standard input to `reverie whoami --session-stdin --json`
with `REVERIE_API_URL` set to that URL. Send the listener's origin to sign out.
Set `REVERIE_OWNER_SETUP=1` to exercise first setup with an empty fixture. The
setup request carries the same origin, username, password and confirmation
as the existing browser form.
The existing office launcher still starts its full application through Fastify.

## Merge plan

Each row is one proposed **PR bundle**. Keep commits independently readable
inside it. Include the API, relevant clients, parity tests, documentation and
retirement of the replaced implementation together. The first two can land
independently. Keep the active office rollout on its pinned release.

Reuse the packaged `reverie-backend` Office transport and the employee selector
from `56b3a899`. That prototype's server was intended for fresh stores. Importing
its separate company database would create a second source of truth.

| PR | After | Issues grouped together | Evidence required to merge |
| --- | --- | --- | --- |
| 1. CI and migration baseline | Current main | One CI run per event, shared cache strategy, slow-test schedule, this inventory and a record of existing checks | Compare job names, release permissions and suite selection. Record warm and cold time, runner minutes and cache hits on comparable commits |
| 2. Office reads and attention | Current main | Native identity, channel list and inbox, recent mentions, forward cursors, room inference for replies and quiet automatic notices | Real authenticated reads, equal timestamps and busy rooms. No private-room leaks, repeated handled notices, hidden acknowledgements or skipped cursor pages |
| 3. Identity and access | 2 | Rust login and session checks, worker identity, scoped grants, membership and exact name resolution for those reads. Remove the corresponding Node guards when traffic moves | Browser and compiled CLI against the Rust service. Deny expired, revoked, ambiguous and cross-company callers before any data leaves |
| 4. Message delivery | 3 | Post and reply, multiple reply links, attachments, read markers, explicit handling, inbox state and reconnect replay | Retry a lost response with its original ID. Verify one post and one attachment, no false acknowledgement, no missed messages after a move |
| 5. Board and check-ins | 3, 4 | Card bodies, scale, consistent JSON, assignment response correlation, decision submission and blocked-work visibility | One click records one decision. Match the right assignee, room, deadline and card. Reject forged, ambiguous or late replies. Preserve every existing card ID |
| 6. Journal and resume | 3, 4 | Save, source validation, corrections, receipts, rules pin, keystones and move summaries | Reopen an existing database. Replay identical saves, keep previous receipts, reject forks and unreadable quotes. Resume with the right card and message IDs |
| 7. Plans and usage | 3, 6 | Sampling, graph history, capacity, grants, plan selection and the move state machine | Compare usage under continuous polling. Resume a held move after restart with the same operation, workspace and employee. Changed authorization must block the effect |
| 8. Sessions and terminals | 3, 6 | Session lifecycle, terminal input and resizing, event streaming, reconnect and liveness. Remove duplicate polling and recovery decisions | Measure input-to-echo and reconnect-to-first-output under load. Disconnect mid-command and prove no repeated input or unwanted restart |
| 9. Laptops and resources | 7, 8 | Continue or rebuild, shared job slots, storage and resource limits, GPU and perf eligibility. Reuse the Rust broker and resource owners | Synthetic Docker canary with real GPU and perf checks. Preserve home, scratch and journal, refuse busy or wrong-generation swaps, retain one operation receipt |
| 10. Supervisor and updates | 5, 9 | Idle detection, held operations, scoped update requests, owner controls and recovery after deployment | Exercise revoked grants, uncertain outcomes and restart reconciliation. Verify backup, network continuity, agent activity and rollback boundaries |
| 11. Remaining server and package retirement | 4–10 | Close the remaining route inventory including integrations, media and background jobs. Remove migrated Node dispatch, obsolete launchers and dependencies | Every supported action has an API and client acceptance case. Boot a fresh and upgraded office with the browser closed. Inspect the shipped closure and prove no service or CLI fallback to Node or Python |

Treat the counts and sequence as planning estimates. Before opening each PR,
name the exact operations and remaining callers. Split a bundle at a durable
state boundary if it would otherwise require two independent migrations or
would prevent a safe rollback. Do not open a separate PR per issue, test or file.

## Working agreement

1. Record the existing request, success, error, scope and persistence contracts
   using synthetic data. Add regression cases for the reported failure first.
2. Put pure decisions in `reverie-core`, wire types in `reverie-contracts`,
   workflows in `reverie-application` and effects in the existing host and
   store adapters. Use the existing Rust HTTP and route boundaries. Keep each
   state transition under one writer. Never run two copies of an effect.
3. Compare read results and run client parity tests. Exercise stale selections,
   revoked grants and a restart after submission. An uncertain result retains
   its original operation handle. A read never marks work complete.
4. Run focused tests after each commit, then the workspace and affected image
   gates on the combined tip. Push the tested bundle together. Record the
   reviewed SHA, affected routes, remaining Node callers, test results and
   installed revision separately. A merged PR does not upgrade an office.
5. Use supported owner operations for a verified backup and a scoped canary.
   Measure both HTTP downtime and time until agents process work. Stop expansion
   on a failed check. After new writes, require a demonstrated compatible
   recovery path before restoring an older binary.

Track progress by workflows usable with the browser closed, data preserved,
and TypeScript policy owners removed. See the [Rust inventory](rust-overhaul.md),
[owner operations](owner-operations.md), [CLI acceptance criteria](../spec/SPEC_0010_AGENT_OFFICE_INTERFACE.md)
and [data compatibility requirements](../spec/SPEC_0007_DATA_COMPATIBILITY.md).
