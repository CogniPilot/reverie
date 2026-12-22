/**
 * @fileoverview Barrel re-export for all Reverie type definitions.
 *
 * The type system is split into domain modules for maintainability.
 * Import from `'./types'` (or `'./types/index.js'`) to access any type:
 *
 * ```ts
 * import type { SessionState, AppState } from './types';
 * import { createErrorResponse, ApiErrorCode } from './types';
 * ```
 *
 * ## Domain modules
 *
 * | Module       | Key exports                                                           | Persistence / API                              |
 * |--------------|-----------------------------------------------------------------------|-------------------------------------------------|
 * | common       | Disposable, CleanupRegistration, NiceConfig, ProcessStats | In-memory only                                 |
 * | session      | SessionState, SessionConfig, SessionStatus, SessionMode, ClaudeMode, OpenCodeConfig | `~/.reverie/state.json` → `GET /api/sessions`  |
 * | app-state    | AppState, AppConfig, GlobalStats, TokenStats, DEFAULT_CONFIG          | `~/.reverie/state.json` → `GET /api/status`    |
 * | api          | ApiResponse, ApiErrorCode, HookEventType, CaseInfo, createErrorResponse, getErrorMessage | Used by all route handlers                     |
 * | lifecycle    | LifecycleEntry, LifecycleEventType                                    | `~/.reverie/session-lifecycle.jsonl` (append-only) |
 * | run-summary  | RunSummary, RunSummaryEvent, RunSummaryStats                          | In-memory → `GET /api/sessions/:id/run-summary` |
 * | tools        | ActiveBashTool, ImageDetectedEvent                                    | In-memory, broadcast via SSE                   |
 * | teams        | TeamConfig, TeamMember, TeamTask, InboxMessage, PaneInfo              | `~/.claude/teams/`, `~/.claude/tasks/` → `GET /api/teams` |
 * | push         | PushSubscriptionRecord, VapidKeys | `~/.reverie/push-keys.json`, `~/.reverie/push-subscriptions.json` |
 * | mcp-sync     | McpSyncResult, McpSyncTargetResult                                    | Other CLIs' own config files → `GET`/`POST /api/mcp-sync` |
 *
 * ## Cross-domain relationship map
 *
 * ```
 * AppState (app-state)
 * ├── sessions: Record<id, SessionState>        ← session domain
 * │   └── id ← referenced by:
 * │       ├── RunSummary.sessionId               ← run-summary domain
 * │       ├── ActiveBashTool.sessionId            ← tools domain
 * │       └── TeamConfig.leadSessionId            ← teams domain
 * └── config: AppConfig
 * ```
 */

export * from './common.js';
export * from './session.js';
export * from './app-state.js';
export * from './api.js';
export * from './lifecycle.js';
export * from './run-summary.js';
export * from './tools.js';
export * from './teams.js';
export * from './push.js';
export * from './update.js';
export * from './workflow-run.js';
export * from './search.js';
export * from './user.js';
export * from './webview.js';
export * from './intent.js';
export * from './mcp-sync.js';
