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

## Paired Rust routes

The paired front serves every connection on the console's main listener as HTTP
itself. It answers the routes listed in
`crates/reverie-front/src/office_http/paired.rs` with the Office handlers and
relays every other request, event stream and WebSocket to the console
unchanged. A route is listed only when the console keeps no state of its own
for it, so both answer from the same files. An `Every` route is answered in Rust
for every caller, and a console under the paired front has no handler for it.
An `Owner` route is answered in Rust for the signed-in primary owner only, and a
write only with a same-origin `Origin` header; the console keeps answering other
callers. The paired site uses the console's host rule: `localhost`, IP
literals, the bound name, the container gateway aliases, the trusted tunnel
suffixes and `REVERIE_ALLOWED_HOSTS`.

| Route | Claim | Console code deleted |
| --- | --- | --- |
| `GET /api/office/me`, `GET /api/owner/status`, `GET /api/owner/devices`, `DELETE /api/owner/devices/:id`, `POST /api/owner/setup`, `/api/owner/login`, `/api/owner/login/second-factor`, `/api/owner/password`, `/api/owner/logout`, `/api/owner/logout-everywhere`, `/api/owner/2fa/start`, `/api/owner/2fa/confirm`, `/api/owner/2fa/disable`, `/api/owner/recovery-codes` | Every | The console's proxy to Rust: the lane branch of every handler in `owner-auth/routes.ts` and of `GET /api/office/me`, their receipt schemas and request proofs, the front branches of `OfficeAuthService.status`, `deviceList` and `logout`, the `identity`, `logout` and device-list frames of the session lane and the seven sign-in operations of the mutation lane. The console registers none of these handlers and serves the sign-in pages only. Its account service stays for now as the session source of the route tests; see below |
| `GET /api/company/employees/:id/journal` | Every | The owner page handler in `employee-journal-routes.ts` and its route test |
| `GET /api/plans/allocations` | Every | The handler and its employee roster hook in `plans-routes.ts`, and the route tests. `PlanService.allocations()` stays for plan moves; its tests now call it directly |
| `POST /api/plans/accounts/:id/login`, `POST /api/plans/login-all`, `GET` and `DELETE /api/plans/logins/:loginId`, `POST /api/plans/logins/:loginId/code` | Every | The five handlers and their owner hook in `plans-routes.ts`, `account-login.ts` (the console's sign-in service) with its test, the `OfficePlanLogins` native class, and the server's provider binary wiring for it |
| `GET /api/experts`, `GET`, `PUT` and `DELETE /api/experts/:id`, `PUT /api/experts-settings`, `PATCH /api/experts-settings/hiring-limits`, `GET` and `PUT /api/company/employees/:id/hiring-permission` | Every | The eight handlers in `expert-routes.ts`; the state schemas, hire-transition checks, seed reader and cached file copy of `experts.ts` (its `ExpertStore` is now an adapter over the Rust store); the route cases of `experts-api.test.ts`. The hiring, hire-request, retirement and budget-stop cases stay and reach the file through the adapter |
| `GET /api/board/identity`, `/issue-context`, `/waiting`, `/issues`, `/issues/:id`, `/decisions/:id`, `/milestones`, `/wins`, `/blockers`, `/marks`, `/agents/:memberId`, `/polls/:roomId/:messageId/note`; `POST /api/board/issues`, `PATCH /api/board/issues/:id`, `POST /api/board/issues/:id/track`; `POST /api/board/milestones`, `PATCH /api/board/milestones/:id`, `POST /api/board/wins`, `POST /api/board/blockers`, `POST /api/board/blockers/:id/clear`, `PUT /api/board/marks`; `POST /api/board/decisions`, `PATCH /api/board/decisions/:id`, `POST /api/board/decisions/:id/choose`, `POST /api/board/decisions/:id/clear`; `PUT /api/board/agents/:memberId`, `PUT /api/board/polls/:roomId/:messageId/note`; `POST /api/board/import` | Every | The handlers of these 28 routes in `board-routes.ts` with their write, audit, authorization and note helpers (588 lines to 158), and the route tests that exercised them. `GET /api/board` and `GET /api/board/capabilities` stay with the console; see the Board row below |
| `GET /api/mux-sessions`, `POST /api/mux-sessions/reconcile`, `POST /api/mux-sessions/stats/start`, `POST /api/mux-sessions/stats/stop`, `DELETE /api/mux-sessions/:sessionId` | Every | `web/routes/mux-routes.ts` and its route tests; the console's process-tree kill (its `ps` snapshot, descendant walk and signals) and the pane-target and descendant checks of `signal-target.ts`. The owner ends the session (`Effect::End`, `reverie_core::pane_end`) and publishes it as ended; the console announces `mux:killed` and ends a remote or in-container session it alone reaches |
| `GET /api/chatrooms/search`, `/retired`, `/phone-status`, `/:id/history/:messageId`, `/:id/emotes`, `/:id/emotes/:name/image`, `/:id/files/:fileId` | Owner | None yet: the console still answers invited people and agents on these reads |

For `GET` and `PUT /api/tab-layout`, the console admits the owner and runs the
live layout transaction under its existing owner lock. Rust validates the edit
envelope and serves the public success, conflict and validation replies. The
paired front consumes the private outcome from the console and strips the
internal header from public traffic.

A caller the console admitted with an agent or service header on the journal
and allocation routes now gets the Office's 403 "Use your human login" in
place of the console's own 403 text. The expert routes admit every caller the
console admitted, with its replies; the experts row below lists what differs.
The console's hiring code still writes `experts.json`, through the Rust store:
it reads the file for every decision and replaces only the state it read, so
both writers publish under `experts.json.lock` and neither holds a copy. A
route stays with the console while it keeps an in-memory copy Rust would
bypass: chat writes until the delivery worker moves.

The terminal list, reconciliation and statistics toggles ask the terminal owner
the front holds, which already kept the registry, the reconciliation and the
sampler. The console learns of each change from the owner's events, so it opens
its lane when it starts rather than at its first request. These routes admit the
signed-in owner by the shared rules. In separate-workspace mode the console also
required an administrator, a role only its own sign-in knows, so the Office
answers 409 there for everyone. A statistics toggle no longer fails with the
console's lane: the front answers it from the owner it holds.

Plan sign-ins have one holder. The front's Office keeps the only registry of
running sign-ins and their provider panes, so the five routes moved together
and the console's registry was deleted with them.
The console's plan fallback still needs one fact from them: when the owner
last signed a plan in on the Plans page. The Office writes that time to
`plan-sign-ins.json` under `plan-sign-ins.json.lock` when a sign-in ends
signed in, and the console reads the file again for every fallback decision
through `officePlanSignedInAt`, keeping no copy. A time the Office could not write is kept with
the finished sign-in and written when the owner cancels it or starts the
account's next sign-in. The record survives a
console restart, which the console's in-memory map did not. The routes admit
only the owner's own browser, as the console did: an agent, a service token, a
laptop and an invited person get the request policy's refusals, and the
owner's browser speaking for a session gets the route's 403. What differs:

- The provider clients are `claude` and `codex` on the front's `PATH`. The
  console also searched the owner's login shell and common install
  directories. The packaged launcher puts both on that `PATH`.
- A code body must be `application/json`; another content type is 415, and
  malformed JSON is 400 without an error code. The console's 400 for a body
  that failed its schema is unchanged, with the same first issue.
- Separate-workspace mode gets 409; the console answered there for its
  administrator.
- The front ends its running sign-ins when the console's session ends.

The other plan routes were examined and stay with the console. Each would
need the console to keep feeding the Office a copy of state the console still
owns, so they move with the whole plans subsystem:

- The account catalogue: `GET` and `POST /api/subscription-profiles`, `PATCH`
  and `DELETE /api/subscription-profiles/:id`. The catalogue file itself is
  already written by Rust code alone, which the console calls. But the list
  names the CLI modes that run on each account, and the console's CLI registry
  decides those: the Office would need the console to publish them for it. A
  removal is refused while a session or an employee is on the account, and the
  console's live sessions decide that: the Office has only their saved copy,
  which lags a session that has just started.
- `GET /api/subscription-profiles/usage` reads each account through the
  console's provider reader and its cache, which the Plans rows and the
  scheduler share, and stores each reading in the console's memory for the
  rows and the event stream. A second reader in the front would poll the
  providers twice and split that cache.
- `POST /api/plans/moves/:id/status` and `/recent` report a move from the
  console's memory: the flights in progress, the source retirements and the
  recoveries of this console run. The Office's reader has the journal only and
  reports a move as a restarted console would. Status also answers a worker
  with a recovery header from that memory.
- `POST /api/plans/moves/preview` asks the console's move executor, which
  covers local and Docker sources. The Office's preview knows Docker sources
  only and refuses differently.

The Board has two writers too. The Rust Office saves every Board route's
change, and the console still saves assignment status. Both replace
`board.json` under `.board.json.lock` and only over the exact file they read.
The console's `BoardStore` keeps the parsed Board as a memo of one file: before
each read and each update it asks the native revision whether that file is
still the Board (one `stat`), loads again when it is not, and then runs its
change listeners, which re-announce the rooms whose seat focus moved and
broadcast `board:changed`. A one-second sweep does the same when nothing reads.
An update that loses the race is made again on the winner's Board. The file's
identity is the change notification: the front has no channel that pushes to
the console, and the Board page polls `GET /api/board?known=`.

### Sign-in and account routes

The paired front answers the sign-in and account routes for every caller,
signed out or not. `paired/console.rs` applies the request policy the console
ran in a hook before its handlers, with the same `office_access` decisions,
statuses, texts and error codes. A limited login keeps its route list whatever
the owner policy is. While sign-in is enforced, an agent, a service token and a
laptop reach only the public routes (status, setup, both sign-in steps and
sign-out) and get 401 "Sign in as the owner" or 403 "Only the owner may do
this" on the rest. The handlers in `account_routes.rs` then apply the console
handlers' own rules: 403 "Use your human login" for a request that also carries
another credential, 403 "Requests must come from this console" for another
origin, and 403 "Setup must come from this console in your browser". The
standalone Office uses the same handlers.

Cookies carry the console's attributes: `HttpOnly`, `SameSite=Strict`, `Path=/`
and seven days for the session, `Path=/api/owner` for a remembered device. The
paired listener speaks plain HTTP behind an HTTPS tunnel, so the paired front
marks a cookie `Secure` unless the browser named a loopback host, as the console
did. Retry buckets, lockouts, the setup limit and audit lines use the client's
address from the accepted connection, which is the address the console read.

A session that ends in Rust closes what the console serves for that browser.
The paired Office shares the front's custody of browser connections and asks it
to close every connection of a browser that is no longer signed in, after each
sign-out, password change, second-factor change and device revocation. The
console binds an owner's event streams and WebSockets there, as before, and
they close at once. The console also holds private sockets for an owner
operation in flight, which the front cannot see. Its sign-out handler closed
those at once; a console under the paired front now re-checks them every second
(`PAIRED_SESSION_SWEEP_MS` in `owner-auth/policy.ts`). A console on its own
still ends sessions itself and re-checks every minute.

A claimed route is answered at every address the console served it at. The
paired front strips the reverse-proxy mount (`REVERIE_BASE_URL`, which
`reverie web` sets from `--base-url` before it becomes the front) and reads
`/api/v1/...` as `/api/...` before it looks for a claim, as the console's URL
rewrite does (`paired/aliases.rs`).

The console serves no sign-in endpoint. `owner-auth/routes.ts` registers the
three pages and their script, and nothing under `/api/owner`. The handlers it
kept for a console without the front are deleted from the product (see "The
front is the only listener" below).

The console's account service is not deleted yet. `OwnerAuthService` and
`OfficeAuthService` still hold the direct paths for setup, sign-in, the second
factor, passwords, devices and their own session table, and every
`ownerIdentityInFront()` branch that falls back to them. No product path
reaches them: a served console always has the front's lanes. They stay because
about fifty route tests assemble the console's policy and routes in their own
process, with their own account store and clock, and call them through
`inject`. Those tests register the old handlers from a test fixture
(`apps/web/test/helpers/console-sign-in.ts`) to get a session. Deleting the
service means moving each of those tests behind a real front
(`startBehindFront`) and signing in there, as the server tests already do. Two
things have to be settled first: the tests that set the service's clock to
reach an expiry need a way to do that against the Rust session table, and the
tests that give the service a store path of their own need the front's data
directory layout.

The paired answers differ from the console's in these cases:

- A host the site does not accept gets the Office's 421 "Use the Office
  listener address", and a state change from another origin gets its 403 JSON
  "Requests must come from this console", in place of the console's plain-text
  403 lines. This is the same for every claimed route.
- A laptop credential is not verified on these routes. The console answered a
  refused one with 403 "Docker worker identity refused"; the paired front gives
  it the answer a valid one gets, which is a refusal on every route but the
  public ones.
- Under the `log` policy the console wrote an hourly `policy_would_deny` audit
  line for a request the enforced policy would refuse. The paired front writes
  none for these routes.
- The Office refuses a body that is not a JSON object of the expected fields
  with 400 or 415. The console coerced each field to text.
- `HEAD` on the three reads and a percent-encoded form of a path are not
  claimed. The console answered them. A console under the paired front has no
  handler left for them.
- The primary owner's display name and avatar in the status and identity
  reads come from `company.json` on disk. The console sent the copy in its
  memory, which is the same once the console has written a change.
- The legacy Basic gate (`REVERIE_PASSWORD` and the separate-workspace user
  table) does not run before these routes. While sign-in was enforced the
  console already let the public sign-in routes and a signed-in browser past
  it. Under the `off` and `log` policies it asked for the Basic password
  first; the paired front answers without it, and sign-in still needs the
  owner's own password.

### The front is the only listener

`reverie web` always becomes `reverie-front` in the same process, and the front
runs the console as its child. The console has no listener of its own:
`WebServer.start()` takes the front's channel, and `startWebServer` refuses a
process that is not the front's child. Deleted from the console: Fastify's
`listen` call and its HTTPS option, the second HTTP or HTTPS server the Docker
bridge listener created, and the `REVERIE_NATIVE_FRONT` selection in
`rust-front/launch.ts`.

- **Which binary.** `REVERIE_NATIVE_FRONT_BIN`, which the Nix launcher sets. A
  source checkout without it uses its Cargo workspace's own build, the newer of
  `target/release/reverie-front` and `target/debug/reverie-front`
  (`CARGO_TARGET_DIR` is honoured). With neither, the command names the build
  to run and exits 78 without serving.
- **TLS.** The launcher passes the data directory's `certs/server.crt` and
  `certs/server.key` to the front. The console still writes that self-signed
  pair when `--https` is given and none exists; the front reads it at the TLS
  bind. Before this change the front was never given the paths, so `--https`
  behind the front refused to bind.
- **Development runs.** The front starts Node with the entry script alone. A run
  under a loader (`tsx src/index.ts web`) carries its Node flags to the child in
  `NODE_OPTIONS`, and the child restores the operator's own value before it
  starts anything else.
- **The old selection.** `REVERIE_NATIVE_FRONT` is read by nothing in the
  console. The image still sets `REVERIE_NATIVE_FRONT=1` (`nix/image.nix`)
  because the deployment model refuses a candidate image without it, and an
  updater that is already installed applies that rule to the next image. Remove
  the variable from the image and the model together, in a release after every
  installed updater has stopped checking it. `reverie service install` was
  already retired; a unit file written by its `--native-front` option sets the
  same variable and keeps working.
- **One front per data directory.** The front holds the data directory's input
  lock, so a second `reverie web` on the same directory exits instead of
  serving beside the first.
- **Off Linux.** The front gives the console its account lane on Linux only. A
  console elsewhere starts and serves, and has no sign-in endpoint, because the
  console no longer has one of its own. The shipped office runs in Docker on
  Linux. Supporting another platform means porting the lane, not restoring the
  console's handlers.

Tests start servers the same way. `apps/web/test/helpers/front.ts` is the one
place a test gets a front: `frontBinary()` returns the binary the Nix check
provides (`NIX_REVERIE_TEST_FRONT`), else the checkout's Cargo build, which it
builds when there is none. `startBehindFront(server)` starts a real front on
the test's data directory and joins its four private sockets to the test
process, so a test that keeps the server in its own process is still answered
by Rust on every claimed route. `throughFront(server, request)` asks the
front's socket for a route the console has no handler for. One process has one
server behind a front at a time.

Not moved: fixtures that assemble a few routes on a bare Fastify or `http`
server and call `listen` themselves (for example the browser input journal and
worker status wire harnesses, and `test/rust-front/direct-child.ts`, which is
the Node side of the front's own adapter qualification). They are stand-ins,
not the product's server, and no claimed route is registered on them.

### The terminal lane

Sessions and terminals move to Rust as one subsystem, in stages. Until the
console's own session code is deleted, it reaches the Rust owner of terminal
state over a private lane instead of keeping a second copy. Stage 0 adds the
lane and gives it one tenant, process statistics. No route is claimed in this
stage: the console still answers `/api/mux-sessions` and its two statistics
toggles, and still sends `mux:statsUpdated`. Stage 2 moved the list,
reconciliation, both toggles and the end of a session to the front (see the
routes table); the console still relays `mux:statsUpdated` and announces
`mux:killed`.

- **Owner.** `reverie_application::office_terminals::OfficeTerminals`. The
  standalone Office and the paired front each make one. Under the paired front
  the same object serves the console's lane and the Office handlers. Its
  `ProcessStatistics` actor owns the sampling interval. It reports a pane only
  when the live tmux socket shows that session name with that process id, and
  the standalone inventory (`office_http/mux.rs`) reads through it too.
- **Transport.** On Linux, with a data directory, the front gives its child a
  socket pair on descriptor 6 and sets `REVERIE_FRONT_TERMINALS=1`, as it does
  for the account lane on descriptor 5. Descriptor 7
  (`REVERIE_FRONT_TERMINAL_READS=1`) is a second socket pair for synchronous
  reads, and descriptor 8 (`REVERIE_FRONT_TERMINAL_STATE=1`) is a read-only
  file holding the owner's published state. Both are described under
  Synchronous reads.
- **Contract.** `reverie_contracts::terminal_lane_v1`. A frame is a four-byte
  big-endian length and one JSON document of at most 64 KiB, in both
  directions. The console sends `{version, id, op}`. The owner answers each
  request once by id, in any order, with `{version, id, generation, reply}` or
  `{version, id, generation, refused: {status, error}}`, and pushes
  `{version, generation, event}` between answers. Unknown fields are refused at
  every level. A document that is no request is dropped and answers nothing; a
  sound envelope with an operation the owner does not serve is refused by id
  with 400.
- **Operations.** `statsStart {intervalMs}` (500 to 60,000 ms; a second start
  replaces the first), `statsStop`, and `statsRead {panes: [{muxName, pid}]}`
  for at most 256 panes. The event is `stats {rows}` with `muxName`, `pid`,
  `memoryMB`, `cpuPercent`, `childCount` and `updatedAt`, at most 256 rows.
- **Generations.** The owner counts every change the console may have observed
  and stamps each frame with the count. Starting or stopping the sampler
  advances it. The console drops an event older than the newest answer it has
  read, so no sample follows a stop. That count orders frames and says nothing
  about one session. Each session has a generation of its own, carried with
  its id as a `Registration {sessionId, generation}`. It starts at one,
  advances whenever the pane behind the id is replaced, and never goes back
  within one owner process. A command names the registration its caller read
  and is refused with 409 "Terminal session was replaced" when the session has
  moved on, so an effect prepared against one pane never reaches its
  successor.
- **The owner never waits on the console.** A handler reads owner memory and
  makes bounded tmux and process-table reads. At most 32 requests are in
  flight and the next is refused with 429. One writer task sends the lane's
  frames and always finishes a frame it began. A console that stops reading
  holds that writer and at most 32 answers; its further requests are refused
  as busy, and an event it has no room for is dropped and replaced by the next
  sample.
- **Self-healing (SPEC_0012).** The descriptors are inherited once and cannot
  be reopened, so a lane ends only when its descriptor does: when the console
  closes it or either process exits. Nothing else is fatal.
  - A request the owner does not answer within the console's deadline (12 s on
    descriptor 6, 2 s on descriptor 7) fails alone with 503. Its late answer
    is skipped by id.
  - A frame that cannot be decoded is dropped. Its length still says where
    the next frame begins. If it names a waiting request, that request fails
    with 503.
  - A length no frame may have, or a frame left unfinished for two seconds,
    means the reader has lost its place in the stream. It writes `ASK`
    (`FF FF FF FF 01`) between two of its own frames and discards what it
    reads up to `MARK` (`FF FF FF FF 02`). A side that reads `ASK` writes
    `MARK`. Four `0xFF` bytes occur in no frame: a length prefix starts with a
    zero byte and JSON is UTF-8. A side that is still lost asks again every
    two seconds, because its ask can be lost in what the other side discards.
  - The front supervises the task of descriptor 6 and the thread of
    descriptor 7. One that dies is started again on the same socket, adrift,
    and asks.
  - That restart, and the refusal below, apply where the front unwinds a
    panic, as test builds do. The release front is built with
    `panic = "abort"` and keeps it: a panic ends the front and its console
    together. Recovery from that is the process supervisor's job. A promoted
    office container runs with Docker's `unless-stopped` restart policy
    (`reverie-deployment` `promote_trial_restart`), so the container starts
    the front again; a trial container has no restart policy, so a front that
    aborts fails its rehearsal. Handlers therefore refuse rather than panic:
    nothing on a lane unwraps request data.
  - A request whose handler panics is refused alone with 503 and the lane
    serves the next one. A synchronous request that was begun on a thread
    that died is answered "Terminal request outcome is unknown" (503) when
    the console writes it again, and is not carried out a second time.
  - After either side has found its place, the console fails the requests
    that were in flight with 503 and asks again for the sampler the owner had
    last acknowledged. A synchronous read changes nothing, so it is written
    again up to three times.
  - Only a finished descriptor, which means the front has gone, takes the
    statistics routes to 503 for good. The console then lists sessions without
    statistics, sends one `mux:statsUpdated` without statistics, and keeps
    serving every other route.
- **Synchronous reads.** The console reads terminal state synchronously in
  many places. Two paths serve that, and neither waits on the console's event
  loop or on the stream channel of descriptor 3.
  - *Published state, descriptor 8.* The owner writes what the console reads
    most into a memory file before it answers or announces the change. The
    file starts with a 24-byte header (sequence, length, slot and a fixed
    mark) and has two 16 MiB slots. A publication writes the document into
    the slot the header does not name and then replaces the header. The
    console holds a read-only description and reads the header, the document
    and the header again, and reads once more if the header changed. It keeps
    the decoded document with its sequence and returns it only while the
    owner's header still names it, so every read is checked against the owner.
    A read wakes nobody. `State` is `{version, generation, sampling}` today.
    The inherited description is read-only, but that is no protection: the
    console can reopen the file read-write through `/proc/self/fd/8`. What
    it could write would mislead only itself, because the owner never reads
    the file back.
  - *Read lane, descriptor 7.* One `{version, id, op}` read at a time with the
    lane's framing, answered while the console blocks. A dedicated thread
    serves it with a handler that is not `async`. `status` is the only read
    today. This path is for reads the owner must execute, such as a bounded
    tmux read.
  - *Decision (Dec 19).* The published file is accepted for memory reads.
    Rust stays its only writer. The console reads it in place, checks the
    owner's sequence on every access and keeps no copy that could outlive a
    publication. Descriptor 7 stays for the reads the owner must execute. A
    console that never drains the stream channel keeps its sampler: a sample
    it has no room for is dropped and nothing is turned off for it
    (SPEC_0012).
  - *Why two.* A socket read costs two context switches. With a real console
    child at 2,000 reads a second and descriptor 3 saturated, its median was
    40 to 80 µs, but its 99th percentile followed the host scheduler: 119 µs
    to 2.8 ms over four runs on a loaded host. The published state measured
    23 to 58 µs at the 99th percentile over four runs, flowing or blocked.
    The Rust CI job supplies pinned Node and explicitly runs the otherwise ignored test
    `memory_reads_stay_under_a_millisecond_…` in
    `crates/reverie-front/src/terminal_lane/reads/tests.rs`. Its
    `terminal-read-timings` artifact records all four cases.
- **Console client.** `apps/web/src/rust-front/terminals.ts` for descriptor 6,
  `terminal-reads.ts` for descriptor 7, `terminal-state.ts` for descriptor 8
  and `terminal-lane-framing.ts` for the shared framing. It holds no session
  state: each sample is joined with `mux.getSessions()` when it is sent.
  `test/helpers/front.ts` relays the sockets and opens the state file for a
  server that runs in the test's own process.

#### Stage 2: the mux owner

Stage 2 makes the Rust owner the only owner of the terminal multiplexer. The
registry has moved: behind the front the Rust owner holds it, restores it from
`mux-sessions.json` at boot and is that file's only writer. The tmux effects
on the Office socket have moved too: the console's `TmuxManager` still decides
when to create, respawn, kill, type into and capture a pane, and asks the owner
to carry each effect out. The front serves all five mux routes.

Landed:

- Synchronous reads and lane self-healing, described above.
- `office_terminals::sessions`. The registry of sessions. A `Record` keeps a
  row's properties as a JavaScript object keeps them: in creation order, with
  a property that is present and undefined holding its place.
  `Sessions::document()` is byte for byte what the console's
  `JSON.stringify(rows, null, 2)` gave for the same rows. Fields this version
  does not use, such as `respawnConfig` and `ralphEnabled`, and fields it does
  not know are kept and written back. A saved row without a sound session id
  cannot be addressed and is also written back unchanged.
- `office_terminals::metadata::MetadataPublisher`. The transport of
  `reverie_store::mux_metadata::queue::Queue` that the console's
  `mux-session-metadata-store.ts` was (now a test helper of the fake owner): ordered writes, automatic retry of a
  write that failed before it replaced the file, the incident a write of
  unknown outcome opens, and the receipt of its reconciliation. The queue
  itself is unchanged, so statuses, incident ids, receipts and the file's
  grant selector keep their values.
- `office_terminals::mux`. The owner of the registry, over a `Host` trait for
  what it asks of tmux and the machine (the reconciliation report, the pane
  report, the clock, the working directory), with a fake host in its tests.
  It restores the saved file without asking tmux and without writing; it
  writes after every change it accepts; it reconciles with tmux, keeping the
  `restored-` discovery rule of `reverie_core::terminal_reconcile`; and it
  reads pane exits, on request and on its own interval. Reconciliation types,
  starts and respawns nothing. It is refused while a create or respawn holds a
  claim, and it changes nothing when tmux did not answer or the registry
  changed during the read.
- The registry in the published state. `State.mux` carries each session with
  its `Registration` and the generation it was registered at (`born`), the
  claims held, the pane exits seen, and the publication status of the saved
  file. The console reads all of it in place.
- The front and the paired console share Rust mutation claims. Each claim
  records its claimant. A console recovering a lost reply can only give back
  its own claim. A front deletion keeps its guard until it finishes, including
  while it waits for tmux. Rust checks the selected registration and launching
  owner before a restart. A worker viewer can only replace a dead pane.
- The console uses `muxBegin`, `muxCreatePublish`, `muxEndPublish`,
  `muxRelease`, `muxAbandon`, `muxRegister`, `muxPut` and `paneExitClear`
  on the synchronous lane. A row crosses as the console's own JSON
  text, so its property order is the console's. The console writes a request
  again after either side lost its place, so the front keeps the last answer
  of the lane and repeats it: a request is carried out once.
- Requests on the asynchronous lane, which the owner may wait on tmux or the
  disk for: `muxReconcile`, `muxFlush`, `muxRepair`, `paneExitsWatch` and
  `paneExitsRefresh`, and the events `muxMetadata` and `paneExits`.
- The console's side. `rust-front/mux-registry.ts` is the manager's registry
  behind the front. It hands out one object per registered row and keeps it
  until the owner drops that registration, so identity comparisons and
  `WeakMap`s keep working; a respawn and a reconciliation update the object in
  place. A change the console makes in place reaches the owner at the next
  save, as that one row, after the view has taken in what the owner changed.
  A console that reads before the owner's first publication asks on the read
  lane, which answers once the owner is there.
  `rust-front/mux-publication.ts` stands where the console's store stood:
  status, flush and incident repair.
- The format is pinned from both sides. `created.json`, `changed.json` and
  `empty.json` under `crates/reverie-application/tests/fixtures/mux-sessions/`
  were written by the console's writer. `sessions/tests.rs` and `metadata/tests.rs` hold the Rust
  registry and publisher to them, and
  `apps/web/test/rust-front/mux-registry-front.test.ts` drives a manager
  behind a real front through the same rows and changes and compares the file
  the owner wrote. That test also starts the front on a saved file beside a
  private tmux server, and restarts the front with two live sessions: the
  file, its modification time and every pane stay as they were, and the
  second owner holds the same sessions.
- The tmux effects. `terminal_lane_v1::Effect` names each one the manager
  needs: session exists, pane pid, pane dead, server pid, liveness, the panes
  of a session, create, history limit, environment, status line, true colour,
  mouse, kill, launch (respawn-pane), keys and paste, teammate input, screen
  text and replay. The owner carries them out on its socket with
  `reverie_host` (`office_terminals::effects`); the console asks on the read
  lane for the ones it waits for and on the command lane for the rest
  (`rust-front/tmux-effects.ts`). A text longer than 8 KiB crosses in parts
  the owner holds (`hold`, `take`), at most 16 texts and 32 MiB, oldest
  dropped first. The manager takes its terminal owner as an argument
  (`rust-front/terminal-owner.ts`); `test/helpers/fake-terminal-owner.ts` and
  `test/helpers/fake-tmux-effects.ts` are the fake owner. The addon's twelve single-purpose bindings for these
  effects are gone, and so are the shell command strings.

What differs from the console's own registry:

- A respawn saves the new process id at once. The console saved it at the
  next change of any row.
- Reconciliation is refused with the same two messages and status 500 as
  before; the owner decides them.
- The repair of a publication incident checks the caller's authority before
  the request and again before the receipt is handed out. The console checked
  it at the instant of the write, which the owner cannot do: a lane handler
  never waits on the console.
- A flush and a repair are bounded by the lane's ten-second answer deadline.
- Identical publication status notices are sent once, and a notice the
  console has no room for is dropped. The status in the published state is
  always current.
- A registry request can fail with 503 when the owner does not answer. The
  registry in the console's memory could not fail.
- Every setenv, set-option and kill-session on the Office socket names its
  session exactly (`=NAME`). The console's `-t NAME` matched a prefix. A
  setenv value ending in `;` keeps it; tmux took the console's as a command
  separator.
- A keystroke or launch request leaves before the caller yields, as the
  console's native child did. The owner starts tmux when it reads the request.
- A failed lane reads as no answer and an unconfirmed change, which the
  manager already handled as a silent tmux.
- A discovered session's working directory is the front's. The console
  inherits it, so the value is the same.
- The front does not start the console when it cannot set the registry up.
  An unreadable saved file is not such a failure: the owner logs it and starts
  empty, as the console did.

One terminal owner. The console has no terminal registry of its own: a
`TmuxManager` takes a `TerminalOwner` (registry, publication, pane exits,
reconciliation and effects), and in production that is the front's owner over
the lanes. A console the front gave no lanes refuses to start its terminals
rather than keep a second backend. Tests inject a fake owner
(`test/helpers/fake-terminal-owner.ts`, installed for every manager in
`test/setup.ts`): the addon's registry, the Rust publication queue in this
process through the store that moved to `test/helpers`, and effects answered
by `fake-tmux-effects.ts`. The manager follows the same launch, input, and
reconciliation paths with either owner. The fake also supplies CLI resolution
and answers legacy remote liveness and external cleanup calls. The addon keeps
`OfficeMuxRegistry`,
`OfficeMuxPublication` and `officePublishMuxMetadata` for that fake and for
the mirror behind the front. Tests of the effects against a real tmux reach a
front's owner (`test/helpers/front-tmux-effects.ts`). Deleted with the no-lane
path: `OfficeTmuxEffects`, `OfficePaneExits`, `officeTmuxSnapshot`,
`officeTmuxReconciliationSnapshot` and `officeLoadMuxMetadata`, the console's
pane exit bookkeeping and reconciliation, and the memory registry.

Stage 2 checklist.

1. The rest of the effects. Landed: the Docker viewer proof (its evidence
   read by the owner, the census check of one window and one pane, and the
   tuple binding the review asked for) and the local provider hooks read
   (`Effect::ProviderHooks`; the addon's `officeLocalProviderHooks` is
   deleted). The two reconciliation snapshots a console without lanes read
   went with that console. The kill moved: the owner
   reads the process tree from `/proc` and signals (`Effect::End`). The
   standalone Office's
   `LivePanes` stays for now: it holds the standalone input objects and
   launch claims, whose identity is input admission, so it joins the owner
   with input in stage 4 rather than twice. (The owner is already made once
   for the front's lifetime, in `supervisor.rs`, and the paired Office
   reaches it.)
2. The deletion of what the console no longer needs behind the front.
   Landed: the console's own registry, reconciliation and pane exits, the
   in-process effects and the addon bindings only they used (see "One
   terminal owner" above). (Deleted before: the five `web/routes/mux-routes.ts` routes, claimed
   `Every`; `docker-viewer-process.ts` and the addon's Docker viewer
   binding; `mux-factory.ts`; and `pane-survivors.ts`, whose read of the
   old pane tree for a mode switch is the owner's `Effect::Tree` and
   `Effect::Survivors`.)
3. The Vitest fake. Landed: `TmuxManager` uses the injected terminal owner
   for all terminal effects. Each Vitest worker installs its own fake owner
   by default and a test can supply its own effect responses.
4. The isolated-office run that restarts the front with two live sessions.
   `test/fixtures/provider-launch-mux.mts` now records each effect as the
   tmux command the console once ran, and every scenario gives the same
   result as before.

What the staged plan did not foresee:

- `LaneMux` is not a thin adapter. Create, respawn, kill and input interleave
  console decisions (admission, the provider publication, the worker viewer
  endpoint) with tmux effects, so the orchestration stays in the console and
  each effect becomes one owner request.
- `mux-metadata-reconciliation.ts` stays past stage 2. Its route evaluates
  authority only the console holds (the company service, the scoped action
  publisher, the owner verifier).
- The addon's registry binding stays until input identity moves in stage 4:
  an input pane's identity takes one of its registrations. Behind the front
  the console keeps a mirror of the owner's registrations for that.
- Three suites inject publication faults by replacing the addon's writer.
  Deleting the console's store needs a fake owner with a publication queue for
  them, or those suites behind a real front.
- The kill crossed as one effect, not as the console's interleaved checks. A
  guarded cleanup (`killSessionIfCurrent`) checks its authority before it asks
  and again before it removes the row; the owner binds the end to the original
  pane process (`only`), so a replaced pane is never signalled, but a change of
  authority while the owner signals is seen only afterwards. The owner reads
  the process tree from `/proc` rather than forking `ps`.
- `DELETE /api/mux-sessions/:id` ended by the front removes the row only while
  it is still the registration the end began with: a respawn meanwhile keeps
  its new pane. The console announces the end when its registry next reads
  the owner's state, which the owner's `muxEnded` event prompts; the state
  names ended registrations, so the console tells an end from a death.
- The no-lane path is not only the Vitest fake. 89 test files build a
  `WebServer` in this process without a front's terminal lanes, so their
  manager keeps the registry, publication and pane exits itself. Deleting
  that path needs one injected terminal owner (registry, publication, pane
  exits, reconciliation and effects) that `WebServer` and `TmuxManager`
  take, with a test fake built from the addon registry. Removing
  `IS_TEST_MODE` alone, with the effects fake answering, fails 112 of 996
  tests in 11 of the 30 manager suites, 85 of them in the two Docker viewer
  suites (the fake answers no viewer proof) and the rest where create and
  respawn now ask the fake for a CLI, a pid or a pane.
- All five routes are claimed. The multi-user admin gate could not move as
  written: the console's separate-workspace sign-in and its roles live only in
  the console, so the Office refuses those routes to everyone in that mode.

#### Stage 3: terminal output and streams

- The front starts and reaps the attach-only tmux client on its own PTY. It
  checks the registered pane before attaching and retires the client when the
  registration is replaced. A pane respawn within the same registered session
  can keep the original client. The console's activity tap observes terminal
  bytes and exit reports over the private terminal lane.
- `GET /api/sessions/:id/terminal/stream?view=browser` supplies the browser's
  fallback when its WebSocket closes. It streams display output from the
  recording after the console checks session access. A fresh stream or an
  interrupted output sequence triggers a replay. The CLI can still watch live
  pane output on the owner-authenticated stream without the browser query.
- The front's connection registry keeps the five-connection limit per session
  and replaces the old connection when the same tab reconnects. The console
  authorizes the private connection and dispatches the existing input receipt
  protocol.
- `reverie_contracts::terminal_api::browser` decodes browser input and resize
  messages and encodes batched terminal output. It preserves input sequence
  tags, uses UTF-16 for the size limits and applies DEC 2026 synchronization
  at the 8 ms batch interval or when a batch exceeds 16,384 code units.
- The viewer PTY and the pinned tmux window have independent dimensions.
  Rust keeps the latest resize for each attachment. Before confirming the
  change to a browser, it checks the original view and session, reads back
  the pane dimensions and verifies the pane process. The socket continues
  to relay input, output and heartbeats while tmux responds. A superseded
  request cannot confirm a new size on a replacement pane.
- The front terminates the browser WebSocket and reads display output from the
  authorized recording. It bounds messages and writes, checks the heartbeat,
  and preserves the browser's JSON and DEC 2026 framing. The attached client's
  output filter handles split UTF-8, focus sequences and terminal modes before
  appending display text.
- Native snapshots, terminal streaming and resize share the check that an
  observed pane still corresponds to its original Office registration. The
  Rust terminal owner checks that registration before and after capturing the
  console's browser replay. The front holds the console session's raw and
  parsed text recordings. The paired front composes `/terminal` using an
  immutable recording snapshot and the capture selected by the console.
  Large captures cross the private terminal lane in bounded parts and the
  front consumes the staged snapshot once.
  It assembles `/output` with the parsed provider messages supplied by the
  console. Both paths keep the existing session access check.
- `POST /api/sessions/:id/resize` and WebSocket resize use the same native
  sizing state. The front tracks desktop claims by connection ID and returns
  the geometry read back from its owned PTY. The console authorizes each
  request against the current session before the front applies it.

#### The Docker viewer proof: threat model

The viewer proof moves to the owner with the tmux effects. It is an authorization
boundary, so its model is written down before the port and is open for an
independent review.

- **What it protects.** A website Docker pane is a tmux client that runs
  `docker exec` into an employee's container. Streaming it, taking its
  snapshot and admitting input act on whatever process sits behind the
  registered row. The proof ties those actions to the process the manager
  itself launched and acknowledged for that row, and to nothing that took its
  place.
- **What it asserts.** That the process observed now is the original one:
  the immutable executable and manifest identity, the process birth time and
  argv, and the provenance of the tmux socket it is attached to, all bound to
  the registered row's placement (session id, tmux name, owner, pid, Docker
  placement, mode, working directory and creation time).
- **What it does not grant.** No create, launch, signal, input,
  native-provider or idle authority. Rust decides the proof and the order in
  which evidence is read. The console holder only binds the result to the live
  row and supplies read-only observations; an observation that cannot be read
  is absent data and its detail never crosses.
- **Adversary.** Code inside an employee container, and any local process of
  the same user that can create tmux sessions or sockets, reuse a pid, or
  replace the pane after the proof was taken. A registered row whose pane was
  replaced must not inherit the proof.
- **What the port must keep.** The proof is taken once, at the acknowledged
  dispatch, and is bound to one `Registration`; a replaced pane has a new
  generation and no proof. Evidence is read by the owner from `/proc` and the
  socket, never accepted from the console. The owner now does this: the
  `Viewer` effects (`terminal_lane_v1::effects`) capture, check and detach
  on the owner, which reads `/proc` and the socket through
  `ViewerEvidence` built from the packaged manifest, and the console's
  `DockerViewerPane` only names the registration and checks its own
  admission before and after each answer. Every refusal is closed: without a
  current proof the Docker viewer is not streamed, and input and resize are
  refused with 409, as the Rust front refuses them today.
- **Open for review.** Whether pid reuse between the birth-time read and the
  argv read can be excluded without a pidfd; whether the socket provenance
  check holds for a socket path replaced after attach; and whether binding
  the proof to the session generation, instead of to JavaScript object
  identity as today, admits or refuses exactly the same cases. Since the
  registry moved, the console's object for a row lives as long as the row's
  registration (`born`) and survives a respawn, as it always did, while a
  `Registration` changes at every respawn; the proof binds to the
  `Registration`.
- **Review (Dec 19).** An independent review closed the first question (every
  observation compares the parent pid and start time, which only increase)
  and the framing (four `0xFF` bytes occur in no frame). It found that a
  generation alone admits more than object identity did: a reconciliation
  changes a row's pid without a new generation, so the proof must bind the
  same tuple input admission binds (registration, tmux name, pid and
  placement). It also asks that the census check one window with one pane
  whose pid is the proof's pane before every stream, input and resize; that
  an exec race count as not ready rather than foreign; and that the socket
  stamp bind the server by its peer credentials or creation time. All of
  these are in place: the proof binds the registration and the row's
  placement (pid included), the client census requires one window with one
  pane whose pid is the proof's pane on the proof's server, a shell caught in
  its exec of `docker` is not ready and keeps its proof, and the socket stamp
  carries the server's pid and birth from `SO_PEERCRED`. A failed repair
  gives up its proof; a dead pane is respawned once the original server is
  confirmed, and the retry checks the client it adopts against the new proof.

Deleted from the console in stage 0: the statistics sampler and its interval in
`tmux-manager.ts` (`getProcessStats`, `getSessionsWithStats`,
`startStatsCollection`, `stopStatsCollection`), their four members of
`TerminalMultiplexer`, `MuxSessionWithStats`, the `statsUpdated` emitter event,
the addon's `officeProcessStats` binding with its typing, and the three tests
that drove them.

What differs from the console's own sampler:

- A pane is reported only while tmux confirms its name and process id. The
  console sampled the process id its registry held and dropped a reading only
  when that registration changed during the sample. It now joins each reading
  to the current registration by name and process id.
- A session whose name is not an Office name (`reverie-` and lowercase
  hexadecimal) has no statistics. The console creates no other name on the
  Office socket.
- The standalone inventory now reports a session that has several panes when
  the saved process id is one of them. It used to report none.
- Under `VITEST` the console returned zeros for every session without sampling.
  A test now gets real samples behind a front, or none without one.
- No data file changes: the sampler reads tmux and the process table and
  writes nothing.

## The laptop agent CLI

An employee runs `reverie agent ...` in its laptop, and so does an agent in a
session of the console image. On a laptop `reverie` is the static
`reverie-worker-client-entry`. It keeps only the worker API context in the
environment, runs the commands it owns in Rust, and starts the bundled Node
client (`worker-client-cli.ts`) for the rest. In the console image `reverie`
is the Nix launcher: it sends `office`, `login`, `logout`, `whoami`,
`channels`, `inbox`, `employees`, `chat` and `terminal` to `reverie-backend
--office` and everything else to the Node CLI (`cli.ts`), which hands the
native agent commands to `reverie-backend --agent`.

Every command needs a session: `REVERIE_API_URL`, `REVERIE_SESSION_ID`, and
either a laptop's private credential file (`REVERIE_WORKER_IDENTITY_FILE`) or
the console's `REVERIE_MUX=1` with the optional password of the data
directory's `.env`. Without one it prints one line on standard error and exits
4. A laptop's call waits up to 90 s for an office that restarted and still
answers 503 "reconnecting".

Exit codes (`apps/web/src/agent-exit-codes.ts`): 0 done, 1 error or
unconfirmed, 2 timeout, 3 the other session is gone, 4 refused. The goal
commands use 0, 1 unavailable, 4 refused and 5 uncertain. With `--json` a
failure of the shared kind prints `{"success":false,"error":"..."}` on
standard output; without it one line on standard error.

### Inventory

Routes are the office routes each command calls. "Data" means `--json` prints
the `data` of the route's envelope, indented by two spaces, and the plain form
prints a summary of the same fields.

| Command | Flags | Calls | Output | Exit codes | Implementation |
| --- | --- | --- | --- | --- | --- |
| `agent capabilities` | `--json` | `GET /api/board/capabilities` (404: `GET /api/board`), `GET /api/publication/credentials`; reads the names in `~/.config/reverie/credentials/github` | JSON: the server's capability report plus `cliCompatibility`, `website`, `github`, `publication`, `commands`, `context`, `handbook`, `memoryGuide`. Plain: fourteen or more summary lines | 0; 4 on 401, 403 or a caller that is not this session; 1 otherwise | Rust (`reverie-agent-cli`) |
| `agent credentials list` | `--json` | `GET /api/board/identity`, `GET /api/publication/credentials` | JSON `{employeeId, sessionId, credentials[]}`. Plain: `name (id) — repositories` a line | 0; 4 on any refusal | Rust (`reverie-agent-cli`) |
| `agent credentials status` | `--json` | `GET /api/board/identity`, `GET /api/publication/credentials/status` | JSON: the status with `success` and `note`, or `{success:false, availability:"unknown", reason, error, note}` | 0; 4 when forbidden; 1 otherwise | Rust (`reverie-agent-cli`) |
| `agent credentials install <name-or-id>` | `--json` | the two list routes, `POST /api/publication/credentials/:id/material`; writes `<name>.json` and `<name>.token` under `~/.config/reverie/credentials/github` | JSON receipt `{installed, state: INSTALLED, UPDATED or ALREADY_INSTALLED, employeeId, sessionId, credential, path, note}`. Never the token | 0; 4 refused before anything was published; 1 unconfirmed after | Rust (`reverie-agent-cli`) |
| `agent github <kind> <repo> <number>` | `--credential <name>` | `api.github.com` (`issue`, `comments`, `job-log`), and the material route with `--credential` | JSON `{repo, kind, number, data, more}` always | 0; 4 on any failure | Rust (`reverie-agent-cli`) |
| `agent publish <packet-dir>` | `--repo`, `-r, --room`, `-C, --cwd`, `--remote`, `--base`, `--identity` (repeat), `--card` (repeat), `--slice` (repeat), `--hold-since`, `--prereq` (repeat), `--hold-ok` (repeat), `--dry-run`, `--watch`, `--min-checks`, `--watch-timeout`, `--json` | `GET /api/company`, `GET /api/v1/chatrooms`, `GET /api/v1/chatrooms/:id/messages`; runs `git` and `gh` | JSON `{success, head, branch, pr, templates, holdOk, watch?}` or `{success:false, findings[]}`; plain progress lines | 0; 4 when a check fails; 2 watch timeout; 1 watch failed | TypeScript |
| `agent seal <packet-dir>` | `--branch`, `-C, --cwd`, `--remote`, `--base`, `--identity` (repeat), `--json` | `GET /api/company`; runs `git`; writes `source.bundle` and `SHA256SUMS` in the packet directory | JSON `{success, head, branch, sha256sums}` or `{success:false, findings[]}` | 0, 4 | TypeScript |
| `agent publish-text <packet-dir>` | `--repo`, `--pr`, `--json` | `GET /api/company`; runs `git` and `gh` | JSON `{success, pr, head}` or `{success:false, findings[]}` | 0, 4 | TypeScript |
| `agent context`, `agent context receipt` | `--json`; `--digest`, `--stage` | `GET /api/agent/context`, `POST /api/agent/context/receipt` | the context snapshot, or the report metadata | 0, 4 | Rust (`reverie-agent-cli`) |
| `agent api <method> <route>` | `--data <json>` | the named `/api/...` route, laptop credential only | the route's reply, as JSON | 0; 4 on 400, 401, 403, 404, 409 or bad usage; 1 otherwise | TypeScript |
| `agent hire-request submit`, `list`, `withdraw` | `--working-dir`, `--reason`, `--mode`, `--model`, `--effort`, `--account`, `--name`, `--position`, `--reports-to`, `--room` (repeat), `--budget-plan`, `--budget-percent`, `--json` | `POST /api/experts/:id/hire-requests`, `GET /api/experts-hire-requests`, `POST /api/experts-hire-requests/:id/withdraw` | Data | 0, 4 | TypeScript |
| `agent escalation show`, `input`, `rebuild`, `plan-choice`, `plan-move`, `close` | `--reason`, `--better-label`, `--better-url`, `--better-reason`, `--outcome`, `--json` | `GET` and `POST /api/company/escalations/:id[/action]` | Data | 0; 4 on 400, 401, 403, 404, 409 and a refused or failed outcome; 1 otherwise | TypeScript |
| `agent office <employee-id>`, `agent restart-employee <employee-id>` | `--in`, `--out`; `--force`; `--json` | `GET /api/company`, `POST /api/company/employees/:id/vacation` or `/restart` | Data | 0; 4 on 401, 403, 409, bad usage or a blocked start; 1 otherwise | Rust (`reverie-agent-cli`) |
| `agent model <employee-id> [model]` | `--effort`, `--json` | `GET` or `PUT /api/company/employees/:id/model` | the model status | 0; 4 on 400, 401, 403, 404, 409; 1 otherwise or a failed change | Rust (`reverie-agent-cli`) |
| `agent wake-employee`, `agent reconnect-viewer`, `agent viewer-status` | `--json` | `GET /api/company`, `POST /api/company/employees/:id/wake`, `POST /api/company/employees/:id/reconnect`, `GET .../reconnect/status` | the recovery report | 0; 4 refused; 1 unconfirmed or skipped | TypeScript |
| `agent docker-policy`, `observe-docker-continuation`, `continue-employee` | `--operation`, `--session`, `--generation`, `--container`, `--image`, `--destination-image`, `--policy-digest`, `--enter-office`, `--json` | `GET /api/company/employees/:id/docker-policy`, `POST .../docker-continuation/observe`, `POST .../docker-continuation` | Data | 0, 4, 1 | TypeScript |
| `agent plan-move force`, `list`, `blocked`, `recovery-status`, `recover-existing`, `cancel-recovery`, `request`, `approve`, `reject`, `status`, `cancel`, `reauthorize` | `--employee`, `--id`, `--handoff-file`, `--restart`, `--json` | `GET /api/company`, `POST /api/plans/moves/force`, `/api/plans/moves/:id/status`, `/resolve`, `/cancel`, `/api/plans/agent-requests...`, `/api/plans/requests/:id/approve` or `/reject`, `/api/plans/agent-moves...` | Data | 0; 4 refused; 1 unconfirmed | TypeScript |
| `agent goal list`, `read`, `metadata`, `create`, `transition` | `--full`, `--grant`, `--input`, `--json` | `GET` and `POST /api/goals...`, `GET /api/goal-metadata/:employee` | closed state summaries | 0, 1, 4, 5 | TypeScript |
| `agent journal save`, `recall`, `map`, `source`, `receipt`, `import-legacy` | see `agent journal save --help` | `/api/agent/journal/save`, `/recall`, `/map`, `/source`, `/receipt/:turn`, `/import` | Data inside `{success, data}` | 0, 4 | TypeScript |
| `agent journal brief` | `--hook-event`, `--json` | `GET /api/agent/journal/brief` | the brief | 0, 4 | Rust (`reverie-office-cli`), started by the entry on a laptop and through `--office-journal-brief-protocol` from Node elsewhere |
| `agent memory` | `--instance` | reads the old memory store with Node's SQLite, and the journal routes | one JSON reply on standard output | 0, 1 | TypeScript; stays until the old store has a Rust reader |
| `agent ls`, `spawn`, `send`, `wake`, `wait`, `read`, `interrupt`, `rm` | `--mode`, `--name`, `--no-ready`, `--timeout`, `--reasoning-effort`, `--bypass-approvals`, `--resume-session`, `--wait`, `--until`, `--no-enter`, `--client-id`, `--seq`, `--match`, `--from`, `--nocase`, `--fresh`, `--tail`, `--full`, `--json` | `/api/v1/sessions`, `/api/v1/quick-start`, `/api/v1/sessions/:id/input`, `/wait`, `/wait-output`, `/last-response`, `/terminal`, `DELETE /api/v1/sessions/:id` | Data, or the text read | 0; 2 timeout; 3 the session ended; 4 refused (own id, short id, control bytes); 1 otherwise | TypeScript; `reverie mcp` shares these functions |
| `agent profile` | `--name`, `--icon`, `--image`, `--clear-image`, `--pronouns`, `--room`, `--json` | `PATCH /api/v1/company/self`, `PUT` or `DELETE /api/v1/company/self/avatar`, the room message route for `--pronouns` | Data | 0, 4, 1 | TypeScript |
| `agent chat digest`, `summary`, `mode`, `rooms`, `join`, `visibility`, `leave`, `say`, `emote`, `poll`, `poll-close`, `poll-results`, `vote`, `delivery-status`, `mentions`, `fetch`, `replace`, `notify`, `pin`, `unpin`, `who`, `status`, `new`, `add`, `voice` | see each `--help` | `/api/v1/chatrooms...`, `/api/chatrooms/digest`, `/api/chatrooms/turn-summary` | Data, or the rendered room | 0, 4, 1 | TypeScript |
| `agent chat read`, `pins`, `pending`, `handle` | see each `--help` | the chat read, pins and notice routes | the rendered page | 0, 4, 1 | The decisions are Rust (`reverie-office-cli` protocols); TypeScript keeps the transport and the renderer |
| `board show`, `card`, `issue`, `track`, `decision`, `notes`, `import`, `schedule` | see `reverie board --help` | `/api/board...` | the card or the Board | 0, 4, 1 | Rust on a laptop (`reverie-office-cli`); elsewhere TypeScript drives the same Rust through `--office-board-write-protocol` |
| `board milestone add`, `win add`, `blocker add`, `blocker clear` | `--title`, `--due`, `--who`, `--json` | `POST /api/board/milestones`, `/wins`, `/blockers`, `/blockers/:id/clear` | Data | 0, 4, 1 | TypeScript |
| `plans`, `plans show <name>` | `--json` | `GET /api/v1/plans?view=terminal` | the account list or one account | 0, 1 | Rust on a laptop (`reverie-office-cli`); TypeScript elsewhere |
| `routine add`, `list`, `show`, `rm`, `enable`, `disable`, `run`, `runs` | `--room`, `--every`, `--daily`, `--weekdays`, `--cron`, `--tz`, `--name`, `--disabled`, `--all`, `--count`, `--json` | `/api/v1/cron/jobs...`, `/api/v1/chatrooms` | Data | 0, 4, 1 | TypeScript |
| `job status`, `job run` | `--slots`, `--sccache`, `--json` | `POST /api/company/jobs`; runs the command | the queue, or the command's own output and status | the command's status; 1 | TypeScript |

### Ported to Rust

`crates/reverie-agent-cli` runs the commands marked Rust above. It has its own
transport to the office (`reverie-http`), the session guard, the 90 s wait for
a restarting office, and output written through
`reverie_contracts::js_json`, so that `--json` prints the bytes
`JSON.stringify` printed. Each command is a function over a fixture of the
office, and the tests that were vitest are Rust tests of the same cases: the
custody fixtures of `credentials install`, every refusal, and that no output
holds token material.

How a call reaches it:

- A laptop's `reverie-worker-client-entry` runs a native command itself, with
  the environment the Node client was given: the worker API context, and the
  fixed `PATH`, `LANG` and `LC_ALL`. It needs the laptop's credential file, as
  every other laptop command does.
- The console's Node CLI still names each native command
  (`apps/web/src/cli-agent-native.ts`) and hands the words to
  `reverie-backend --agent`. The Nix launcher is unchanged.
- The office's client, run by a laptop whose entry predates a command's move
  (`worker-client-follow.ts`), runs that laptop's installed script, which
  still has the command.

`crates/reverie-agent-cli/command-paths.json` lists the native command paths
and the paths the Node client still runs. A Rust test holds the first list to
the Clap tree. A vitest test holds both to the commander tree, so the
`cli.commands` the office reports and the `cliCompatibility.missing` of
`agent capabilities` keep meaning the whole client.

What differs from the Node commands:

- TLS is verified against the platform's trust policy. Node skipped
  verification for every host. An office that listens with its own
  certificate gives its sessions a loopback address, and only a loopback
  address is accepted without an authority.
- A laptop runs its installed native command and no longer the office's copy
  of it. A laptop older than the office reports in `cliCompatibility.missing`
  every command the office has gained, including those it would reach by
  following the office's client.
- Help and usage errors are Clap's text. `--help` exits 0, a usage error exits
  1, and a member no group has gets the same sentence and exit 4 as before.
- A request that could not be sent prints `✗` and the transport's own
  sentence, exit 1. The wording differs from Node's.
- A redirect of `agent github job-log` to a storage address that names port
  443 is refused. Node accepted it.

- `agent model` prints a `restoreAt` only when it is a number of milliseconds,
  which is what the office sends. Node also parsed a date written as text.

Deleted with the first group: `cli-agent-credentials.ts`,
`cli-agent-credential-status.ts`, `cli-agent-capabilities.ts`,
`credential-references.ts`, the `capabilities-standalone.ts` add-on with
`nix/capabilities-addon.nix`, and their vitest files. The office keeps
`publication-credential-status.ts`, which builds the report the status command
reads. Deleted with the second group: `cli-agent-context.ts`,
`cli-agent-office.ts`, `cli-agent-model.ts` and their vitest cases.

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

### Features retired without a port (Dec 18)

The owner decided on Dec 18 that five inherited features are retired rather
than ported. This is stage 1 of the sessions and terminals move in the
[Rust backend roadmap](rust-backend-roadmap.md).

| Feature | Removed | State |
| --- | --- | --- |
| Orchestrator loop | The loop, planner and verifier, 10 `/api/orchestrator` routes, 12 events and the browser panel | Deleted |
| Auto-respawn | The respawn controller and its helpers, the AI idle and plan checkers, 7 routes under `/api/sessions/:id/respawn` and `/interactive-respawn`, 24 events, the banner, the Session Options loop controls and presets | Deleted |
| Ralph loops and the Ralph tracker | The tracker and parsers, the loop, 9 Ralph and fix-plan routes including `/api/ralph-loop/start`, `/api/sessions/:id/ralph-state`, the three case fix-plan and Ralph-wizard routes, 8 plan-generation routes, the task queue, `reverie task` and `reverie ralph`, the panel and the wizard | Deleted |
| `reverie session start\|stop\|logs`, `reverie start` and `session-manager.ts` | The commands and the module, which rewrote `state.json` from the CLI process | Deleted |
| Remote SSH sessions | Not yet removed | Approved for retirement; removed in a later commit |

In all, 38 console routes and 51 SSE events are gone, with about 18,300 lines
of server TypeScript, 7,400 lines of browser source and 17,900 lines of tests.
No Rust code existed only for these features, so none was removed.

Rust owns the subagent roster, transcript read positions, live entry
decoding, tool result matching, directory subscriptions, task descriptions,
polling and idle deadlines. Stopping the monitor retires pending parent
reads and queued directory callbacks. Retired reads cannot publish old
history, update the next registration or consume its tool calls. The console still connects file
observations to registrations, formats history and publishes events in
`subagent-watcher.ts`. The task tracker and
Bash parser also retain console adapters.

Also kept because they are separate features that shared a name or a
screen with a retired one: the tmux pane respawn and its PTY-exit breaker,
usage-limit auto-resume and the prompt cache readout (Session Options, now
under Limits), the run summary, and the context auto-clear notice, which keeps
its saved `respawn_cycle` notification preference.

Saved data is untouched (SPEC_0007):

- `state.json`: the session fields `respawnConfig`, `respawnEnabled`,
  `ralphEnabled`, `ralphAutoEnableDisabled` and `ralphCompletionPhrase`, the
  `ralphLoop` and `tasks` documents and saved `config` keys are carried through
  every rewrite in their saved order. No new value is produced for a new
  session or a new file.
- `state-inner.json` is left as found and no longer opened or written.
- `mux-sessions.json` rows keep `respawnConfig` and `ralphEnabled`.
- `settings.json` keeps `ralphTrackerEnabled` and `respawnPresets`. A save
  from a browser tab that still sends them succeeds and leaves them alone.
- `clis.json` entries may keep the `ralph` and `respawn` capability keys.

`apps/web/test/retired-feature-data-round-trip.test.ts` loads an old
`state.json` and an old `mux-sessions.json` and proves both are written back
byte for byte. The Rust owner of these files must keep the same pass-through.

Replies that changed: `GET /api/status` and the SSE `init` event no longer
carry `respawnStatus`; session state no longer carries `ralphLoop`,
`ralphTodos`, `ralphTodoStats`, `respawnEnabled`, `respawnConfig` or
`respawn`; the run summary no longer records respawn, Ralph, AI-check or stuck
events or their three counters; `PUT /api/config` refuses a `respawn` key.
The standalone Rust session list already omitted the session fields.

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
| Plans quota and terminal reads | The standalone Office serves scoped quota rows over HTTP or HTTPS. The browser and Clap client share account readings and forecasts. The Rust terminal formatter serves both the standalone and paired APIs | Connect the standalone move-impact endpoint and complete native status-line ingestion |
| Plan allocations | The standalone Office uses the installed catalogue, saved sessions and company roster for the owner's allocation view and quota session assignments. The paired web server uses the same Rust binding and grouping rules | Apply the same binding to native move execution |
| Channel directory | Room membership filters, company scope, reply lookup candidates and public discovery use one framed Rust handler | Move authenticated caller resolution, reply visibility and the room store into Rust |
| Room lifecycle | Live room registry and reconciliation, channel and direct-message creation, pair lookup, sidebar order, channel settings, read-cursor advance, membership transitions and profile validation. The standalone Office lists retired sessions for the primary owner (`GET /api/chatrooms/retired`), newest first and restorable while the session is still saved; restoring and forgetting one need the live session registry and stay with the paired console. It lets the primary owner rename a channel, set its topic, placement and wake mode, and archive or restore it. Each change is planned on the committed room record, keeps the stored field order of the console and commits through the chat journal. The primary owner can also create an empty channel and save the sidebar order, which positions every listed channel in one journaled transaction. Making a channel public or private appends the existing audit record and posts the room line with the changed record in one commit. A member's notification choice edits only its seat. The primary owner's read cursor moves through the same room rules and journaled change, and its reply counts what is left unread. The paired handlers in `chatroom-routes.ts` for `POST /api/chatrooms`, `PUT /api/chatrooms/order`, `PUT /api/chatrooms/:id`, `/archive`, `/placement`, `/visibility`, `/members/:sessionId/notify` and `POST /api/chatrooms/:id/read` are superseded for the primary owner and remain until the cutover | Replace the web service's room and member projections with native state and move route authorization and delivery into the standalone Rust application. Admit invited owners to standalone channel management and return the live member view with its replies. Seat members and a coordinator while creating a channel, and serve `POST /api/chatrooms/:id/members`, `DELETE /api/chatrooms/:id/members/:sessionId` and an agent's `POST /api/chatrooms/:id/join`, now that the standalone Office reads a session's mode and chat delivery, once it also queues room briefings and drops a departed member's queued deliveries. A browser already receives the console's refusal for `/join`. Admit a room coordinator to the visibility route and a member to its own notification route once boxed workers reach these writes. Keep an invited person's own read cursor in the standalone Office, tell the owner's other open pages when the cursor moves, and accept a read request that sends no body, which the standalone Office refuses without a JSON content type |
| Settings and subscription profiles | Settings reads, profile discovery, add, rename, remove and atomic catalogue publication | Move settings writes, CLI mode registry observations and request authorization |
| Plan catalogue | Discovery, canonical login paths, account aliases, session assignment and the explicit catalogue's discovery boundary | Move owner operations and provider observations |
| Plan usage and forecasts | Select provider, status-line and saved readings, sample every five minutes, and assemble quota rows, weekly pace, per-agent burn and move impact from one snapshot. Rust records and publishes per-session cost history. The standalone Office uses cached provider quotas and committed costs when it serves plan usage and move estimates | Attach status-line ingestion and scheduled rebalancing to the standalone Office |
| Plan move journal and execution | Rust checks the original source, journal capacity and exact replacement seed, and promotes the move to a running flight after durable publication is acknowledged. Rust selects the flight steps and journal phases and applies edits against the exact durable revision. Before and after stopping the original laptop, Rust reads the saved source's exact container configuration and process identity. A lost stop acknowledgment can be settled by a fresh observation of that same stopped laptop. Rust preserves saved mount fingerprints and governs pool confirmation, replacement container creation and startup, and the fresh resource enforcement check through the installed adapters. Rust matches the identity helper's completed receipt to the reserved container and saved account and conversation material. It orders identity readiness, source reader closure, the fresh account probe, and the final readback. The Rust dispatch sequence requires a fresh observation of a provider-absent target, journals the paid intent, commits the session, room links and Company target through the installed adapters, and checks the exact publication receipts before issuing the provider launch. Rust orders the fresh target and account proofs, readiness publication, and handoff. It can settle a retained Company acknowledgment from the exact live replacement. The paired adapter supplies the Engine and provider input effects. The standalone Office serves owner-scoped preview, history, status and abandonment to the Clap client. Preview checks the saved source, installed catalogue and pinned Docker image. On workers with the native activity probe it confirms an idle provider in the exact live pane | Carry the live checks and remaining effect adapters through standalone force, continue, recovery and supervision. Verify writable commands through the API, browser and Clap client |
| Plan sign-ins | The Office starts, reads, takes a code for and cancels every provider sign-in on the standalone and the paired listener, in private tmux panes it owns, and records each finished sign-in in `plan-sign-ins.json`. The console's plan fallback reads that record | Move the plan fallback controller, the last reader of the record on the console |
| Plan fallback snapshots | Rust owns the installed fallback document, the billing observation cadence and the in-memory usage-limit sightings. The paired Office checks that its snapshot still represents the installed file and confirms each in-flight record before calling the mover. The standalone Office resolves the selected subscription against the same plan catalogue and merges paid-usage sightings from its verified boxed panes | Move the fallback controller's remaining plan observations and move execution into the standalone Office |
| Mentions | Matching, paging, and indexed SQLite history reads over one read-only snapshot. Rust returns just the selected message fields | Move membership and the recent in-memory window into Rust |
| Owner account | Current account snapshot under the existing flock, first-setup claim, atomic account writes and policy marker reconciliation | Move the paired public owner and account endpoints into the Rust listener |
| Invited account administration | The Rust account service owns invitations, resets, profile and grant changes, session revocation and read cursors. Its public roster and channel catalog read the existing roster and committed chat database. The installed People page and Clap roster command use that API | Retire the unpaired development writer |
| Shared human channels | Rust checks grants, projects committed room detail and the latest 200 messages, tracks browser attendance and redacts private message fields. The installed browser and `reverie chat read --shared-office` use the same history API | Move message posts, live agent name observations and delivery into the Rust application. Retire the unpaired development adapter |
| Employee journal | Rust validates drafts and citations, owns the existing SQLite journal, and commits entries, corrections, outcomes, indexes, imports and attempt receipts in transactions. The standalone Office serves the owner journal page, employee receipts, map, recall, exact sources, saves, legacy imports and the startup brief. It rechecks cited room and message versions before returning reads. Saves reserve the chat database against concurrent source edits through journal commit and recognize old unstamped posts from the employee's retired sessions. The brief joins the verified employee's checkpoint, Board assignment and last completion with a bounded recent read of rooms, phone choices, cursors and delivery receipts. The paired server supplies its current summary and Board observations to the same Rust brief assembler. The Rust CLI reads and validates the same brief and renders SessionStart hook output. The TypeScript command passes through the Rust result when it supplies the HTTP transport. Rust also tracks the paired session's context resets. | Move full pending history, replacement validation and the assignment goal consumer into the standalone Rust service. |
| Standalone boxed worker requests | Journal and startup brief requests use the existing image configuration, issued worker token, matching parent header, current employee binding and saved continuation, and a live provider. Rust checks the worker before reading a mutation body and verifies the exact pane and container again before committing the journal transaction. Journal citations and brief references share a room and message-version recheck before response. These routes support shipped Claude, Codex and OpenCode definitions in a boxed single-user Office. | Move the provider registry, additional transport modes and native credential provisioning. Serve the remaining worker routes through the same native boundary. |
| Assignment goals and rules reminders | Rust assembles bounded prompts, evaluates billing eligibility and owns the installed goal records. The standalone scheduler starts and replaces Claude goals from the committed Board and clears a goal it still owns when assignments end or billing changes. It verifies the draft before Enter and the fresh goal before confirming a replacement. The scheduler resumes an owned goal after repeated idle observations and applies the existing background-work delay and resume backoff. Terminal receipts keep clear and replace available after a verified resume. The standalone Office can recover a confirmed paste on the original pane. It rechecks the exact draft and current policy, claims Enter before sending it, and retains uncertain attempts. The boxed helper reports status while keeping pane text on the laptop. Both SessionStart briefs use Rust to check the company setting, find one current rules room the employee can read and provide an exact pin or bounded recent-read command. Rust owns the paired reminder queue and timing. The paired runtime supplies context observations and types the returned line after resets. | Qualify standalone delivery for context resets without a SessionStart hook and retire duplicate paired delivery. Complete externally authored goal pacing and recovery after context changes or sign-in failures. |
| Pinned message reads | The standalone Rust Office selects pins from committed chat for the authenticated employee or permitted human. It rechecks the selected pins before returning them and keeps the owner's cleared DM boundary. The Clap and agent commands share Rust room selection, response validation and terminal presentation. Listing pins leaves seen positions and delivery receipts untouched. | Move the remaining paired HTTP handlers for message mutations into the standalone Office. |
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
| Board cards and publication | Rust owns the Board document, issue and decision rules, PR tracking, schedule pace, assignment queues, resume card selection, and the stored-state refresh key. It also projects live polls, pins, visible poll notes, and items waiting for the owner. The Office answers every Board route except the full view and the capabilities, in the standalone listener and under the paired front: identity, issue context, exact and filtered issue reads, exact decisions, the planning collections, focus and poll notes, the owner's waiting view, and every write (cards, PR tracking, milestones, wins, blockers, marks, decisions, notes and imports). It admits the callers the console admitted, with the console's statuses, envelopes and texts: the signed-in owner; an agent as its employee's one current session, by a laptop's machine credential or, outside the laptop runtime, by the saved session it names exactly; and it refuses invited people, services and anonymous callers through the shared access rules. An agent's Board grants are the owner's flags on its employee record, with the coordinator seat of an owner-made room standing in for an unset flag. The store reads the caller's credential and grants again under the Board lock, before the audit line and after it, so a change is saved only for a caller who could still make it. All writes share the Board lock, revision checks and audit writer with the console's remaining assignment-status writer, whose store follows the file (see Paired Rust routes). Differences from the console: sign-in is always enforced; separate-workspace mode is refused with 409; outside the laptop runtime a named session is checked against the saved `state.json`, not the live terminal table; an unknown caller is refused before the body is read, where the console parsed the body first; a body with another content type is refused with the Office's 415; a laptop the Office is still reattaching after a restart is answered 503 with `Retry-After: 5`; an agent whose session ends during a read is refused instead of answered; `board:changed` and the rooms' seat focus follow a change by up to a second; an unreadable `board.json` is the Office's 503 on these routes, without the console's hold detail. | Move `GET /api/board` and `GET /api/board/capabilities`: they project each employee's live terminal (working, last output, input holds), the plan rows, the build and the laptop CLI's command list, which only the console holds. Then move the assignment-status watcher and delete `BoardStore`, the Board bindings of the native addon that only the deleted handlers used (`officeBoardIssue`, `officeBoardTrack`, `officeBoardDecision`, `officeBoardDecisionExact`, `officeBoardEntry`, `officeBoardNote`, `officeBoardImport`, `officeBoardIdentity`) and their typings in `owner-auth/native-module.ts`. |
| Request principals and worker credentials | Rust selects the caller, retains the private worker key file and verifies signed requests. It validates the image's boxed runtime configuration, holds the original file, and revokes it on a file or selected Office URL change. The installed Office uses Rust to construct native provider probes, compare container incarnations, fingerprint saved provider recipes and match published laptops to employees. A native observer can confirm a live pane through the fixed Docker endpoint while the caller rechecks its selection. Rust also selects reboot targets and projects the native thread configuration. | Move the actual stock registry and live laptop and terminal ownership into the Rust application. Connect the native observer to the standalone listener's worker admission before enabling its worker routes. |
| Terminal observations, input and lifecycle | Rust runs the tmux watcher, liveness and server-PID probes, and boot and manual reconciliation. Startup and the standalone owner's inventory use the same checked reader for saved terminal metadata. The paired console and the standalone inventory read process statistics from one Rust owner (`office_terminals`), which samples on its own interval and confirms each name and PID against the live tmux socket before reporting stats; the console reaches it over the terminal lane and keeps no sampler. The live registry fences captured pane registrations when a PID, name, or registered row changes. It holds exclusive create and respawn claims and permits one metadata publication per claim. Rust owns the installed Office's bounded terminal, text and respawn recordings, and shares an immutable recording snapshot directly with its replay composer. Rust also captures bounded pane text, renders screen and scrollback replays, and prepares the history response. Live output and replay use the same native control rules. Rust retains split controls and tracks the CLI's mouse mode across output chunks. The standalone listener serves owner terminal screen and local scrollback reads on the existing session terminal endpoint. It checks the registered pane before and after capture, then verifies the saved binding and owner session before returning the response. It also dispatches typed keys and stages and pastes text. Rust owns input receipts, sequence watermarks, exit confirmation and single-attempt clean-exit admission. The standalone listener lists the open sessions for the primary owner from the saved documents and one tmux report, described under Standalone session list. | Instantiate the registry with native session rows in the standalone Rust service. Connect the native live filter and recording to the standalone terminal session and move remote scrollback, metadata publication, input authority, composer timing, PTY effects and terminal streams there. Make terminal clients use the Office API. |
| Service authentication | The Rust handler checks named service tokens against the private account file and returns a generation-bound principal through the internal channel | Move request custody and the remaining human and employee authenticators into the native server |
| Chat reads and guarded posting | Same-company room admission, own-DM history selection, recent and unread pages selected from the live registry, guarded posting, exact live and indexed historical access, and single-use exact-read receipts bound to the session instance and message version. The standalone Office serves boxed agents their joined directory, reply-target lookup, recent and unread pages, and exact reads from committed history. An explicit, one-use exact-read receipt clears only its message's pending delivery. The Office rechecks the room, message, worker credential and provider pane before committing that acknowledgement. Workers can inspect their own durable queued deliveries and see hold references only for rooms they can still access. Page reads publish only the delivered page's cursor under the cursor lock. Both reads resolve server-marked owners against current account state. The standalone Office serves the primary owner's channel search (`GET /api/chatrooms/search`) from the same full-text index, limits and cursor as the console, with channel names and the owner's display zone. It also serves the primary owner's browser the chat app's room reads in the console's envelope: `GET /api/chatrooms`, `GET /api/chatrooms/:id` with `since` and `limit`, and `GET /api/chatrooms/:id/history/:messageId`. The room view is built from committed chat: the stored settings, the message tail, the window's message count and newest time, the read cursor, the unread and mention counts, and the cleared-history fields of the owner's own conversation. A seat carries its stored fields with `name`, `hue`, `mode` and `alive` from the Office's session registry and pane listing, `alertMode` from the phone mode files, `pronouns` from the company record, and `focus` and `focusMore` from the Board. The list adds `ownerNames`, the retired sessions and feature flags that name only what this Office serves. The paired handlers in `chatroom-routes.ts` for these three routes are superseded for the primary owner and remain until the cutover | Move the live delivery worker and its wait reasons, page delivery acknowledgements and phone wake evidence, the live room and seat projections, and the remaining agent effects into the standalone Rust application. The standalone room view still lacks these seat fields, which the console takes from its live sessions: `working` (the pane activity recognizer is TypeScript), `viewerHealth` (the console's worker viewer connections), `providerHealth` (the console's provider probes), `pendingDeliveries` and `deliveryWait` (the console's in-memory delivery queue; the durable queue is readable but the delivery worker has not moved). `alive` is left out when the Office cannot list its tmux panes, and `mode` and `alive` for a session the registry does not bind to this Office. A seat's `name` does not yet use names learned from other rooms or from signed messages, and the live name is not written back to the seat. A message is shown as stored: the console also fills a legacy sender's `employeeId`, refreshes a bot's icon and rewrites an attachment `path` to the shared attachment mount. In the list, `pollingModes` is empty because the CLI registry is TypeScript, `search`, `reports` and `notify` are set because channel search, message reports and the room wake setting are served, and `replace` is false until member replacement moves. The chat app asks for history pages only when `search` is set. Not yet admitted to these reads: invited people, who read their granted rooms with their own read cursor; other console owners and the administrator view of their rooms; agents reading their own rooms, a public channel's join notice and `lastDelivery`; and the stall watcher's pending-delivery view of the list. There is no chat event stream, so a page learns of a new message, a moved cursor or changed Board cards at its next read |
| Chat notice dispositions | Rust reads, validates, indexes and atomically publishes the existing notice journal. Boxed workers can commit handled, stale and superseded dispositions through the standalone Office using their exact-read receipts. The Office rechecks the live worker, committed room membership, source version, phone mode and any replacement before publishing. The startup brief applies only current proofs and reopens a superseded request when its replacement changes or loses eligibility. The Clap command `reverie chat handle` and the existing agent command share one Rust exact-read and receipt workflow. The standalone Office serves scoped notice history and bounded bulk selection from committed chat and current disposition proofs. Both command entry points share the Rust history and bulk clients. The bulk client verifies all pages before submitting individual dispositions. The standalone Office serves a boxed worker's hooks `GET /api/chatrooms/turn-summary?fresh=1` with the Reverie notices waiting for the worker (see Standalone hook notices). | Move the pending-message part of the paired hook summary and the digest, live source projections, and remaining chat delivery into the standalone application. The standalone summary lists no pending messages and refuses a request without `fresh=1` until then. |
| Chat database and message lifecycle | Opens, validates and backs up installed SQLite. Owns the committed window, rollback, archive transaction, full-text projection and bounded reads. Plans posts, edits, deletions, restores, polls, pins and reactions. Writes the existing audit log before publishing audited changes. The standalone Rust Office accepts human text and replies in ordinary shared channels and the primary owner's direct conversations. Boxed workers can post text and link multiple replies through the same journaled writer. A guarded employee post checks its selected read position and any newer actionable messages. Rust rechecks the live worker, room, role and reply evidence inside the commit. The primary owner can start a conversation with a verified current session, find existing ones, and read or clear personal history through the native API and CLI. The standalone Office serves a browser poll (`POST /api/chatrooms/:id/polls`) through the same journaled post as a message, with the poll built by the shared poll rules, and the primary owner's message edit, soft delete and restore (`PUT` and `DELETE /api/chatrooms/:id/messages/:messageId`, `POST .../restore`) pin or unpin (`POST` and `DELETE .../pin`) poll close (`POST .../poll/close`) and the owner's reactions (`POST .../reactions`, an emoji checked as the console checks it, or a room emote from the shared emote store) and votes (`POST .../poll/vote`) through the shared audited transition, and rechecks the stored message inside the commit. The primary owner reports an agent's message (`POST .../report`): the report goes in the audit log first, then into the owner's direct conversation with the room's coordinator, opened if needed, worded and timed as the console words it. A new pin is queued to every member without waking them, as the console's pin notice is. An edit re-queues the edited message for the members the original was delivered to; a deleted message's pending deliveries stop being offered. Closing an agent's poll queues its author the results, and the owner's vote on one queues a single note once the votes have settled for three seconds, and none when they end where they began. Both are worded as the console words them and wait in the hook queue (see Standalone hook notices). The primary owner's page reports what car mode did with a message (`POST .../playback`) with the console's body, refusals and `{told}` reply: the author is told once per message, and only while its registered pane takes typed chat. A deleted message's queued notes are withdrawn. The paired `playback` handler and the console's notices to a poll's author are superseded for the primary owner and remain until the cutover. Invited humans with delete, restore, pin or poll-close permission still use the paired console, and so does a coordinator closing another member's poll, whose note names the coordinator. | Move speech handling, live seat updates, automatic delivery and notifications, and the remaining posting warnings into the standalone Rust service. |
| Chat attachments and emotes | `reverie_store::chat_files` reads and writes the directories the console's `ChatFileStore` keeps: one folder per room with its `index.json` under `chatroom-files` or the shared attachments folder, and `chatroom-emotes` with its index. Ids, safe names, the 25 MB file, 2 GB room and 256 KB emote limits, the sweep of uploads nobody attached within an hour, linked shared-drive files and the inline image and video rules follow the console. Existing index entries are carried byte for byte and each file and index is published by one rename. Every name is opened below its held folder without following a link, and an unreadable index is set aside instead of overwritten. The standalone Office serves the primary owner's upload (`POST /api/chatrooms/:id/files`), shared-drive link (`POST /api/chatrooms/:id/links`), download with one byte range (`GET /api/chatrooms/:id/files/:fileId`), and the emote list, image, upload and removal (`GET` and `POST /api/chatrooms/:id/emotes`, `GET .../emotes/:name/image`, `DELETE .../emotes/:name`) with the console's replies and refusals. Writes run under the chat writer, so the sweep never runs beside a post. A file whose only reference is a deleted message is not served until a restore. The reaction check reads emotes through the same store. The paired handlers under "Attachments and emotes" in `chatroom-routes.ts` are superseded for the primary owner and remain until the cutover. A standalone post attaches the room's uploads by id (`attachments`, at most ten UUIDs), each recorded with the console's fields and absolute path, and refuses an id the room has no file for as the console does | Admit invited humans who see the room and boxed workers to files, links and emote reads, and a holder of `emotes.remove` to room emote removal. Tell open browsers when a room's emotes change. Port the one-time import of console-local uploads into the shared attachments folder, and the archive of a removed room's files. Then delete `chatroom-files.ts`, `chat-linked-files.ts`, `http-range.ts` and the paired handlers |
| Weekly chat archive and recovery | Rust owns calendar dates and ISO weeks for both listeners, live journal records, compensating voids, compaction fencing, overflow retries, journal inspection and replay, database import and rebuild, and startup receipt reconciliation. Rebuilt databases retain the receipts needed on restart | Move legacy baseline publication, application alerts, and retry scheduling into the Rust service |
| Chat delivery policy | The paired Office uses Rust to decide pane recipients, wake eligibility, quiet-member filters, polling phone alerts and addressed voice turns. The paired and standalone listeners share the Rust phone-mode store for saved preferences and leases. The standalone employee API serves and updates a signed boxed worker's own timed choice, and rechecks its binding before publication. The standalone Office serves the primary owner's `GET /api/chatrooms/phone-status` and `PUT /api/chatrooms/phone-status/:target`: the owner's own eight-hour lease and the owner's lasting choice for a bound employee, audited before and after the commit as the console does. A coordinator or employee setting another seat's mode, and the live delivery and room refresh that follow a change, stay with the paired console. Native posts record wake consent before chat commits, including when the polling phone view is disabled. Native recent, unread and exact reads apply the same committed phone marker as the paired listener and recheck membership, source and current quiet mode. Reads return only the caller's wake flag. Chat and the mentions feed share one mention matcher. Rust renders join and role-change briefings from current room facts and shares the pane-quoting rules with the Clap client. `reverie_store::chat_hook_queue` keeps the room briefings and Reverie notices that the console's `ChatroomDelivery` keeps in memory for the hook turn summary, with the console's identities and limits (see Standalone hook notices). | Wire dedicated polling-only provider runtime admission into the standalone Rust service. Queue a briefing when the member routes move (`chat_hook_queue::queue_briefing` and `has_briefing` are ready for them) and carry its text in the standalone turn summary once the employee context the briefing names is read in Rust. Wake a member for a notice: the standalone Office queues it and the member reads it at its next turn. |
| Pending terminal deliveries | Rust validates and reopens the existing SQLite queue and preserves unknown or corrupt databases. Standalone text posts stage per-recipient receipts in that queue under the committed chat reservation. Queue readers expose native receipts once they can prove the source message is committed and the recipient can still receive its room. Rollback removes prepared receipts and recovery hides interrupted preparations. Worker status shows queued source IDs and exact reads settle the same durable receipt. Rust generates the bounded room and message pointers from the same ledger rows it marks uncertain in the wake claim. The paired terminal adapter sends that prompt. If any receipt is stale, the entire batch waits while the adapter drops stale identities. Rust rechecks committed source visibility for native receipts under the shared chat write reservation. The packaged worker helper stages only the canonical wake in a focused Claude or Codex composer and issues Enter only when the original prompt remains visible in the same pane. The standalone scheduler selects the current boxed worker, rechecks phone consent before input, and keeps uncertain submissions held across restart. A verified submission settles delivery without advancing the unread cursor. | Retire the paired scheduler after the remaining provider and notification paths can use the standalone Office. |
| Last seen and digest positions | Rust owns the in-memory cursors, advance rules, eviction, save batching, and guarded publication of the two existing JSON documents | Supply room observations and retire the locale comparator when the full digest moves to the standalone Rust service |
| Expert templates and hiring settings | `reverie_store::experts` owns the console's `experts.json`. It checks the whole state against the console's schemas on every read and before every write, upgrades a version 1 file in memory as the console does, and applies the console's rules for retained hires and hire requests to every write. A file the console calls damaged is reported and never overwritten. A missing file is seeded once from `REVERIE_EXPERTS_SEED_DIR`. The text is `JSON.stringify(state, null, 2)` in the console's key order and number format, published by the private document writer under `experts.json.lock`. Refusal texts follow zod 4 and are checked against a recording of the console's former `experts.ts`. The Office serves `GET /api/experts`, `GET /api/experts/:id`, `PUT /api/experts/:id`, `DELETE /api/experts/:id`, `PUT /api/experts-settings`, `PATCH /api/experts-settings/hiring-limits`, and `GET` and `PUT /api/company/employees/:id/hiring-permission`, with the console's replies, refusal texts, statuses and error codes, and the paired front claims all eight for every caller. Callers are judged in the console's order with the shared rules of `reverie_core::office_access`: a laptop's machine credential, the browser session, a service token of the owner account, then a session named by `X-Reverie-Parent-Session`. The owner reads and changes; an agent or a service reads the templates and gets the console's 403 `Only the owner may do this` on every other route; an invited person gets 403 `This login has limited channel access`; a restricted owner gets `PASSWORD_CHANGE_REQUIRED`; nobody signed in gets 401 `Sign in as the owner`. An owner's request that also carries `X-Reverie-Parent-Session` is refused in the route's own owner-only wording and changes nothing. A boxed Office answers a bare session name with the console's plain 403 `Docker worker identity required`, a credential it did not issue with `Docker worker identity refused`, and a laptop it has not reattached yet with the console's 503 and `Retry-After: 5`. Each change appends the console's audit action to `admin-audit.jsonl`: `expert_template_set` with the persona digest, `expert_template_delete`, `expert_settings`, `expert_hiring_limits` and `employee_hiring_permission`. The console's handlers for the eight routes, its zod state schemas, its hire-transition checks, its seed reader and its cached copy of the file are deleted. The console's hiring code reaches the file through the native module: `officeExpertsRead` gives the checked state now on disk, and `officeExpertsReplace` writes a changed copy only if the file still holds the text that was read, under the same lock and the same checks; a lost race writes nothing and the console repeats its change on a fresh read (eight times at most, then 503). Neither side keeps a copy, so neither can undo the other's change | Hiring stays in TypeScript: `POST /api/experts/:id/hire`, the hire request routes, approve, decline, withdraw, retire and the budget stop timer, with the request schemas they parse. The CLI registry is TypeScript, and its entry schema is not ported. Rust knows the shipped CLI ids, and takes the console's verdict on the others from `cli-modes.json`: at start and after every registry change the console writes the custom ids its registry accepted together with the SHA-256 of the `clis.json` bytes it read. Rust uses the list only while that digest matches the `clis.json` on disk; a listed id is a known mode and any other id is unknown, as in the console. Without a matching verdict the earlier rule holds: a mode that is a key of `clis.json`, or any other mode while `clis.json` cannot be read, is refused with 400 `defaults.mode: This Office cannot check a custom CLI mode yet`, and a stored file naming it is served as 503 and left unchanged. The remaining differences from the console: sign-in is always enforced, whatever the console's owner policy says. Separate-workspace mode is refused whole with 409. Where the console's own `REVERIE_PASSWORD` is set, which Rust cannot check, a request with an agent or service header and no machine credential gets the console's 401 Basic challenge. A host the listener does not serve is 421 instead of the console's 403. A session named by `X-Reverie-Parent-Session` outside the boxed runtime is resolved against the saved `state.json`, so a session created since the last save is not yet an agent. An agent's read waits up to two seconds for another worker request and then answers 503 with `Retry-After: 1`. `sessionLive` is the saved view from `state.json`, not the live session table. `storageUncertain` is always false in the Office's replies: the unconfirmed-write fence is the console's own, set when one of its replacements could not be confirmed, and it refuses the console's later hiring writes until that process restarts, as before. A state the console's hiring code changes into one the schema refuses answers 500 `The experts change was refused (nothing was changed)` in place of a zod issue list; the hire-transition refusals keep their texts. The template room check reads the committed chat database, and the employee's session comes from the saved `company.json` with exactly one owner-free record for the id. Audit lines carry the signed-in owner's username and no `ip`. Other console owners and the hires they own are not served. A change needs this console's exact origin and an `application/json` body (415 otherwise). Malformed JSON, or a body with a `__proto__` key, is a plain 400 instead of Fastify's parser reply. Stricter than the console: a seed file over 1 MiB is skipped silently, and a stored file over 64 MiB, nested deeper than 128 levels or not UTF-8 is reported as damaged or unavailable. A console started without the Rust front no longer answers the eight routes |
| Owner CPU decisions for the employees' pool | `reverie_core::docker_owner_resources` holds the rules of the group CPU ceiling and of the CPUs reserved for the owner's system: the proposed ceiling, the kernel `cpu.max` text, the ceiling states, the kernel CPU list format, the topology default and what a reservation leaves each laptop. `reverie_store::docker_owner_decisions` reads and appends the console's two decision journals beside `company.json`, `docker-pool-cpu-ceiling.jsonl` and `docker-cpu-reservation.jsonl`, in the console's line format and key order. It applies the console's custody rules (this user's own regular file with one link, closed to group and others, at most 512 KiB, every line terminated), keeps each box to its own lines, and compares and appends under the console's `<journal>.lock` with the same five-second wait, so the Office and the paired console never interleave a decision. The journal lines and the reservation replies were compared byte for byte with the console's own modules. The store also holds the whole ceiling service behind a `PoolCpu` port: status, approve, apply the approved value and nothing else, and the periodic reconcile. The standalone Office serves the signed-in primary owner `GET` and `PUT /api/company/docker-resources/cpu-ceiling`, `POST /api/company/docker-resources/cpu-ceiling/apply`, and `GET` and `PUT /api/company/docker-resources/cpu-reservation` with the console's envelopes, key order and refusal codes. A request carrying `X-Reverie-Parent-Session`, `X-Reverie-Worker-Identity` or `X-Reverie-Service-Token` is refused 403 `<PREFIX>_REFUSED`, as is a change from another origin. The owner's sign-in and the boxed runtime are checked again around every step, and a decision is appended only while both hold. The paired handlers in `docker-pool-cpu-ceiling-routes.ts`, `docker-cpu-reservation-routes.ts` and `docker-owner-resource-route.ts`, and the decision code in `docker-pool-cpu-ceiling.ts`, `docker-pool-cpu-ceiling-store.ts`, `docker-cpu-reservation.ts` and `docker-owner-decision-journal.ts`, are superseded for the primary owner and remain until the cutover | The Office has no pool controller. Observing the pool and writing `cpu.max` are `observePoolCpu`, `canWritePoolCpuMax` and `writePoolCpuMax` of `docker-contained-resource-controller.ts`: a Docker census of the pool anchor, the fixed helper check, the member inventory, and a `pool-cpu-helper` container that runs `reverie-docker-resources configure-pool-cpu-max` under the controller's writer queue and task journal. None of that is in Rust, and the Office never writes a cgroup file itself. The Office therefore installs the `Unconnected` pool: ceiling status reports `effective: null`, `state: "unobserved"`, `code: "DOCKER_POOL_CPU_OBSERVATION_UNCONFIRMED"` and `writable: false`, a decision answers `approval-saved` and stays pending, and apply answers 409 `DOCKER_POOL_CPU_HELPER_REQUIRED` once a ceiling is approved. The paired console reads the journal on every reconcile, so it applies a ceiling the Office recorded; a standalone Office alone enforces none until PR 9 ports the controller behind `PoolCpu` and runs `reconcile`. The reservation is recorded and reported, and `CpuReservation::in_force` is ready for laptop operations, which are still TypeScript and read the same journal. Status reads the saved `company.json` on each request, where the console reads its live record. Only the primary owner is admitted and the record names no owner, as in a single-owner console; another console owner is refused. Differences from the console: sign-in is checked first, so no session is the Office's 401; an Office that runs no laptops answers the Office's 404; a machine header is refused before the runtime and before the body are looked at, where the console answers 409 `<PREFIX>_UNCONFIRMED` for a runtime that is no longer current and 400 for a malformed apply body first. A body needs `application/json` (415) and at most 16 KiB (413), and malformed JSON is the Office's plain 400 instead of Fastify's parser reply. Mirrored on purpose: a stored journal line the schema refuses answers 400 `<PREFIX>_INVALID_INPUT`, as the console's envelope does. Stricter than the console: a journal line nested deeper than 16 levels is 409 `<PREFIX>_UNCONFIRMED` |

The standalone Office also accepts primary-owner raw input to a registered
local pane. It reserves the tagged operation before sending and records a
confirmed receipt against the exact pane identity. The Clap client reads that
receipt through the same API after reconnecting. An unresolved reservation
continues to hold the session after an Office restart. The owner can inspect the
pending operation and retire its sequence through the API after checking the
registered pane. Retirement withdraws its tmux staging buffer and preserves
the unconfirmed delivery. Rust reads styled composer captures and checks the
entire visible draft and paste markers. Rust decides when to inspect the
composer again, when to retry Enter, and when to settle the check. The
standalone Office performs these checks against the original registered
Claude or Codex pane. Rust also owns waiter capacity, matching and settlement
for the paired Office. The standalone `wait-output` endpoint and Clap client
consume the checked local pane feed, including an optional bounded scrollback
capture.

The paired Office uses Rust to own the provider hook credential, launch
generations, dispatch settlement and admission of lifecycle signals. Rust
also prepares the local tmux session and owns its live history updates. It
issues the bounded tmux command for provider startup and respawn, including the
literal command encoding used by boxed panes. The paired launcher still
supplies the launch program and prepares its provider environment. The
existing launcher supplies a private, digest-only publication for successful
local launches. The standalone listener checks that publication against the
current tmux pane, launch generation, and the saved session. Its `wait`
endpoint and Clap client can wait for a new stop or blocked signal from that
launch. A pending owner stop or input hold ends the wait. A provider recovery
hold requires confirmation of the exact pane through the existing Rust
reconciliation endpoint. The standalone input endpoint and `terminal send
--submit --wait` register the observer before submission, start the wait at
Enter, and confirm the durable receipt for that exact prompt. A tagged retry
returns the confirmed receipt with an ended wait.

The standalone owner's Shell action and the Clap client's `terminal shell`
command can start or respawn a saved local shell tab. The installed and
standalone listeners share Rust shell resolution and login flag selection.
The standalone service records the attempt before creating the pane and
checks the attempt against tmux before publishing the binding through the
shared metadata queue. A restart during publication preserves the durable
hold. The owner can finish publication with `terminal shell --recover` when
the original live pane and saved launch still match. Recovery can preserve
later edits to unrelated metadata rows. Provider-specific startup and
remote worker dispatch still need wiring.

Rust also validates boxed provider observations, compares the exact pane
identity and hook generation across repeat reads, and bounds and redacts
terminal exit diagnostics. The paired Docker engine still supplies the
observed container identity. Laptop images that declare the native probe use
the packaged Rust helper for presence, pane inspection, work reporting and
attachment to an existing pane. The image qualification checks that the helper
and tmux can run in an isolated container. Previously built laptop images
retain their existing probe until they are upgraded.

Rust owns the installed Office's proof that a Docker viewer pane is the one it
issued. It confirms the issued `docker exec` vector against the saved
placement, reads the pane and its tmux server twice between two reads of the
socket, and decides issuance currency, local client pairing and attachment
readiness. A proof that sees foreign evidence never confirms again, while a
requester's own refusal leaves it intact. The paired Office still reads
`/proc` and the socket, and supplies the identity of its live registered row.
The standalone listener still refuses Docker input and resize. Rust can read
the same process and socket evidence without the paired Office and builds the
attach vector for an observed provider pane. The packaged front does not pin
the viewer manifest yet, so its reader refuses every process. The listener
still needs to respawn the viewer with that vector, publish the new pane,
keep the proof beside its live registration, and apply the caller and hold
checks before it can admit them.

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
with `REVERIE_API_URL` set to that URL, or run `reverie login` against that URL
and then `reverie whoami --json`. Send the listener's origin to sign out, as
`reverie logout` does.
Set `REVERIE_OWNER_SETUP=1` to exercise first setup with an empty fixture. The
setup request carries the same origin, username, password and confirmation
as the existing browser form.
The existing office launcher still starts its full application through Fastify.

The standalone Office accepts the boxed Claude compaction report at
`POST /api/hook-event`. It checks the signed employee binding and current
provider launch generation. The worker emits the current rules command as
SessionStart context after the Office rechecks the room and company setting.
This callback uses a bounded read and never submits terminal input. The paired
Office still consumes the report for its existing runtime supervisor.

The Rust session owner accepts each provider report against the current launch
and returns its effects with the matching provider lease. Wait requests and
report handling use the same hook availability rules. Each live session tracks
the ordering of supervised retries independently. The console authenticates
requests and checks the original lease between updates to transcripts, saved
state, approvals and notifications.

Rust renders the boxed Claude hook settings for both the capsule build and the
Office launcher. The managed startup hook reads the scoped journal brief when
Claude starts, resumes, clears, or forks a conversation. On compaction the
worker reports the event before reading the same brief. A newly launched boxed
Claude session enables the managed hook and suppresses the general workspace
brief command. Earlier launches continue using their existing settings.
[Claude Code hooks reference](https://code.claude.com/docs/en/hooks#sessionstart)

The installed Rust client sends these briefs and compaction reports over HTTP
or HTTPS. HTTPS connections authenticate the configured Office hostname using
the platform trust store. The CLI, embedding client and boxed worker share the
Rust TLS connector. Other paired callback events still use their existing
worker transport.

The standalone listener and the paired front serve live local pane output at
`GET /api/sessions/<id>/terminal/stream` using the owner session cookie. It
sends a `ready` event after confirming the pane, then `output` events with
JSON `{"data":"…"}` and periodic SSE comments while idle. The reader uses a
read-only, size-independent tmux client. Each output batch is confirmed
against the same live pane, and the server periodically checks the saved
binding and owner session. The paired front also binds the stream to its
current terminal registration and checks that registration before each batch.
The stream closes on loss of custody, revocation,
or after ten minutes. Read the terminal snapshot for initial contents and
after reconnecting since output events have no replay cursor. The owner CLI
uses these same endpoints through `reverie office terminal list`, `show`, and
`watch`. The browser uses the separately authorized recording stream
described in Stage 3.

In the installed browser and HTTP input paths, Rust tracks the original
attempt, settles its receipt, and decides whether a definite mux refusal
permits a raw write. The API and browser use the same fingerprint format,
including the encoding of unpaired UTF-16 surrogates. The TypeScript adapter
still supplies live authorization, provider holds and the original session's
effect handles.

Rust prepares the mux submission text and decides which input shapes can use
the idle and composer gates. The paired Office supplies the registered pane
PID with each native key or paste effect. Tmux checks that PID and pane
liveness in its own command queue and acknowledges a successful key or paste
in that same guarded branch. A refusal before the first key suppresses raw
fallback and releases a reservation whose original authority is still current.
The existing receipt and recovery paths hold input when an issued write
cannot be confirmed.

The installed session uses the Rust input subject to bind receipts and
queued writes to the live terminal. It incorporates the native mux
registration, owner, workspace lifecycle and CLI input protocol. Republishing
a pane invalidates old input even when its JavaScript object and PID are the
same. The Rust delivery reserves the mux path before the console asks the
front for a ticket. Only a definite refusal allows raw fallback. A stale
reservation that never dispatched, or whose recovery belongs to the front,
keeps the old tag blocked without leaving an active write on the successor
pane. An uncertain local effect still fences the session. The standalone
writer still needs to publish and enforce the live provider and recovery
holds.

The installed Office now uses the native stop journal to persist an input
hold before dispatch and to check it after restart. It keeps the existing
per-session record and deadline, refuses to overwrite an unsettled stop, and
clears only the matching fence. The web layer still coordinates the laptop's
stop and settlement requests.

The existing provider launch history uses one Rust decoder when the installed
Office restores sessions and when the standalone Office checks saved holds.
`reverie terminal status` reads that evidence through the owner API, including
pending owner stops and unconfirmed terminal input. Provider presence and
reconciliation still require the live lifecycle.

Rust creates launch IDs and intent records, fingerprints the exact execution
recipe, and advances publication and acknowledgement through their one-use
states. The installed adapter supplies live Session identity. Regular saves,
shutdown flushes, and acknowledged operations use the same Rust transaction
for `state.json`. It checks the observed disk revision under the document
lock and classifies failures at the publication boundary. Rust edits the
launch history and selected session for launch publication and unused or
stopped retirement. It checks the original receipt and preserves unrelated
state values. The standalone terminal reader uses the same decoder for its
saved launch evidence. The installed adapter supplies live snapshots and
guards. Standalone launch dispatch and worker admission still need to use
that transaction.

The installed Office publishes `mux-sessions.json` through the Rust document
transaction. It validates the saved snapshot format and rechecks repair
authority just before replacing the file. Rust owns the pending observation,
in-flight write, retry decisions, incident, and exact repair receipt. The
installed adapter delivers timer and status events and supplies fresh registry
rows and authority checks. The standalone Office uses one live registry for
snapshots, streams, input, resizing, provider hooks, and recovery. Each
registration checks the saved binding against the tmux pane and process
incarnation. An observed change retires the original registration, even if the
saved row later returns. Standalone pane creation still needs to publish its
observations through the shared writer.

The installed session's Rust terminal owns the launch hold, the two-read
provider presence decision and its pane-bound confirmation. A new pane
registration, lifecycle transition or owner withdrawal invalidates an older
check. TypeScript supplies the pane reads, the existing CLI working-line
matcher and branded Docker observations.

The paired Office schedules first-run screen retries in Rust. Each pane capture
must carry the current read receipt before the native scan can issue a key.
Relaunch invalidates an earlier capture or key settlement, and seeing the
composer cancels the retry. The console supplies current pane observations and
issues the selected key through the existing input service.

The native activity watcher owns the active-turn flag, the background-work
label and the latest working-line verdict. It rate-limits pane captures and
owns the composer-triggered idle confirmation. It schedules a single check per
pane, rechecks noisy captures, and uses the existing longer wait while a quiet
pane still shows a running turn. Stopping or resetting the terminal cancels
pending reads and rejects late captures. The console supplies observations and
announces the changes.

Rust retains the current pane dialog and owns its periodic scan and
post-input recheck. Both use one-shot read receipts. A terminal reset or a
newer capture invalidates older frames. An unreadable capture retains the
current footer, and a confirmed running turn clears it.

Rust chooses one token-maintenance command per reading, retries while the pane
is working and holds the active attempt through cooldown. It reads usage-limit
notices and schedules a resume from the same observation. When auto-resume is
enabled, only a future reset in the existing scrollback can arm a schedule.
The follow-up prompt requires a confirmed dismissal, and a replaced attempt
cannot publish a late completion. The console passes writes through the
existing input service and publishes the automation events.

Rust filters session artifact paths, debounces discoveries, limits bursts and
reads file metadata. Closing or replacing a session watch cancels its pending
discoveries. The console's filesystem observer supplies newly added paths
after writes stabilize, then forwards native image and attachment events to
the existing history and SSE handlers.

For an attached start, Rust checks the original session and its runtime before
preparing listeners, launching, recording the start, persisting state and
publishing each event. A lost grant after launch calls for inspection. The
Office does not issue a second launch. The console supplies caller access
and the effect handles. Rust also commits a local model and its CLI selection
together. Replacing either one invalidates an outstanding endpoint lookup
or rollback, even when the visible choice is unchanged.

Rust coalesces pending live snapshots for 100 ms after the latest edit.
A save belongs to the session registration and owner assignment that
requested it. A delayed callback cannot claim a replacement save. Shutdown
drains pending registrations once, before the console projects their state.
The native writer checks the original registration again before saving.

One-shot prompts reserve the same native session slot as an attached
start or runtime switch. This includes queued and scheduled work. The
reservation spans intent publication and prompt settlement. Rust checks
the original selection and stop state before the console clears output.
Physical dispatch still requires the prepared provider receipt.

One Rust claim orders an in-place CLI or custom model switch, the owner
restart transaction and publication. The console checks the original pane
and any new work after inspection. A refused mux update restores the
in-memory choice without launching a provider. Only a confirmed restart
can adopt a new command PID for publication and survivor reporting.

Rust sequences runtime changes and recovery of a dead pane. Recovery requires
the original dead pane, no running tasks and no pending stop both when claiming
the restart intent and before dispatch. The console supplies caller access,
pane observations and the handles for each step. Rust rechecks the selected
session and runtime before registration, persistence, the runtime save and
each browser update.

If a provider launch loses its reply, Rust permits a single attempt to record
the uncertain outcome against the same selection. Publishing it still requires
current access. Once launch and save have succeeded, a failed browser update
cannot undo the restart. The caller can refresh status without replaying it.

When a runtime change fails, Rust consumes that attempt before it orders
restoration of the recipe, pin and mux mode. It chooses cleanup of a partial
launch or a single restart of the original provider from the original claim.
Every step checks the selection again. A replacement transport or new work
prevents an old stop or restart from taking effect. The console reports an
unconfirmed recovery if the original launch fails. It retains the running
intent until the Office can confirm a safe rollback.

Rust binds each console listener set to one live session registration. Replacing
the Session object revokes its listeners even when the tab keeps its insertion
slot. The console keeps the callback references for detaching and checks the
same registration before publishing a name or attachment after an async read.

The Rust session lifecycle admits one transport stop at a time. It selects
the client action and issues the mux action only after the client settles.
The shutdown path detaches and preserves the mux pane. A selected empty
slot must still be empty at completion. After a stop command, Rust requires
both an acknowledgement and an empty slot before clearing the child links.
A refusal stays unconfirmed even if the row disappears. The console supplies
the original registration and checks its authority again after reading the
slot, including when the stop was acknowledged.

For session reads, Rust selects live registrations using the authenticated
caller's access and rechecks them after the console observes the processes.
A replaced or reassigned detail reads as absent. The list shared by HTTP,
status and the initial event stream belongs to the same native registry.
Rust accepts only a complete set of observations in registration order with
matching IDs and owners. Reusing the tab or restoring the same username
invalidates previously captured rows even within the one-second cache.
Each caller gets a fresh visibility check on a cache hit. Read selections
cannot authorize changes to the session.

The response viewer selects the same live registration. Each assignment can
remember one Claude conversation and one Codex thread for a submission in
the provider's transcript directory. Replacement and reassignment discard
those choices. A late rollout lookup can update only its original choice.
The console supplies live observations and checks the selection after file
reads. Adopting a conversation also requires a separate write claim.

The console passes the authenticated caller, route, query and body to Rust.
For `DELETE /api/sessions/:id`, the default and `killMux=true` request deletion.
Only `killMux=false` requests detachment. A repeated detach of a saved-only
session returns 404 and preserves its recovery record. The bulk endpoint
accepts no query parameters. Both endpoints reject unknown or repeated
parameters and nonempty request objects before selecting any session.

Rust selects the caller's live registrations in order before the first stop.
Each selection binds the original registration and intent once. A hidden
live row cannot fall through to saved-row retirement. The console still
registers both routes and supplies the transport callbacks.

For a saved-only deletion, Rust binds the caller's scope, the live registry
and the saved row in one single-use selection. Missing and inaccessible rows
return 404. A replacement, even an identical copy after a reset, returns 409.
An explicit ID must match the saved key. Older rows may omit the ID. A live
registration, restore reservation or cleanup claim blocks deletion. Pinned
records retain their settings and resume data with the session stopped.

Session deletion sequences transport stop, observer cleanup, and saved-row
retirement under the original Rust cleanup claim. A guarded candidate stops
before any shared observer cleanup. Detach preserves its saved row and files.
Each registration holds its own live usage counters. Rust retires the saved
row, settles the lifetime totals and remaining daily delta, and removes the
original registration in one synchronous operation. Waiters are resolved
after publication. A failed-launch rollback can only publish its requested
snapshot or remove its slot. It cannot retire the saved row or settle lifetime
totals.

Rust binds an asynchronous file inspection to the original stopped session
and its removal operation. The console supplies the configured roots and
the result of the bounded workspace probe. A missing probe keeps shared
uploads protected. Before detaching the observed files, Rust checks the
registration again and checks the live and saved users of shared workspaces.
It discards retired files in a worker, so a replacement can reuse the public
name. The same host code selects isolated model directories for launch and
cleanup. A saved model path cannot redirect removal. Rust publishes the
packaged startup preamble and sweeps unclaimed copies after seven days.
The console still schedules the sweep after restore and writes provider settings.

The Rust registry schedules a sample every five minutes and records the
current registrations against one UTC instant. A rejected daily update
preserves the unrecorded delta. A stale or repeated timer notification cannot
advance the counters. The console supplies the current store, schedules its
usual main-state save on change and disposes the subscription on shutdown.

The Rust main-state writer reserves one turn per asynchronous request before
the caller can yield. Synchronous saves, explicit backup recovery and reset
take a turn only when the writer is idle. A busy flush requests a later save.
Reset and recovery check the original writer and turn before replacing any
records. A rejected mutation or a dropped waiter releases the next caller in
order. Rust owns the save timer and rejects canceled deliveries even after
they reach the console queue. Pending edits keep the process alive for a
save. Background retries allow it to exit. The console still supplies the
mutation and starts the write when the native deadline fires.

The native restore plan applies saved history, usage, and presentation as one
completion before exposing a restored automation event. A fresh launch
requires a current terminal client installed after the restore began. A
surviving pane retains its history and pending resume before the console
reattaches to the original registration.

Rust reserves the surviving pane's original session slot against its saved
record, including an absent record. It authorizes saved settings before
publication, then sequences listeners, attachment and recovered state against
the published registration. The console observes the mux and applies the
authorized effects.

Rust checks reboot evidence against the same snapshot it uses for restore
offers. It compares activity across all saved rows, including numeric
timestamps stored as text. The Linux host adapter uses the start of PID 1
to detect a container restart. An unavailable or inconsistent observation
falls back to host uptime. The console supplies that fallback, the mux
counts and the current launch protocols.

The Rust application captures the current offer before the console consults
the company and account services. It selects each saved ID once in mux order,
keeps the original records in Rust and publishes the whole offer only if
the plan is still current and idle. A replacement, dismissal or active
claim prevents an older startup scan from taking over. The console gets an
installed count and per-row rejections for its startup log. A malformed
owner excludes only the affected row.

Before a rebuild, the Rust reader takes the saved rows for the live pane
registrations. It compares both live thread reports and the saved target
selected by each active codec. For a Claude pane whose first provider report
is still pending, this includes the saved chain tail, resume target or
original session ID. The reader excludes earlier turns and inactive provider
settings. It resolves each mode once per observation. The console supplies
the live registrations and launch profiles and receives an opaque view.
Each admission checks a fresh view, including after asynchronous preparation.

Rust validates manual reboot recovery requests, scopes the offer to the
caller and projects the public banner. The console checks which candidate
IDs still belong to personal sessions. Rust checks the offer identity,
revision and expiry again before returning the banner, dismissing entries
or reserving a restore. A changed offer returns a conflict. Restore handles
remain limited to the approved personal sessions. The console
still registers the three HTTP routes and supplies the launch effects.

Rust sequences reboot rebuilds against their original vacant session slot.
It admits registration, preparation, listener setup, and launch before
issuing saved history, persistence, and completion effects. The console
supplies current owner intent, registered conversations and saved threads.
Rust rejects a competing resume even during registration or transport
preparation. The last conflict check precedes dispatch. After the pane
starts, the original registration and current owner intent govern completion.

Rust selects a wake effect from one observation before the attempt claim and
one after it. A healthy provider keeps its session. Unknown native health
prevents launch, and a change between the local, worker and Docker backends
cancels the claim. A lost reply after dispatch leaves the start unconfirmed.

A Docker attachment must keep its live session, provider and pane registrations
through publication. Rust distinguishes a confirmed exit from a lost
registration and from a current pane with no exit evidence. The console
resumes delivery only after publication and sends the recovery prompt only
for an automatic wake. The console still gathers the runtime observations,
checks caller authority and applies the selected effects.

Rust schedules worker viewer repairs by employee and binding. It holds the
exclusive repair claim, advances automatic retry delays and rotates one
automatic attempt per sweep. The console supplies current company and provider
authorization, requests the viewer attachment and publishes its outcome.

Rust owns the worker viewer's post-attach observation window and retry
deadline. A result requires a current pane lifecycle permit and two live
reads of the same PID. The console checks the mux registration and attached
client around those reads and revalidates the plan before confirmation.
Diagnostic confirmation keeps the input hold and requests inspection.

Rust observes the active tmux pane and chooses the initial attach, respawn or
create plan. A replacement requires a confirmed missing pane or a respawn
refused before dispatch. The host rechecks a dead pane at the respawn effect,
and the console applies its authorized launch recipe. Rust admits each startup
effect once and holds attachment until the respawn settle window expires. The
console verifies the selected registration and acknowledges the native attempt
before installing the client.

Rust claims one tmux restart per session lifecycle. It checks a returned PID
against that claim, requires the post-launch pane observation for provider
dispatches, and confirms the restart after hook publication. The console
supplies the current registration and observations and applies the authorized
respawn and hook publication.

The native workspace startup lease chooses whether completion needs a worker
pane read or can publish the hook result immediately. It verifies the original
dispatch and durable publication before reporting success. A failed attempted
provider remains held, and a retired startup cannot settle a replacement.

Rust reconstructs submitted prompts from admitted user keystrokes and derives
the local automatic tab title. The live tab record applies the title only to
a placeholder and keeps its case prefix within the existing UTF-16 name
budget. The console reads the user's automatic naming setting and publishes
the resulting session update.

Rust renders Claude's direct interactive and one-shot argv and projects the
environment for direct Claude, local shell and mux attachment. Direct and mux
Claude launches share the effort, advisor and settings renderer. The console
still supplies the installed version, registry, working directory and launch
authorization. The attach environment drops inherited tmux context, and the
direct path retains the endpoint supplied by the Office.

The native terminal lifecycle counts rapid interactive PTY failures and
reports the transition that blocks automatic respawn. An explicit restart
clears that session's counter. Shell readiness uses the native launch receipt,
so a canceled or replaced client cannot publish the old readiness event.

The native direct terminal reader and the attached tmux reader share one
focus-control filter. It retains split reports on their original streams.
Direct interactive sessions discard form feeds, while direct shells and
one-shot programs keep them. The retained platform PTY adapter uses the
same native filter before it publishes output.
In the paired Office, a mux viewer opens only through the native terminal
owner. An unavailable attachment leaves the original pane intact and its
viewer detached.
The native session binds output and exit to one subscription for the current
client. Rebinding retires the earlier subscription even when the transport
object stays the same. Rust checks the exit again after final output is
delivered so a listener cannot settle a replacement client. The platform
reader's focus filter belongs to that subscription. Rebinding drops a
partial control sequence without changing the pane's mouse mode. Terminal
output, attachment events and parser callbacks check the original subscription
after every handoff that can install another reader.

Rust also stages interactive provider-parser batches and assembles one-shot
prompt lines in UTF-16. Each pending batch has a native flush receipt. Closing
or replacing the client retires its receipt, and a one-shot exit collects any
remaining text before publishing its result. The console consumes completed
lines and publishes the existing task, model and prompt events.

Rust owns the deadline and backoff for unsent Office composer text. The
console supplies a fresh idle-pane observation and retains the existing input
checks. The native ledger verifies the whole composer against the recorded
Office text and retires scheduled observations when the text is submitted or
the session stops.

The paired submit verifier also uses native deadlines. Rust consumes each
scheduled observation once and releases the next deadline only after a retry
Enter settles. Replacing or canceling the check retires its pending receipt.
The console captures the pane and applies the original admission checks at
the Enter effect.

The native session tracks mux writes until dispatch returns. Viewer
recovery and source retirement see every active write. An exclusive input
gate can exclude only its original write and the Enter from its own verifier.
Both remain active for other admission checks while the verifier runs.

Rust owns the session's launch overrides, the existing private disk
projection and the removals queued for tmux. Account changes stage one
rollback receipt. A confirmed respawn acknowledges only the removals it
received, so a change staged during dispatch remains pending for the next
launch.

The native conversation record also remembers the last known thread for
each harness and account. A runtime switch uses the departing conversation
observation, restores the selected account's thread as an unconfirmed alias
and preserves the saved thread map for rollback and reload.

Rust checks the captured session recipe and launch environment generation
before dispatch and during Docker viewer reattachment. A change to the
environment invalidates the captured recipe even after rollback. The console
passes recipe fields to the check without serializing the private environment.

Rust binds initial provider admission to the original session's harness and
owner. An observed protocol change cannot revive the original admission if
the registry changes back. The console supplies schema-validated registry
observations, and Rust compares launch and environment definitions while
ignoring property order. A confirmed provider launch settles the binding.

The standalone Office uses the same Rust hold state for owner reconciliation
of a registered local tmux pane. It checks the saved binding and both process
incarnations before accepting a confirmation. The browser API and
`reverie terminal reconcile` submit the same owner observation. Automatic
screen recognition in the standalone service still needs the installed CLI
recognizer.

Rust arbitrates active desktop sizing claims, lets a phone reflow an idle
terminal and restores the desktop size on its next input. The paired browser
adapter passes the connection ID and attachment to the native module. The
standalone owner API and `terminal resize` use
`POST /api/sessions/:id/resize` and report the dimensions observed on the
registered local pane. Desktop sizing claims are carried by the paired
WebSocket transport.

### Standalone session list

The standalone listener serves `GET /api/sessions` to the signed-in primary
owner with the console's `{success, data: [...]}` reply. The paired handler in
`session-routes.ts` is superseded for that caller and remains until the cutover.
The read changes nothing on disk.

A session is listed when `mux-sessions.json` holds its terminal and the Office
tmux server reports a pane for that tmux session, in registry order. This is
the console's restart recovery rule, applied by the shared reconciliation
function. The retired view of a moved plan's source is left out as the console
leaves it out. Settings come from the session's row under `sessions` in
`state.json`, with the console's defaults for a terminal that has none.

| Fields | Standalone value |
|--------|------------------|
| `id`, `name`, `mode`, `workingDir`, `createdAt`, `owner`, `docker`, `remote`, `statusLineExporter` | The terminal row, then the saved session, as the console restores them. `name` is the saved name, else the terminal's name, else its tmux name. `createdAt` falls back to the time of the read |
| `pid` | The tmux pane's process. The console reports its own attach client, which a second process cannot observe. The browser only tests the value for presence |
| `status` | Always `idle`. A busy turn is not observed |
| `lastActivityAt` | The saved value, else the time of the read. Activity after the last save is not observed |
| `paneExit`, `runtimeHealth`, `runtimeHealthScope`, `viewerHealth`, `viewerInputHeld`, `viewerInspectionRequested`, `workerViewerReconnect` | The console's session terminal rules on one pane reading. An exit is reported for a local pane only and keeps the time this Office process first saw it |
| `providerDispatchHeld`, `providerDispatchHoldKind`, `providerInputHeld` | The saved denial: `intrinsic` for a saved held session, `loaded-intent` while the launch history holds the session or cannot be read. Input is reported held whenever dispatch is. `GET /api/sessions/:id/provider-hold` remains the per-session answer that weighs the live pane |
| `providerPresence` | Always `null` |
| `terminalInputHeld`, `dockerProviderViewCurrent` | The saved hold when set. A Docker continuation's private provider view is reported not current, because it belongs to the console process |
| `claudeSessionId`, `claudeSessionChain`, `claudeSessionIdPending` | `null` while a local Claude conversation is pending, else the last chain entry, else the saved Codex or OMP resume ID, else the session ID. Resume aliases the other CLIs keep only in memory are not observed |
| `parentSessionId`, `nameSource`, `subscriptionProfile`, `runtimeThreads`, `autoClearEnabled`, `autoClearThreshold`, `autoCompactEnabled`, `autoCompactThreshold`, `autoCompactPrompt`, `autoResumeEnabled`, `autoResumeAt`, `promptCache`, `imageWatcherEnabled`, `pinned`, `pinnedAt`, `totalCost`, `inputTokens`, `outputTokens`, `niceEnabled`, `niceValue`, `color`, `flickerFilterEnabled`, `openCodeConfig`, the mode's own CLI config, `effort`, `model`, `advisorModel`, `displayModel`, `lastSubmitAt` | The saved value under the console's validation, else the console's default or omission |
| `customModel` | The saved endpoint, model and label only |
| `tokens`, `autoClear`, `nice` | Composed from the fields above |
| `retired` | `true` for a session in the retirement ledger |
| `isWorking`, `watching`, `paneDialog`, `cliVersion`, `cliModel`, `cliAccountType`, `cliLatestVersion`, `cliMouseTracking`, `compactingSince`, `respawnBlocked`, `messageCount`, `lastPromptTime`, `providerHealth`, `attachmentHistory`, `resumeSessionId` | Omitted. Each needs screen recognition, provider probes or in-memory console state. The browser treats a missing value as not working, no dialog and unknown version |
| `currentTaskId`, `taskStats`, `taskTree`, `bufferStats`, `parentAgentId`, `childAgentIds`, `ralphEnabled`, `ralphAutoEnableDisabled`, `ralphCompletionPhrase`, `ralphLoop`, `ralphTodos`, `ralphTodoStats`, `respawnEnabled`, `respawnConfig`, `respawn` | Omitted. This is inherited task, loop and respawn tracking the browser reads with a fallback or not at all |

Saved environment overrides, attachment history and the custom model's private
bookkeeping are never published.

Remaining differences from the console:

- An anonymous browser receives the standalone `Sign in first` refusal instead
  of `Sign in as the owner`. A limited or invited login receives the console's
  `This login has limited channel access`.
- The console also serves this list to agents and services. The standalone
  listener refuses their credentials with `Use your human login` until boxed
  workers reach this route.
- A tmux session the registry does not hold is not adopted. The console
  discovers it as a `restored-` session during reconciliation.
- The read answers `503` with `Office sessions are unavailable` when a saved
  document is unreadable or tmux gives no full report. A tmux server that
  stopped behind its socket is such a case; only a missing socket is an empty
  Office.
- A custom CLI entry in `clis.json` is read for its kind and chat delivery
  without the console's full schema validation.
- A saved remote host is published as saved and not refreshed from
  `remote-hosts.json`.

`reverie_application::office_sessions` gives the follow-up room routes one
answer for a session: whether its registered pane is alive with the saved
documents unchanged around the reading, its name and mode, and whether it
takes typed chat or polls for it. The direct-conversation route admits its
session through it, and the room report takes the same saved name.

### Standalone hook notices

Reverie's own lines to one agent are not chat messages and are never typed into
a pane. The console keeps them in `ChatroomDelivery`'s in-memory queue as
entries marked `notice` or `brief`, and they reach the agent only inside its
hook turn summary. The standalone Office keeps the same entries in one private
document, `chat-hook-queue.json` under its root, replaced whole by a rename
under `.chat-hook-queue.lock`. No existing file changes format.

| Kept | Rule |
|------|------|
| `sessions.<id>.queue` | The console's entry fields: `roomId`, `roomName`, `brief` or `notice`, `noticeId`, `text`, `noticeShownChars`, `noticeReopen`, `messageId`, `at`. Ordered by `at`. At most 32 notices and 100 entries a session; the oldest go first and each lost notice is counted in `noticeDrops`, which the next summary reports and clears. One briefing per room |
| `ownerVotes.<messageId>` | An owner vote on an agent's poll that is still settling: the room, the author, the owner's choice before the burst and when it counts as settled. At most 256 |
| `playbackTold` | The messages whose author was told what car mode did, at most 5,000, oldest forgotten first |

A notice is at most 8,000 UTF-16 code units, the document 16 MiB and 2,048
sessions. A document that does not parse, or that names another schema, is
refused and left as found.

`GET /api/chatrooms/turn-summary?fresh=1` returns the console's fields
(`phoneMode`, `timeZone`, `generatedAt`, `total`, `omitted`, `messages`, `text`
and `notices`) to the boxed worker that asks. The text is at most 3,000 code
units, a notice is shown 800 at a time, and a part that ends inside a quotation
closes it and reopens it in the next part. A notice is removed only when the
reply carried it whole. A partial one keeps its identity and continues at the
next read. The reply is refused, and nothing is removed, when the worker, its
rooms, the messages it was checked against or its phone mode changed during the
read.

Three producers write to the queue: the results when the primary owner closes
an agent's poll, the owner's settled vote, and the car-mode playback report.
`chat_hook_queue::queue_briefing` is the fourth, for the member routes that
have not moved.

Differences from the console, each an open decision for the owner:

- The queue survives a restart of the Office. The console loses its queue, its
  settling votes and its playback memory when it restarts. A notice can
  therefore be read long after it was written; it is still withdrawn when the
  member leaves the room or the message is deleted.
- The console applies the member's phone mode when it queues an entry and
  again when it delivers. The standalone Office applies it once, when the hook
  reads. The decision is the same function, so a member on vibrate or silent is
  told nothing about a message its phone would not ring for, which includes its
  own poll.
- The console tells a settled vote from a three-second timer. The standalone
  Office has no timer: the note is written by the owner's next vote on the same
  poll, by the poll's close, or by the author's next hook read, whichever comes
  first, and is dated when the vote settled.
- The summary lists no pending messages (`total` is 0) and a request without
  `fresh=1` is answered 501. Hooks of a boxed worker in a standalone Office
  therefore learn of notices but not of unread chat until the pending-message
  projection moves.
- A queued briefing is kept and not shown. Its text names the member's
  employee context, which only the console reads today.
- A notice wakes nobody. The console's delivery pass can start a turn for an
  idle member; the standalone Office waits for the member's next turn.
- The console drops everything queued for a member whose pane is a shell. The
  standalone Office checks the pane only for the playback report. A poll note
  for such a member waits until the queue bounds remove it.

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
| 9. Laptops and resources | 7, 8 | Continue or rebuild, shared job slots, storage and resource limits, GPU and perf eligibility. Reuse the Rust broker and resource owners. Port the pool controller that observes the employees' pool and writes its CPU ceiling through the fixed helper, behind the `PoolCpu` port the owner decisions already use | Synthetic Docker canary with real GPU and perf checks. Preserve home, scratch and journal, refuse busy or wrong-generation swaps, retain one operation receipt |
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

Keep backend behavior coverage in Rust as each operation moves. Exercise policy,
state transitions, persistence, and interrupted effects through the native APIs
and test fixtures. Keep browser tests for user interaction and paired integration
tests for authentication, request wiring, and API parity with the compiled CLI.

Track progress by workflows usable with the browser closed, data preserved,
and TypeScript policy owners removed. See the [Rust inventory](rust-overhaul.md),
[owner operations](owner-operations.md), [CLI acceptance criteria](../spec/SPEC_0010_AGENT_OFFICE_INTERFACE.md)
and [data compatibility requirements](../spec/SPEC_0007_DATA_COMPATIBILITY.md).
