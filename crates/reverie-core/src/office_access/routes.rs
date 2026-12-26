//! Exact route groups used by the Office authorization policy.

pub(super) const BOARD_DECISION_ROUTES: &[&str] = &[
    "POST /api/board/decisions",
    "PATCH /api/board/decisions/:id",
    "POST /api/board/decisions/:id/clear",
    "PUT /api/board/polls/:roomId/:messageId/note",
];

pub(super) const BOARD_WRITE_ROUTES: &[&str] = &[
    "POST /api/board/issues",
    "PATCH /api/board/issues/:id",
    "POST /api/board/issues/:id/track",
    "POST /api/board/wins",
    "POST /api/board/milestones",
    "PATCH /api/board/milestones/:id",
    "POST /api/board/blockers",
    "POST /api/board/blockers/:id/clear",
    "PUT /api/board/agents/:memberId",
    "PUT /api/board/marks",
    "POST /api/board/import",
];

pub(super) const ROUTINE_ROUTES: &[&str] = &[
    "GET /api/cron/jobs",
    "GET /api/cron/jobs/:id",
    "GET /api/cron/jobs/:id/runs",
    "GET /api/cron/runs",
    "POST /api/cron/jobs",
    "PUT /api/cron/jobs/:id",
    "DELETE /api/cron/jobs/:id",
    "PUT /api/cron/jobs/:id/enabled",
    "POST /api/cron/jobs/:id/run",
];

pub(super) const AGENT_ROUTES: &[&str] = &[
    "POST /api/system/restart-website", // the host broker checks the explicit maintenance session grant
    "GET /api/sessions",
    "GET /api/sessions/:id",
    "DELETE /api/sessions/:id",
    "GET /api/sessions/:id/terminal",
    "GET /api/sessions/:id/last-response",
    "GET /api/sessions/:id/wait",
    "GET /api/sessions/:id/wait-output",
    "GET /api/sessions/:id/input-receipt",
    "POST /api/quick-start",
    "GET /api/session-lifecycle",
    "GET /api/company",
    "GET /api/handbook",
    "GET /api/handbook/:slug",
    "GET /api/chat-plugins", // shared enablement is readable; only the verified owner may change it
    "POST /api/company/employees/:id/vacation", // route checks explicit manageOffice, never title/admin status
    "POST /api/company/employees/:id/restart", // unchanged-recipe only; runtime settings remain owner-only
    "POST /api/company/employees/:id/wake", // route checks the explicit owner-granted recovery capability
    "GET /api/company/employees/:id/model", // own model, or the explicit owner-granted manageModels capability
    "PUT /api/company/employees/:id/model", // route checks the explicit owner-granted manageModels capability, never a title
    "POST /api/company/employees/:id/reconnect", // purpose-authenticated native proof and explicit recovery permission
    "POST /api/company/employees/:id/reconnect/status",
    "GET /api/company/employees/:id/docker-policy",
    "GET /api/company/employees/:id/docker-pool/status",
    "POST /api/company/employees/:id/docker-pool/reconcile",
    "POST /api/company/employees/:id/docker-pool/repair", // re-applies the already approved limits; same recovery permission
    "GET /api/company/employees/:id/docker-stop/status",
    "POST /api/company/employees/:id/docker-stop/reconcile",
    "POST /api/company/employees/:id/docker-continuation",
    "POST /api/company/employees/:id/docker-continuation/observe",
    "POST /api/company/employees/:id/docker-continuation/repair", // one running laptop"s approved limits, in place
    "POST /api/plans/moves/force", // route requires a purpose proof; raw parent headers grant nothing
    "POST /api/plans/moves/:id/status",
    "POST /api/plans/moves/:id/resolve",
    "POST /api/plans/moves/:id/cancel",
    "GET /api/plans", // read-only; the route scopes by role (coordinators all accounts, other agents their own)
    "GET /api/plans/move-impact", // read-only; the route admits only the owner and agents holding plans.view_all
    // Private one-time approval credentials plus the exact current employee binding are checked by these handlers.
    "POST /api/plans/requests/:id/approve",
    "POST /api/plans/requests/:id/reject",
    "POST /api/plans/agent-moves/current", // exact self holder with a current explicit plan grant
    "POST /api/plans/agent-moves/:id/status",
    "POST /api/plans/agent-moves/:id/resolve",
    "POST /api/plans/agent-requests/pending", // exact resolved agent session, self-only records
    "POST /api/plans/agent-requests", // handler checks exact employee and explicit plan permission
    "POST /api/plans/agent-requests/:id/status",
    "POST /api/plans/agent-requests/:id/cancel",
    "POST /api/plans/agent-requests/:id/reauthorize",
    "POST /api/company/self",
    "POST /api/company/office-update", // Machine identity and a one-use host grant are both required.
    "POST /api/company/jobs",          // Current laptop binding only, cooperative reservations.
    "POST /api/company/self/avatar",
    "DELETE /api/company/self/avatar",
    // Experts: reading is open; hire and retire decide owner/delegate themselves (expert-routes.ts).
    "GET /api/experts",
    "GET /api/experts/:id",
    "POST /api/experts/:id/hire",
    "POST /api/experts/:id/retire",
    // Hire requests: a listed delegate asks, lists its own and withdraws its own; approve and decline stay owner-only.
    "POST /api/experts/:id/hire-requests",
    "GET /api/experts-hire-requests",
    "POST /api/experts-hire-requests/:requestId/withdraw",
    // The board: every agent"s `reverie board` reads and moves cards.
    "GET /api/board",
    "GET /api/board/capabilities",
    "GET /api/board/identity",
    "GET /api/board/issue-context",
    "GET /api/board/issues",
    "GET /api/board/issues/:id",
    "GET /api/board/decisions/:id",
    "GET /api/board/agents/:memberId",
    "GET /api/board/polls/:roomId/:messageId/note",
    "GET /api/publication/credentials",
    "GET /api/publication/credentials/status",
    "POST /api/publication/credentials/:id/material",
    "GET /api/agent/context",
    "POST /api/agent/context/receipt",
    "POST /api/agent/journal/save",
    "GET /api/agent/journal/recall",
    "GET /api/agent/journal/map",
    "GET /api/agent/journal/source",
    "GET /api/agent/journal/receipt/:turnId",
    // A supervisor escalation: the handlers admit only the agent it was granted to (machine identity) or the owner.
    "GET /api/company/escalations/:id",
    "POST /api/company/escalations/:id/input",
    "POST /api/company/escalations/:id/rebuild",
    "POST /api/company/escalations/:id/plan-choice",
    "POST /api/company/escalations/:id/plan-move",
    "POST /api/company/escalations/:id/close",
    // The office"s own reverie client, which a laptop"s client follows; the handlers answer a laptop"s agent only.
    "GET /api/worker-client",
    "GET /api/worker-client/bundle",
    "GET /api/agent/memory-brief", // the calling agent"s own session-start brief; the handler resolves the exact session
    "POST /api/agent/memory-scope", // fixed configured IDs; actual current employee and owner grant checked by handler
];

pub(super) const ADMIN_ROUTES: &[&str] = &[
    "GET /api/status",
    "POST /api/sessions",
    "POST /api/sessions/:id/interactive", // scoped like the session routes: itself and its descendants
    "PUT /api/company/employees/:id/session", // the CTO/COO recovery; the route keeps its own checks
    "POST /api/company/employees/:id/restore",
    "POST /api/company/employees/:id/invite",
    "POST /api/company/temporary/prune",
    "DELETE /api/company/temporary/:sessionId",
];

pub(super) const SESSION_SCOPED_ROUTES: &[&str] = &[
    "GET /api/sessions/:id/input-receipt",
    "DELETE /api/sessions/:id",
    "GET /api/sessions/:id/terminal",
    "GET /api/sessions/:id/last-response",
    "GET /api/sessions/:id/wait",
    "GET /api/sessions/:id/wait-output",
    "POST /api/sessions/:id/interactive",
];

pub(super) const CROSS_SESSION_INPUT: &[&str] = &["POST /api/sessions/:id/input"];

pub(super) const PARENT_BODY_ROUTES: &[&str] = &["POST /api/quick-start", "POST /api/sessions"];

pub(super) const SERVICE_ROUTES: &[&str] = &[
    "PUT /api/company/employees/:id/session",
    "GET /api/subscription-profiles/usage",
];

pub(super) const PUBLIC_ROUTES: &[&str] = &[
    "GET /api/owner/status",
    "POST /api/owner/setup",
    "POST /api/owner/login",
    "POST /api/owner/login/second-factor",
    "POST /api/owner/logout",
    "POST /api/hook-event",
    "POST /api/status-telemetry",
    // Authenticated only by its service assertion header (service-decision.ts); a bare 403 without one.
    "POST /api/service-decisions",
];

pub(super) const RESTRICTED_ROUTES: &[&str] = &[
    "GET /api/owner/status",
    "POST /api/owner/password",
    "POST /api/owner/logout",
];

pub(super) const SAFE_METHODS: &[&str] = &["GET", "HEAD", "OPTIONS"];

pub(super) const LIMITED_ROUTES: &[&str] = &[
    "GET /api/input-identity", // journal provenance only; grants no terminal access
    "GET /api/chat-plugins", // shared rendering flags only; changes still require the verified owner
    "GET /api/owner-avatar/:key",
    "GET /api/office/presence",
    "GET /api/office/me",
    "PUT /api/office/me",
    "POST /api/office/presence",
    "GET /api/office/rooms",
    "GET /api/office/rooms/:id",
    "POST /api/office/rooms/:id/messages",
    "GET /api/owner/status",
    "POST /api/owner/password",
    "POST /api/owner/logout",
    "POST /api/owner/logout-everywhere",
    "POST /api/owner/2fa/start",
    "POST /api/owner/2fa/confirm",
    "POST /api/owner/2fa/disable",
    "POST /api/owner/recovery-codes",
    "GET /api/owner/devices",
    "DELETE /api/owner/devices/:id",
];

pub(super) const EMBASSY_ROUTES: &[&str] = &[
    "POST /api/embassy/pair-request",
    "POST /api/embassy/pair-status",
    "POST /api/embassy/pair-claim",
    "POST /api/embassy/pair-cancel",
    "GET /embassy/rooms/:roomId/posts",
    "POST /embassy/rooms/:roomId/posts",
];
