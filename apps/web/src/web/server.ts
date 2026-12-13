import {captureDockerPlanRequestDecision} from '../docker-plan-request-decision.js';
import { legacyThreadBinding } from '../legacy-thread-binding.js';
import {TerminalInputService} from './terminal-input-service.js';
import {WorkerProviderHealth,viewerHealth} from '../worker-provider-health.js';
import { cliPublicDescriptor } from '../config/cli-registry/public-descriptor.js';
import { displayTimeZone } from '../display-time.js';
import { registerBrowserJobEvidence } from '../browser-job-evidence.js';
import { restSessionMetadataFromRegistry } from '../rest-canonical-metadata.js';
import { OWNER_COOKIE, SERVICE_HEADER, ownerEventReadAdmission } from '../owner-auth/policy.js';
import { OfficeAuthService } from '../owner-auth/office.js';
import { registerInputIdentityRoutes } from './routes/input-identity-routes.js';
import { registerOfficeRoutes } from './routes/office-routes.js';
import { withDelegatedSessionCreate } from '../owner-auth/delegated-session-create.js';
import { withSessionCreateAdmission } from '../owner-auth/session-create-admission.js';
import { ownPlanRecovery } from '../agent-plan-recovery.js';
import { agentPlanRequestExecution } from '../agent-plan-request.js';
import { BuiltinEmbassy } from '../embassy-builtin.js';
import { registerBuiltinEmbassyRoutes } from './routes/embassy-builtin-routes.js';
import { reattachLaptops } from '../laptop-reconnect.js';
import { WorkerViewerReconnect, registerWorkerViewerReconnect } from '../worker-viewer-reconnect.js';
import { WorkerRecoveryAuthentication } from '../worker-recovery-auth.js';
import { EmployeeRecoveryService, registerEmployeeRecoveryRoutes, isEmployeeRecoveryTransport } from '../employee-recovery-service.js';
import { agentPlanJournalRecovery } from '../agent-plan-journal-recovery.js';
import { laptopAgentStop, laptopPower, registerLaptopPowerRoutes } from './routes/laptop-power-routes.js';
import { registerCommandFailureRoutes } from './routes/command-failure-routes.js';
import { employeeRestContext, employeeBriefContext, employeeMemoryContext, type EmployeeMemoryRecall, type CompanyEmployee, modelLimitFallback } from '../company-types.js';
import { expertRuntimeRecipe } from '../expert-runtime-recipe.js';
import { AvatarStore } from '../agent-avatars.js';
import { CompanyStore } from '../company-store.js';
import { BoardStore } from '../board-store.js';
import type { Issue } from '../board-types.js';
import { assignmentQueue } from '../board-assignments.js';
import { decisionWritesEnabled } from './decision-config.js';
import { fullAccessAlertRoom } from '../full-access-default.js';
import { CompanyService, CompanyError } from '../company-service.js';
import { createGoalServerAssembly, type GoalServerInput } from '../goal-server-assembly.js';
import { registerGoalServiceRoutes } from './routes/goal-routes.js';
import {
  ServiceDecisions,
  registerServiceDecisionRoute,
  registerServiceGrantRoutes,
  registerServiceGrantSetupPage,
} from '../service-decision.js';
import { loadServiceAuthConfig } from '../service-auth-config.js';
import { createServiceAuthorization } from '../service-authorization.js';
import { MemoryScopePublisher } from '../memory-scope-publisher.js';
import { registerMemoryScopeRoutes } from './routes/memory-scope-routes.js';
import { DurableCompanyResearchBackend } from '../company-research-backend.js';
import { StoreHold, guardHeldRoutes, heldFeatures, heldStores, type HeldStoreStatus } from '../held-store.js';
import { companySessionRuntime } from '../company-session-runtime.js';
import { registerCompanyRoutes } from './routes/company-routes.js';
import {EmployeeGpuClient, registerEmployeeGpuRoutes} from '../employee-gpu-access.js';
import { EmployeeDiskBudgetService, caseFolderMeasurer } from '../employee-disk-budget-service.js';
import { registerEmployeeDiskBudgetRoutes } from './routes/employee-disk-budget-routes.js';
import { EmployeeModelService } from '../employee-model-service.js';
import { EmployeeModelStore } from '../employee-model-store.js';
import { AssignmentGoalService } from '../assignment-goal-service.js';
import { AssignmentGoalStore } from '../assignment-goal-store.js';
import { modelEmployee, registerEmployeeModelRoutes } from './routes/employee-model-routes.js';
import { type SleepingEndpoint } from './routes/custom-model-routes.js';
import { servedByOfficeModel } from '../docker-employee-local-model.js';
import { LOCAL_MODEL_TICK_MS, type LocalModelOnDemand } from '../local-model-on-demand.js';
import { officeLocalModel } from '../local-model-office.js';
import { officeModelContainer } from '../docker-office-model-container.js';
import { modelContainerDown } from '../office-model-container.js';
import { PackagedDockerEngineCommand } from '../docker-engine-command.js';
import { getCasesDir } from '../config/cases-dir.js';
import { EmbassyGuestClient } from '../embassy-guest-client.js';
import { registerEmbassyGuestRoutes } from './routes/embassy-guest-routes.js';
import { registerEmbassyPairingRoutes } from './routes/embassy-pairing-routes.js';
import { EmbassyHost } from '../embassy-host.js';
import { EmbassyGuestAvatars } from '../embassy-guest-avatars.js';
import { EmbassyPairing } from '../embassy-pairing.js';
import { registerWorkspaceFileRoutes } from './routes/workspace-file-routes.js';
import { registerBotsPageRoutes } from './routes/bots-page-routes.js';
import { registerPreviewRoutes } from './routes/preview-routes.js';
import { registerWorkspaceIconRoutes } from './routes/workspace-icon-routes.js';
import { registerChatPluginRoutes } from './routes/chat-plugin-routes.js';
import { WorkspaceIconStore } from '../workspace-icons.js';
/**
 * @fileoverview Reverie web server — central hub coordinating all subsystems.
 *
 * Fastify-based web server providing:
 * - ~111 REST API routes (delegated to `src/web/routes/` domain modules)
 * - SSE streaming at `/api/events` with backpressure handling
 * - Static file serving for the web UI (1-year cache in production)
 * - 60fps terminal streaming via batched PTY output (16-50ms adaptive)
 *
 * Coordinates: SessionManager, RespawnController, SubagentWatcher, TeamWatcher,
 * TranscriptWatcher, ImageWatcher, TunnelManager, PushSubscriptionStore,
 * PlanOrchestrator, RunSummaryTracker, FileStreamManager.
 *
 * Key exports:
 * - `WebServer` class — implements all port interfaces, extends EventEmitter
 * - `startWebServer(options)` — factory function to create and start the server
 *
 * Implements port interfaces: `SessionPort`, `EventPort`, `ConfigPort`,
 * `RespawnPort`, `MuxPort`, `FilePort`, `ScheduledPort`, `PushPort`, `TeamPort`
 * (see `src/web/ports/` for definitions)
 *
 * @dependencies All major subsystems (session, respawn-controller, subagent-watcher,
 *   team-watcher, tunnel-manager, state-store, etc.)
 * @consumedby src/index.ts (entry point), src/cli.ts
 * @emits SSE events via broadcast() — see sse-events.ts for full registry
 *
 * @module web/server
 */

import { createHash, randomUUID } from 'node:crypto';
import Fastify, { FastifyInstance, type FastifyRequest } from 'fastify';
import fastifyCompress from '@fastify/compress';
import fastifyCookie from '@fastify/cookie';
import fastifyStatic from '@fastify/static';
import fastifyWebsocket from '@fastify/websocket';
import { createOwnerTerminalRuntime } from '../owner-terminal-runtime.js';
import { registerOwnerTerminalRoutes } from './routes/owner-terminal-routes.js';
import fastifyMultipart from '@fastify/multipart';
import { pasteImageDirInUseByOtherSession, startPasteImageGc, uploadDirs } from './paste-image-gc.js';
import { CLEAN_EXIT_CLOSE_REASON, shouldCloseCleanlyExitedSession } from '../pane-exit-sweep.js';
import { join, dirname } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { fileURLToPath } from 'node:url';
import { existsSync, mkdirSync, readFileSync, chmodSync } from 'node:fs';
import fs from 'node:fs/promises';
import { execSync } from 'node:child_process';
import { hostname as getHostname, uptime as osUptime, homedir } from 'node:os';
import { deliverRecoveryPrompt } from '../company-recovery-prompt.js';
import { CompanyWake } from '../company-wake.js';
import { EmployeeSupervisor } from '../employee-supervisor.js';
import { officeSupervisorPorts } from '../employee-supervisor-office.js';
import { OfficeSelfRestart, OfficeSelfRestartRecord, operationHoldsRestart, ownCdiDevices, ownRestartPolicy, planMoveHoldsRestart } from '../office-self-restart.js';
import { startOfficeRecoveryLoops } from '../office-recovery-loops.js';
import { EmployeeSupervisorStore } from '../employee-supervisor-store.js';
import { SupervisorEscalations } from '../supervisor-escalation.js';
import { officeEscalationPorts } from '../supervisor-escalation-office.js';
import { SupervisorEscalationStore } from '../supervisor-escalation-store.js';
import { registerOfficeUpdateRoutes } from './routes/office-update-routes.js';
import { registerJobRoutes } from './routes/job-routes.js';
import { registerSupervisorEscalationRoutes } from './routes/supervisor-escalation-routes.js';
import { OfficeSignInCopy, type SignInProvider } from '../plan-signin-office-copy.js';
import {
  PlanSignInReconciler,
  describePlanSignInNotice,
  laptopSignInHolderId,
  type SignInHolderPort,
} from '../plan-signin-reconciler.js';
import { ownerStopPending } from '../owner-stop-journal.js';
import { HostResumeHandler, HostWorkerResumeStream } from '../host-worker-resume.js';
import { spendRebootRestore, autoRestorePinnedIfEnabled } from './routes/reboot-restore-routes.js';
import { planMoveHarness } from '../plan-move-launch.js';
import {
  initStartedAtFromProc,
  looksLikeHostReboot,
  newestPersistedActivity,
  planRebootRestore,
} from '../reboot-restore.js';
import { rebootRestoreRegistry } from './reboot-restore-registry.js';
import { dataPath, getDataDir, REVERIE_INSTANCE, resolveTmuxSocketName } from '../config/instance.js';
import { getAugmentedPath, getClaudeBinaryPath } from '../utils/claude-cli-resolver.js';
import { readRemoteHosts, rehydrateRemoteHostFields } from '../remote-hosts.js';
import type { RemoteWakeRegistry } from '../remote-wake.js';
import { normalizeBasePath, stripBasePath, joinBasePath } from '../config/base-path.js';
import { GLYPH, palette } from '../cli-style.js';
import { getHookSecret } from '../config/hook-secret.js';
import { EventEmitter } from 'node:events';
import { Session, cliTakesSessionModel, isExternalCliMode, type BackgroundTask } from '../session.js';
import type { ClaudeMode, SessionAttachmentHistoryItem, SessionMode, SessionState, WorkflowRunInfo } from '../types.js';
import { RespawnController, RespawnConfig } from '../respawn-controller.js';
import type { TerminalMultiplexer } from '../mux-interface.js';
import { createMultiplexer } from '../mux-factory.js';
import { TmuxManager } from '../tmux-manager.js';
import { OfficeScopedActionPublisher } from '../office-scoped-action-publisher.js';
import { MuxMetadataReconciliationService, registerMuxMetadataReconciliation, isMuxMetadataTransport } from '../mux-metadata-reconciliation.js';
import { getStore } from '../state-store.js';
import { envValue } from '../config/reverie-env.js';
import { routineAnnouncementRoomId } from '../config/routine-announcement-room.js';
import { TabLayoutService, type SessionPlacementHint } from '../tab-layout-service.js';
import type { TabLayout } from '../tab-layout.js';
import { ownerLayoutKey } from '../tab-layout-persistence.js';
import { readWebviews } from '../webview-store.js';
import { extractCompletionPhrase } from '../ralph-config.js';
import { fileStreamManager } from '../file-stream-manager.js';
import {
  subagentWatcher,
  type SubagentInfo,
  type SubagentToolCall,
  type SubagentProgress,
  type SubagentMessage,
  type SubagentToolResult,
} from '../subagent-watcher.js';
import { imageWatcher } from '../image-watcher.js';
import { workflowRunWatcher, summarizeRun } from '../workflow-run-watcher.js';
import { attachmentRegistry, buildFileThumbnailRoute, registerExternalAttachment } from '../attachment-registry.js';
import { folderGrants } from '../folder-listing.js';
import { getCli, enabledClis, listClis } from '../config/cli-registry/registry.js';
import { isCliEntryInstalled, probeStockCliAvailability } from '../utils/cli-installed-probes.js';
import { readCustomModelHosts } from '../custom-model-hosts.js';
import { applyCustomModelInjection, customModelConfigDir, removeConfigDir } from '../custom-model-injection-apply.js';
import { absentLaptopViewRefusal } from '../absent-laptop-view.js';
import type { CustomModelBookkeeping } from '../types/session.js';
import { registerGeneratedArtifactAttachment } from '../generated-artifact-attachments.js';
import {
  buildDetectedAttachmentHistoryItem,
  buildExternalAttachmentHistoryItem,
} from '../session-attachment-history.js';
import { TranscriptWatcher } from '../transcript-watcher.js';
import { TeamWatcher } from '../team-watcher.js';
import { TunnelManager } from '../tunnel-manager.js';
import { v4 as uuidv4 } from 'uuid';
import { createRequire } from 'node:module';
import { RunSummaryTracker } from '../run-summary.js';
import { PlanOrchestrator } from '../plan-orchestrator.js';
import { OrchestratorLoop } from '../orchestrator-loop.js';
import { getLifecycleLog } from '../session-lifecycle-log.js';
import { versionBackupFailure, versionBackupWarning } from '../version-backup.js';
import { applyWorkspaceHooks, pruneAgentSessionPreambles, removeAgentSessionPreamble } from '../hooks-config.js';
import { PushSubscriptionStore } from '../push-store.js';
import webpush from 'web-push';
import { sendChatPush } from '../chat-push.js';
import { SseStreamManager } from './sse-stream-manager.js';
import { ClientChurnMeter, churnPeer, countAbandonedRequests } from './client-churn.js';
import { deriveTabLayoutSseHint } from './tab-layout-sse.js';
import { deriveWebviewSseHint } from './webview-sse.js';
import {
  type FullAccessMissing,
  type SessionListenerRefs,
  createSessionListeners,
  attachSessionListeners,
  detachSessionListeners,
} from './session-listener-wiring.js';
import { sessionWaits } from './session-wait-registry.js';
import { intentStore } from '../intent-store.js';
import { AI_CHECK_MODEL } from '../config/ai-defaults.js';
import { approvalInbox } from './approval-inbox.js';
import { stopDeepSeekWeb } from '../deepseek-web-server.js';
import {
  wireRespawnListeners,
  setupTimedRespawn,
  restoreRespawnController,
  saveRespawnConfig,
  type RespawnWiringDeps,
} from './respawn-event-wiring.js';

import { reconcileUpdateOnBoot } from './self-update.js';

// Load version from package.json
const require = createRequire(import.meta.url);
const { version: APP_VERSION } = require('../../package.json');

/**
 * `/api/v1/*` is the versioned public alias of the (unversioned) `/api/*` routes.
 * Rewriting at the server level lets external clients pin to a stable surface while
 * the bundled frontend keeps using `/api/*`. See docs/api-reference.md.
 */
function rewriteApiV1Url(url: string): string {
  if (url === '/api/v1') return '/api';
  if (url.startsWith('/api/v1/')) return '/api/' + url.slice('/api/v1/'.length);
  return url;
}
import {
  getErrorMessage,
  createErrorResponse,
  ApiErrorCode,
  type PersistedRespawnConfig,
  type NiceConfig,
  type ImageDetectedEvent,
  type AttachmentDetectedEvent,
  DEFAULT_NICE_CONFIG,
} from '../types.js';
import {
  CleanupManager,
  KeyedDebouncer,
  StaleExpirationMap,
  startEventLoopMonitor,
  isSafePushEndpoint,
} from '../utils/index.js';
import type { EventLoopMonitorHandle } from '../utils/index.js';
import { MAX_CONCURRENT_SESSIONS, MAX_SSE_CLIENTS } from '../config/map-limits.js';
import { MAX_PASTE_IMAGE_BYTES } from '../config/buffer-limits.js';
import { resolveTerminalHistoryConfig } from '../config/terminal-history.js';
import { SseEvent } from './sse-events.js';
import { MAX_ROUTE_PARAM_LENGTH, ownerFor, patchOfficeSettings, resolveParentSessionId } from './route-helpers.js';
import { getLatestPlanUsage, setLatestCodexPlanUsage, setLatestAccountPlanUsage } from './plan-usage-latest.js';
import { SubscriptionUsageReader } from '../subscription-usage.js';
import { readSubscriptionProfiles } from '../subscription-profiles.js';
import { refreshPlanUsage } from '../plan-usage-refresh.js';
import { scanCodexSessionsHistory, codexThreadBySessionId } from '../codex-transcript.js';
import { registerSubscriptionProfileRoutes } from './routes/subscription-profile-routes.js';
import { RouteChannel } from '../rust-routes/channel.js';
import { ROUTE_MEDIA, ROUTE_STATUSES, rustRoutes } from '../rust-routes/config.js';
import { installResponseEnvelope } from './response-envelope.js';
import { SETTINGS, SUBSCRIPTION_PROFILES } from '../rust-routes/frames.js';
import { telemetrySignature } from '../usage-telemetry.js';
import { readCodexPlanUsage, resolveCodexBinaryPath } from '../utils/codex-cli-resolver.js';
import type { CronPort, ScheduledRun } from './ports/index.js';
import { RoutinesGrants } from '../routines-grants.js';
import { openDockerEmployeeRuntime, type DockerEmployeeRuntime } from '../docker-employee-runtime.js';
import { registerDockerWorkerIdentity } from '../docker-worker-identity.js';
import {
  registerAuthMiddleware,
  browserAuthSession,
  verifiedBasicAuthentication,
  acknowledgedPublicTransport,
  recheckTransportAuthentication,
  isCapabilityRequest,
  registerSecurityHeaders,
  registerHostGuard,
  isLostWebviewRootFrame,
  sendLostWebviewFramePage,
} from './middleware/auth.js';
import type { SessionPort as OwnerPolicySessions } from './ports/session-port.js';
import { serviceVerifier, ownerVerifier } from '../owner-auth/marks.js';
import { OwnerAuthStore } from '../owner-auth/store.js';
import { callerOf, registerOwnerPolicy } from '../owner-auth/policy.js';
import { registerResourceHistoryRoutes } from '../resource-history.js';
import { relations, runtimeLineage } from '../owner-auth/relations.js';
import { isBoardCoordinator } from '../board-permissions.js';
import { PublicationCredentialVault } from '../publication-credentials.js';
import { registerPublicationRoutes } from './routes/publication-routes.js';
import { registerEmployeeContextRoutes } from './routes/employee-context-routes.js';
import { registerEmployeeJournalRoutes } from './routes/employee-journal-routes.js';
import { EmployeeJournalStore } from '../employee-journal.js';
import { registerCompanyHireRoutes } from './routes/company-hire-routes.js';
import { DeferredLaunches } from '../deferred-launch.js';
import { registerSessionRuntimeRoutes, resumeOwnerStops } from './routes/session-runtime-routes.js';
import { registerProviderHoldRoutes } from './routes/provider-hold-routes.js';
import { ServerHealthMetadataProvider } from '../session-health-provider.js';
import { registerHealthMetadataProviderRoutes } from './routes/session-health-provider-routes.js';
import { registerOwnerRoutes } from '../owner-auth/routes.js';
import { isMultiUserMode } from '../config/multiuser.js';
import { bootstrapInitialAdmin, hasUsers, resolveClaudeModeForUsername } from '../user-store.js';
import { installRouteErrorHandler } from './route-error-handler.js';
import { isExplicitlyEnabled, isLoopbackBindHost, buildHostPolicy, type HostPolicy } from './network-auth-policy.js';
import {
  registerPushRoutes,
  registerTeamRoutes,
  registerTeammatePaneRoutes,
  registerMuxRoutes,
  registerFileRoutes,
  registerHtmlViewRoutes,
  registerStatusPageRoutes,
  registerBoardRoutes,
  registerScheduledRoutes,
  registerHookEventRoutes,
  registerApprovalRoutes,
  registerRebootRestoreRoutes,
  registerReadMyMindRoutes,
  registerGitStatusRoutes,
  profileEnvSources,
  registerAgentProfileRoutes,
  registerStatusTelemetryRoutes,
  registerSystemRoutes,
  registerCaseRoutes,
  registerSessionRoutes,
  registerRespawnRoutes,
  registerRalphRoutes,
  registerPlanRoutes,
  registerClipboardRoutes,
  registerHandbookRoutes,
  registerBoardPageRoutes,
  registerPlansPageRoutes,
  registerSearchRoutes,
  registerOrchestratorRoutes,
  registerCronRoutes,
  registerMeRoutes,
  registerAdminRoutes,
  registerWsRoutes,
  registerWebviewRoutes,
  registerTabLayoutRoutes,
  registerMcpSyncRoutes,
  registerDoctorRoutes,
  registerCustomModelRoutes,
  refreshAllCustomModelHosts,
  readCustomModelEndpointsEnabled,
  closeAllLlamaSwapLogTails,
  detectCustomModelSwapDisplacements,
  pruneIdleLlamaSwapLogTails,
  tryWebviewRefererFallback,
  registerCliRegistryRoutes,
} from './routes/index.js';
import { isLostWebviewFrameNavigation } from './webview-proxy.js';
import { AuthorQuotaFile } from '../cron/author-quota.js';
import { CronService } from '../cron/cron-service.js';
import { ChatroomService, type ChatroomServiceDeps } from '../chatroom-service.js';
import { ChatBackupScheduler } from '../chat-backup.js';
import { sendOwnerAlert } from '../owner-alert.js';
import { DecisionAlerts, waitingForOwner } from '../decision-alert.js';
import { ChatFileStore } from '../chatroom-files.js';
import { registerChatroomRoutes } from './routes/chatroom-routes.js';
import { RolesStore, seedAssignmentsFromEnv } from '../roles.js';
import { registerChatBotRoutes } from './routes/chat-bot-routes.js';
import { ChatBotRegistry } from '../chat-bots.js';
import { createInputWatch } from '../input-watch.js';
import { registerExpertRoutes } from './routes/expert-routes.js';
import { ExpertError, ExpertStore, sessionCreateBody } from '../experts.js';
import { appendAdminAudit } from './admin-audit.js';
import { registerVoiceTurnRoutes } from './routes/voice-turn-routes.js';
import { registerVoiceSpeakRoutes } from './routes/voice-speak-routes.js';
import { registerPlansRoutes } from './routes/plans-routes.js';
import { registerPlanMoveRoutes } from './routes/plan-move-routes.js';
import { authenticatedPlanMover } from './plan-move-auth.js';
import { PlanMoves, PlanMoveError } from '../plan-move.js';
import { PlanMoveStore } from '../plan-move-store.js';
import { PlanMoveHandoffStore } from '../plan-move-handoff-store.js';
import { PlanMoveOwedHandoffs } from '../plan-move-owed-handoff.js';
import { dockerPlanSourceRetirementSubject, dockerPlanSourceViewRetired, requireDockerPlanSourceRetirement } from '../docker-plan-source-retirement.js';
import {
  captureDockerPlanMoveRequester,
  captureDockerPlanMoveOriginalRequester,
  captureDockerPlanMoveSupervisorRequester,
  captureDockerPlanMoveFallbackRequester,
  requireDockerPlanMoveRequesterSource,
} from '../docker-plan-move-requester.js';
import { fallbackHandles, PlanFallback } from '../plan-fallback.js';
import { PlanFallbackStore } from '../plan-fallback-store.js';
import { officePlanFallbackPorts, planFallbackGranted } from '../plan-fallback-office.js';
import { registerPlanFallbackRoutes } from './routes/plan-fallback-routes.js';
import { PlanMoveRequests } from '../plan-request.js';
import { PlanRequestStore } from '../plan-request-store.js';
import { PlanRequestCapabilities } from '../plan-request-capability.js';
import { deliverPlanRequest, planRequestWorkerRouting } from '../plan-request-prompt.js';
import { registerPlanRequestRoutes } from './routes/plan-request-routes.js';
import { planMoveExecutor, planMoveSessionResponse, type PlanMoveRuntime } from '../plan-move-runtime.js';
import {ResourceReplacementController, registerResourceReplacementRoutes} from '../resource-replacement-controller.js';
import { FleetResourcesService, registerFleetResourceRoutes } from '../resource-fleet-service.js';
import { EmployeeResourcesService, registerEmployeeResourceRoutes } from '../resource-employee-service.js';
import { PoolInstallationController, registerPoolInstallationRoutes } from '../pool-installation-controller.js';
import { PlanService } from '../plan-accounts.js';
import { PlanCostTracker } from '../plan-agent-burn.js';
import { githubData, type GithubArgs } from '../cron/github-source.js';
import { readFixedPr } from '../cron/fixed-github-watch.js';
import { registerBotWatches } from '../bot-watches-runtime.js';
import { appendBurnLog, burnLogLines, burnWatchData, hostLoadData, plansPaceData } from '../cron/post-sources.js';
import { AccountLoginService, defaultLoginDeps } from '../account-login.js';
import { computeFrontendBuildId } from './frontend-build-id.js';
import { closeThroughFront, FrontChannel } from '../rust-front/front.js';

/** How long stop() waits for the front channel to flush its last frames, `unbind` included, before failing. */
const FRONT_FINISH_MS = 5000;

/**
 * The front's channel when this process was started as its child. The selected launcher sets
 * REVERIE_FRONT_CHILD before exec; the front supplies fd 3 to that child.
 */
export function frontFromEnvironment(
  env: NodeJS.ProcessEnv = process.env,
  open: () => FrontChannel = () => FrontChannel.fromInheritedFd()
): FrontChannel | undefined {
  return env.REVERIE_FRONT_CHILD === '1' ? open() : undefined;
}

const __dirname = dirname(fileURLToPath(import.meta.url));

// Bounded, predictable shape for SSE client identifiers: alphanumerics, `_`, `-`.
// Length range covers crypto.randomUUID() (36 chars) plus any short stable IDs,
// while capping growth of `sseClientsById` and blocking pathological inputs.
const SSE_CLIENT_ID_RE = /^[A-Za-z0-9_-]{8,64}$/;
const CODEX_USAGE_POLL_INTERVAL_MS = 5 * 60_000;
const CUSTOM_MODEL_REDISCOVER_INTERVAL_MS = 5 * 60_000;
// Much shorter than the model-LIST refresh above on purpose: this catches an actual
// eviction (a session's model no longer loaded, silently swapped out by another
// session's use), which the user wants to know about promptly, not once every 5
// minutes. Cheap either way — one /running GET per distinct endpoint with at least
// one live custom-model session, not per session.
const CUSTOM_MODEL_SWAP_CHECK_INTERVAL_MS = 20_000;
/** How often a session whose input a launch denial still holds has its terminal re-read. */
const PROVIDER_HOLD_RECHECK_MS = 15_000;

function escapeHtmlText(value: string): string {
  return value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
}

/**
 * Escapes a JSON string for safe embedding as the body of an inline `<script>`
 * tag: `<` becomes the six-character sequence `<`, which both a JSON
 * parser and a plain JS string literal decode back to `<` (both treat
 * `\uXXXX` identically), but which can never itself form the two literal
 * characters `<` `/` a browser's HTML tokenizer looks for to end the tag. A
 * value containing a literal `</script>` would otherwise close the tag early
 * and turn the rest of the document into inert script-body text. Exported so
 * it unit-tests without constructing a WebServer (which needs a real tmux).
 */
export function escapeScriptJson(json: string): string {
  return json.replace(/</g, '\\u003c');
}

import {
  SESSIONS_LIST_CACHE_TTL,
  SCHEDULED_CLEANUP_INTERVAL,
  SCHEDULED_RUN_MAX_AGE,
  SSE_HEARTBEAT_INTERVAL,
  SESSION_LIMIT_WAIT_MS,
  ITERATION_PAUSE_MS,
  STATS_COLLECTION_INTERVAL_MS,
  INACTIVITY_TIMEOUT_MS,
  CRON_TICK_INTERVAL,
} from '../config/server-timing.js';

/**
 * Get or generate a self-signed TLS certificate for HTTPS.
 * Certs are stored in ~/.reverie/certs/ and reused across restarts.
 */
function getOrCreateSelfSignedCert(): { key: string; cert: string } {
  const certsDir = dataPath('certs');
  const keyPath = join(certsDir, 'server.key');
  const certPath = join(certsDir, 'server.crt');

  if (existsSync(keyPath) && existsSync(certPath)) {
    return {
      key: readFileSync(keyPath, 'utf-8'),
      cert: readFileSync(certPath, 'utf-8'),
    };
  }

  mkdirSync(certsDir, { recursive: true, mode: 0o700 });

  // Generate self-signed cert valid for 365 days, covering localhost and common LAN access patterns
  execSync(
    `openssl req -x509 -newkey rsa:2048 -nodes ` +
      `-keyout "${keyPath}" -out "${certPath}" ` +
      `-days 365 -subj "/CN=reverie" ` +
      `-addext "subjectAltName=DNS:localhost,IP:127.0.0.1,IP:0.0.0.0"`,
    { stdio: 'pipe' }
  );

  // Restrict private key to owner-only (prevent other local users from reading it)
  chmodSync(keyPath, 0o600);

  return {
    key: readFileSync(keyPath, 'utf-8'),
    cert: readFileSync(certPath, 'utf-8'),
  };
}

/** PID 1's start time (ms), or undefined when /proc is unreadable. See initStartedAtFromProc. */
function readInitStartedAt(): number | undefined {
  try {
    return initStartedAtFromProc(
      readFileSync('/proc/1/stat', 'utf-8'),
      readFileSync('/proc/uptime', 'utf-8'),
      Date.now()
    );
  } catch {
    return undefined;
  }
}

export class WebServer extends EventEmitter {
  private app: FastifyInstance;
  private dockerEmployeeRuntime?: DockerEmployeeRuntime;
  private sessions: Map<string, Session> = new Map();
  private respawnControllers: Map<string, RespawnController> = new Map();
  private decisionAlertTimer: NodeJS.Timeout | null = null;
  private respawnTimers: Map<string, { timer: NodeJS.Timeout; endAt: number; startedAt: number }> = new Map();
  private runSummaryTrackers: Map<string, RunSummaryTracker> = new Map();
  private transcriptWatchers: Map<string, TranscriptWatcher> = new Map();
  // Store session listener references for explicit cleanup (prevents memory leaks)
  private sessionListenerRefs: Map<string, SessionListenerRefs> = new Map();
  private scheduledRuns: Map<string, ScheduledRun> = new Map();
  /** De-dupe state for the swap-displacement sweep — see detectCustomModelSwapDisplacements. */
  private _customModelDisplacedNotified: Set<string> = new Set();
  /** Cron service (assigned in setupRoutes). */
  private cronService!: CronService;
  private chatroomService!: ChatroomService;
  private embassyGuestClient!: EmbassyGuestClient;
  private embassyHost!: EmbassyHost;
  private embassyPairing!: EmbassyPairing;
  /** Optional stores whose file could not be loaded hold only their feature and are loaded again on a timer. */
  private readonly storeHolds: StoreHold[] = [];
  private embassyPairingHold?: StoreHold;
  /** The embassy polls run (never in test mode); a store loaded again later starts its own. */
  private embassyLoopsStarted = false;
  private inputWatch?: ReturnType<typeof createInputWatch>;
  private chatBackup: ChatBackupScheduler | undefined;
  private companyService!: CompanyService;
  private companyWake!: CompanyWake;
  private hostResumeStream?: HostWorkerResumeStream;
  private companyWakeReady = false;
  /** Present only under the boxed laptop runtime. */
  private employeeSupervisor?: EmployeeSupervisor;
  /** The supervisor's last rung: another agent asked to fix what its fixed rules did not. */
  private supervisorEscalations?: SupervisorEscalations;
  /** Each employee's goal set from their open Board assignments, and the rules-room reminder. */
  private assignmentGoals?: AssignmentGoalService;
  /** The office model server loaded on demand (local-model-on-demand.ts), when this office manages one. */
  private localModel?: LocalModelOnDemand;
  /** The model container that holds the GPU, where the office container requests none (office-model-container.ts). */
  private readonly modelContainer = officeModelContainer(new PackagedDockerEngineCommand(), {
    log: (line) => console.log(line),
    audit: (entry) => void appendAdminAudit(entry),
  });
  /** The office model is unloaded: the periodic endpoint sweeps must not load it for nothing. */
  private readonly modelAsleep: SleepingEndpoint = (host) =>
    this.localModel?.quiet() === true && servedByOfficeModel(host);
  private officeSelfRestart?: OfficeSelfRestart;
  private planSignIn?: PlanSignInReconciler;
  /** Present only under the boxed laptop runtime. */
  private planFallback?: PlanFallback;
  private workerViewerReconnect?: WorkerViewerReconnect;
  private workerProviderHealth?: Pick<WorkerProviderHealth, 'read' | 'refresh' | 'close'>;
  /** The console Board, once created; the chat digest reads it for an agent's own cards. */
  private boardStore?: BoardStore;
  private chatBots?: ChatBotRegistry;
  private cronPort!: CronPort;
  private planService!: PlanService;
  /** Per-session status-line cost samples, for per-agent plan burn. */
  private readonly planCosts = new PlanCostTracker(dataPath('plan-agent-cost-history.json'));
  private accountLogins: AccountLoginService | null = null;
  /** Fingerprint of the served frontend, sent in `init` so stale tabs can offer a reload. */
  private frontendBuildId = 'unknown';
  /**
   * Wake-on-LAN registry, returned by `registerSessionRoutes`. Held for its LIFETIME
   * only — `drop()` on session cleanup, `stop()` on shutdown. Waking from here would
   * re-wake a host on every timer tick (the invariant `remote-wake.ts` documents), so
   * the wiring guard in `test/remote-wake.test.ts` pins that this file calls nothing
   * but `drop`/`stop` on it.
   */
  private remoteWake: RemoteWakeRegistry | null = null;
  private sse: SseStreamManager;
  /** Stream reopens and abandoned requests per client over the last ten minutes, for the owner (client-churn.ts). */
  private readonly clientChurn = new ClientChurnMeter();
  private store = getStore();
  private statePublicationUnsubscribe?: () => void;
  private muxMetadataUnsubscribe?: () => void;
  private muxMetadataService?: MuxMetadataReconciliationService;
  private muxMetadataPublisher?: OfficeScopedActionPublisher;
  private tabLayouts!: TabLayoutService;
  private port: number;

  /**
   * The port the server is actually listening on once `start()` has resolved — the
   * OS-assigned one for `new WebServer(0, …)` — and the constructor's port before that.
   */
  get boundPort(): number {
    return this.port;
  }
  private host: string;
  private https: boolean;
  /** Reverse-proxy sub-path prefix (normalized: '' for root, or '/foo'). */
  private basePath: string;
  private testMode: boolean;
  private mux: TerminalMultiplexer;
  // Centralized cleanup for standalone timers (intervals + resettable timeouts)
  private cleanup = new CleanupManager();
  // Cached light state for SSE init (avoids rebuilding on every reconnect)
  private cachedLightState: { data: Record<string, unknown>; timestamp: number } | null = null;
  private static readonly LIGHT_STATE_CACHE_TTL_MS = 1000;
  // Cached sessions list for getLightSessionsState() (avoids re-serializing all sessions on every call)
  private cachedSessionsList: { data: unknown[]; timestamp: number } | null = null;
  // Token recording for daily stats (track what's been recorded to avoid double-counting)
  private lastRecordedTokens: Map<string, { input: number; output: number }> = new Map();
  private codexUsageRefreshInFlight = false;
  private subscriptionUsageReader = new SubscriptionUsageReader(APP_VERSION);
  private subscriptionRefreshInFlight = false;
  private lastCodexUsageSignature: string | null = null;
  // Server startup time for respawn grace period calculation
  private readonly serverStartTime: number = Date.now();
  // Pending respawn start timers (for cleanup on shutdown)
  private pendingRespawnStarts: Map<string, NodeJS.Timeout> = new Map();
  // Active plan orchestrators (for cancellation via API)
  private activePlanOrchestrators: Map<string, PlanOrchestrator> = new Map();
  private persistDeb = new KeyedDebouncer(100);
  // Stored listener handlers for cleanup
  private subagentWatcherHandlers: {
    discovered: (info: SubagentInfo) => void;
    updated: (info: SubagentInfo) => void;
    toolCall: (data: SubagentToolCall) => void;
    toolResult: (data: SubagentToolResult) => void;
    progress: (data: SubagentProgress) => void;
    message: (data: SubagentMessage) => void;
    completed: (info: SubagentInfo) => void;
    error: (error: Error, agentId?: string) => void;
  } | null = null;
  private imageWatcherHandlers: {
    detected: (event: ImageDetectedEvent) => void;
    attachmentDetected: (event: AttachmentDetectedEvent) => void;
    error: (error: Error, sessionId?: string) => void;
  } | null = null;
  private workflowRunWatcherHandlers: {
    discovered: (info: WorkflowRunInfo) => void;
    updated: (info: WorkflowRunInfo) => void;
    removed: (data: { runId: string }) => void;
  } | null = null;
  private tunnelManager: TunnelManager = new TunnelManager();
  private authSessions: StaleExpirationMap<string, import('./ports/auth-port.js').AuthSessionRecord> | null = null;
  private authFailures: StaleExpirationMap<string, number> | null = null;
  private qrAuthFailures: StaleExpirationMap<string, number> | null = null;
  private hookSecretFailures: StaleExpirationMap<string, number> | null = null;
  private userFailures: StaleExpirationMap<string, number> | null = null;
  private pushStore: PushSubscriptionStore = new PushSubscriptionStore();
  private teamWatcher: TeamWatcher = new TeamWatcher();
  private _orchestratorLoop: import('../orchestrator-loop.js').OrchestratorLoop | null = null;
  private readonly titleHostname: string;
  private windowTitle: string;
  private readonly indexHtmlTemplate: string;
  private readonly allowUnauthenticatedNetwork: boolean;
  private _pasteImageGcStop: (() => void) | null = null;
  private _eventLoopMonitor: EventLoopMonitorHandle | null = null;
  /** Opt-in hooks-only listener on the docker bridge gateway (REVERIE_DOCKER_BRIDGE_HOOKS). */
  private _dockerBridgeServer: import('node:http').Server | import('node:https').Server | null = null;
  private teamWatcherHandlers: {
    teamCreated: (config: unknown) => void;
    teamUpdated: (config: unknown) => void;
    teamRemoved: (config: unknown) => void;
    taskUpdated: (data: unknown) => void;
  } | null = null;
  constructor(
    port: number = 3000,
    https: boolean = false,
    testMode: boolean = false,
    host: string = '127.0.0.1',
    titleHostname?: string,
    allowUnauthenticatedNetwork: boolean = false,
    basePath: string = '',
    private readonly goalPorts?: GoalServerInput,
    /** Explicit tracked service authentication config; absent means /api/service-decisions always answers 403. */
    private readonly serviceAuthConfig?: string,
    private readonly resourceReplacementEnabled: boolean = false,
    /** The Rust front's channel, when the front owns the listening sockets and TLS; absent, TS listens itself. */
    private readonly front?: FrontChannel
  ) {
    super();
    this.setMaxListeners(0);
    this.host = host;
    this.port = port;
    this.https = https;
    // Normalize so callers may pass raw operator input; '' == mounted at root.
    this.basePath = normalizeBasePath(basePath || process.env.REVERIE_BASE_URL);
    this.testMode = testMode;
    this.allowUnauthenticatedNetwork =
      allowUnauthenticatedNetwork || isExplicitlyEnabled(process.env.REVERIE_ALLOW_UNAUTHENTICATED_NETWORK);
    this.titleHostname = titleHostname || getHostname();
    this.windowTitle = `reverie:${this.titleHostname}`;
    this.indexHtmlTemplate = readFileSync(join(__dirname, 'public', 'index.html'), 'utf-8');
    this.frontendBuildId = computeFrontendBuildId(join(__dirname, 'public'));

    // Ingress: strip the reverse-proxy prefix so all internal routing stays
    // prefix-agnostic (routes are still declared at `/api/...`, `/`, `/ws/...`).
    // Requests that arrive WITHOUT the prefix (hooks, health checks, the docker
    // bridge — all hitting the raw port) pass through unchanged. Then apply the
    // existing /api/v1 alias rewrite.
    const rewriteUrl = (req: { url?: string }): string => rewriteApiV1Url(stripBasePath(this.basePath, req.url || ''));
    if (https && !front) {
      const { key, cert } = getOrCreateSelfSignedCert();
      this.app = Fastify({
        logger: false,
        https: { key, cert },
        rewriteUrl,
        routerOptions: { maxParamLength: MAX_ROUTE_PARAM_LENGTH },
      });
    } else {
      // Behind the front, TLS is the front's: it reads these same files once asked to bind with TLS, and
      // `this.https` keeps every cookie, header and protocol rule as it is.
      if (https) getOrCreateSelfSignedCert();
      this.app = Fastify({ logger: false, rewriteUrl, routerOptions: { maxParamLength: MAX_ROUTE_PARAM_LENGTH } });
    }
    if (front) closeThroughFront(this.app, front);
    this.mux = createMultiplexer();
    this.sse = new SseStreamManager(
      {
        getSessionStateWithRespawn: (sessionId) => {
          const session = this.sessions.get(sessionId);
          return session ? this.getSessionStateWithRespawn(session) : null;
        },
        resolveSessionOwner: (sessionId) => this.sessions.get(sessionId)?.owner,
      },
      this.cleanup
    );
    this.tabLayouts = new TabLayoutService({
      store: this.store,
      sessions: this.sessions,
      readWebviews: () => readWebviews(getDataDir()),
      broadcast: this.broadcast.bind(this),
      broadcastSessionOrder: (change) => {
        this.cachedLightState = null;
        this.sse.broadcastSessionOrder(change);
      },
      // Fresh, not the 2s cache: the settings PUT does not invalidate it, and a
      // flip must apply to the very next spawn.
      childrenFollowParent: async () => (await this.readSettings(true)).spawnedTabsFollowParent === true,
    });
    if (this.testMode) this.tabLayouts.markRestorationSkipped();

    // Approvals Inbox → SSE. The singleton has no server reference; these
    // callbacks are its only way out. Broadcasts carry sessionId, so the
    // multi-user SSE scoping applies to them like any session event.
    const broadcastApproval = (event: string, item: import('./approval-inbox.js').ApprovalItem) => {
      const session = this.sessions.get(item.sessionId);
      const original = approvalInbox.notificationOwner(item, session);
      this.sse.broadcast(event, approvalInbox.publicItem(item, session), isMultiUserMode()
        ? original?.owner ? {username: original.owner, sessionScoped: true} : {adminOnly: true} : undefined);
    };
    approvalInbox.onPending = (item) => {
      broadcastApproval(SseEvent.ApprovalPending, item);
      this.inputWatch?.pending(item);
    };
    approvalInbox.onUpdated = (item) => broadcastApproval(SseEvent.ApprovalUpdated, item);
    approvalInbox.onResolved = (info) => this.broadcast(SseEvent.ApprovalResolved, { ...info });

    // Set up mux event listeners
    this.mux.on('sessionCreated', (session) => {
      this.broadcast(SseEvent.MuxCreated, session);
    });
    this.mux.on('sessionKilled', (data) => {
      this.broadcast(SseEvent.MuxKilled, data);
    });
    this.mux.on('sessionDied', (data) => {
      getLifecycleLog().log({
        event: 'mux_died',
        sessionId: (data as { sessionId?: string }).sessionId || 'unknown',
        extra: data as Record<string, unknown>,
      });
      this.broadcast(SseEvent.MuxDied, data);
    });
    this.mux.on('statsUpdated', (sessions) => {
      this.broadcast(SseEvent.MuxStatsUpdated, sessions);
    });
    // Ark0N/Codeman#446 — a pane read finished. Internal only: the field reaches
    // the browser on `session:updated`, and no SSE event was added for it.
    this.mux.on('paneExitsUpdated', () => {
      this.applyPaneExits();
    });

    // COD-108 — remote-session auto-reconnect. The TmuxManager watcher detects a
    // dead remote pane and emits `remoteSessionDropped`; the session owner (here)
    // reassembles the respawn options and reattaches via Session.reattachRemote()
    // (D1: the watcher does NOT reassemble options itself). On success we reset
    // the watcher's backoff; on failure the backoff schedules the next attempt.
    this.mux.on('remoteSessionDropped', (data) => {
      const { sessionId, attempt } = data as { sessionId: string; attempt: number };
      this.broadcast(SseEvent.RemoteSessionDropped, { sessionId, attempt });
      void this.handleRemoteSessionDropped(sessionId);
    });
    this.mux.on('remoteReconnectExhausted', (data) => {
      const { sessionId } = data as { sessionId: string };
      console.warn(`[Server] Remote auto-reconnect exhausted for session ${sessionId}`);
      this.broadcast(SseEvent.RemoteReconnectExhausted, { sessionId });
    });

    // Set up subagent watcher listeners
    this.setupSubagentWatcherListeners();
    this.setupWorkflowRunWatcherListeners();

    // Set up image watcher listeners
    this.setupImageWatcherListeners();

    // Set up team watcher listeners
    this.setupTeamWatcherListeners();

    // Set up tunnel manager listeners
    this.tunnelManager.on('started', (data: { url: string }) => {
      this.sse.setTunnelActive(true);
      this.broadcast(SseEvent.TunnelStarted, data);
    });
    this.tunnelManager.on('stopped', () => {
      this.sse.setTunnelActive(false);
      this.broadcast(SseEvent.TunnelStopped, {});
    });
    this.tunnelManager.on('error', (message: string) => {
      this.broadcast(SseEvent.TunnelError, { message });
    });
    this.tunnelManager.on('progress', (data: { message: string }) => {
      this.broadcast(SseEvent.TunnelProgress, data);
    });

    // QR token rotation — broadcast inline SVG for instant desktop refresh
    this.tunnelManager.on('qrTokenRotated', async () => {
      const url = this.tunnelManager.getUrl();
      if (url && process.env.REVERIE_PASSWORD) {
        try {
          const svg = await this.tunnelManager.getQrSvg(url);
          this.broadcast(SseEvent.TunnelQrRotated, { svg });
        } catch {
          // QR generation failed — skip this rotation
        }
      }
    });

    this.tunnelManager.on('qrTokenRegenerated', async () => {
      const url = this.tunnelManager.getUrl();
      if (url && process.env.REVERIE_PASSWORD) {
        try {
          const svg = await this.tunnelManager.getQrSvg(url);
          this.broadcast(SseEvent.TunnelQrRegenerated, { svg });
        } catch {
          // QR generation failed — skip
        }
      }
    });
  }

  /**
   * Set up event listeners for subagent watcher.
   * Broadcasts real-time subagent activity to SSE clients.
   *
   * The SubagentWatcher now extracts descriptions directly from the parent session's
   * transcript, which contains the exact Task tool call with the description parameter.
   * This is more reliable than the previous timing-based correlation approach.
   */
  /** The Rust handler channel for `route` when the owner moved it, closed with the server; otherwise none. */
  private rustRouteChannel(route: string): RouteChannel | undefined {
    const config = rustRoutes(process.env);
    if (!config?.moved.has(route)) return undefined;
    const channel = new RouteChannel({
      handlerPath: config.handlerPath,
      statuses: ROUTE_STATUSES,
      media: ROUTE_MEDIA,
      log: (message) => this.app.log.warn(message),
    });
    this.app.addHook('onClose', async () => {
      await channel.close();
    });
    return channel;
  }

  private setupSubagentWatcherListeners(): void {
    // Store handlers for cleanup on shutdown
    this.subagentWatcherHandlers = {
      discovered: (info: SubagentInfo) => this.broadcast(SseEvent.SubagentDiscovered, info),
      updated: (info: SubagentInfo) => this.broadcast(SseEvent.SubagentUpdated, info),
      toolCall: (data: SubagentToolCall) => this.broadcast(SseEvent.SubagentToolCall, data),
      toolResult: (data: SubagentToolResult) => this.broadcast(SseEvent.SubagentToolResult, data),
      progress: (data: SubagentProgress) => this.broadcast(SseEvent.SubagentProgress, data),
      message: (data: SubagentMessage) => this.broadcast(SseEvent.SubagentMessage, data),
      completed: (info: SubagentInfo) => this.broadcast(SseEvent.SubagentCompleted, info),
      error: (error: Error, agentId?: string) => {
        console.error(`[SubagentWatcher] Error${agentId ? ` for ${agentId}` : ''}:`, error.message);
      },
    };

    subagentWatcher.on('subagent:discovered', this.subagentWatcherHandlers.discovered);
    subagentWatcher.on('subagent:updated', this.subagentWatcherHandlers.updated);
    subagentWatcher.on('subagent:tool_call', this.subagentWatcherHandlers.toolCall);
    subagentWatcher.on('subagent:tool_result', this.subagentWatcherHandlers.toolResult);
    subagentWatcher.on('subagent:progress', this.subagentWatcherHandlers.progress);
    subagentWatcher.on('subagent:message', this.subagentWatcherHandlers.message);
    subagentWatcher.on('subagent:completed', this.subagentWatcherHandlers.completed);
    subagentWatcher.on('subagent:error', this.subagentWatcherHandlers.error);
  }

  /**
   * Clean up subagent watcher listeners to prevent memory leaks.
   */
  private cleanupSubagentWatcherListeners(): void {
    if (this.subagentWatcherHandlers) {
      subagentWatcher.off('subagent:discovered', this.subagentWatcherHandlers.discovered);
      subagentWatcher.off('subagent:updated', this.subagentWatcherHandlers.updated);
      subagentWatcher.off('subagent:tool_call', this.subagentWatcherHandlers.toolCall);
      subagentWatcher.off('subagent:tool_result', this.subagentWatcherHandlers.toolResult);
      subagentWatcher.off('subagent:progress', this.subagentWatcherHandlers.progress);
      subagentWatcher.off('subagent:message', this.subagentWatcherHandlers.message);
      subagentWatcher.off('subagent:completed', this.subagentWatcherHandlers.completed);
      subagentWatcher.off('subagent:error', this.subagentWatcherHandlers.error);
      this.subagentWatcherHandlers = null;
    }
  }

  /**
   * Bridge WorkflowRunWatcher events → SSE. Broadcasts run SUMMARIES (no agents[])
   * to keep payloads small; the full agents[] is fetched per-run via
   * GET /api/workflows/:runId when the user selects a run.
   */
  private setupWorkflowRunWatcherListeners(): void {
    this.workflowRunWatcherHandlers = {
      discovered: (info: WorkflowRunInfo) => this.broadcast(SseEvent.WorkflowRunDiscovered, summarizeRun(info)),
      updated: (info: WorkflowRunInfo) => this.broadcast(SseEvent.WorkflowRunUpdated, summarizeRun(info)),
      removed: (data: { runId: string }) => this.broadcast(SseEvent.WorkflowRunRemoved, data),
    };
    workflowRunWatcher.on('run_discovered', this.workflowRunWatcherHandlers.discovered);
    workflowRunWatcher.on('run_updated', this.workflowRunWatcherHandlers.updated);
    workflowRunWatcher.on('run_removed', this.workflowRunWatcherHandlers.removed);
  }

  private cleanupWorkflowRunWatcherListeners(): void {
    if (this.workflowRunWatcherHandlers) {
      workflowRunWatcher.off('run_discovered', this.workflowRunWatcherHandlers.discovered);
      workflowRunWatcher.off('run_updated', this.workflowRunWatcherHandlers.updated);
      workflowRunWatcher.off('run_removed', this.workflowRunWatcherHandlers.removed);
      this.workflowRunWatcherHandlers = null;
    }
  }

  /**
   * Set up event listeners for image watcher.
   * Broadcasts image detection events to SSE clients for auto-popup.
   */
  private setupImageWatcherListeners(): void {
    // Store handlers for cleanup on shutdown
    this.imageWatcherHandlers = {
      detected: (event: ImageDetectedEvent) => this.broadcast(SseEvent.ImageDetected, event),
      attachmentDetected: (event: AttachmentDetectedEvent) => {
        const attachmentEvent = {
          ...event,
          source: event.source || 'detected',
          thumbnailUrl:
            event.thumbnailUrl || buildFileThumbnailRoute(event.sessionId, event.relativePath || event.fileName),
        };
        const session = this.sessions.get(event.sessionId);
        if (session) {
          session.upsertAttachmentHistory(buildDetectedAttachmentHistoryItem(attachmentEvent));
          this.persistSessionState(session);
        }
        this.broadcast(SseEvent.AttachmentDetected, attachmentEvent);
      },
      error: (error: Error, sessionId?: string) => {
        console.error(`[ImageWatcher] Error${sessionId ? ` for ${sessionId}` : ''}:`, error.message);
      },
    };

    imageWatcher.on('image:detected', this.imageWatcherHandlers.detected);
    imageWatcher.on('attachment:detected', this.imageWatcherHandlers.attachmentDetected);
    imageWatcher.on('image:error', this.imageWatcherHandlers.error);
  }

  /**
   * Clean up image watcher listeners to prevent memory leaks.
   */
  private cleanupImageWatcherListeners(): void {
    if (this.imageWatcherHandlers) {
      imageWatcher.off('image:detected', this.imageWatcherHandlers.detected);
      imageWatcher.off('attachment:detected', this.imageWatcherHandlers.attachmentDetected);
      imageWatcher.off('image:error', this.imageWatcherHandlers.error);
      this.imageWatcherHandlers = null;
    }
  }

  /**
   * Set up event listeners for team watcher.
   * Broadcasts team activity events to SSE clients.
   */
  private setupTeamWatcherListeners(): void {
    this.teamWatcherHandlers = {
      teamCreated: (config: unknown) => this.broadcast(SseEvent.TeamCreated, config),
      teamUpdated: (config: unknown) => this.broadcast(SseEvent.TeamUpdated, config),
      teamRemoved: (config: unknown) => this.broadcast(SseEvent.TeamRemoved, config),
      taskUpdated: (data: unknown) => this.broadcast(SseEvent.TeamTaskUpdated, data),
    };

    this.teamWatcher.on('teamCreated', this.teamWatcherHandlers.teamCreated);
    this.teamWatcher.on('teamUpdated', this.teamWatcherHandlers.teamUpdated);
    this.teamWatcher.on('teamRemoved', this.teamWatcherHandlers.teamRemoved);
    this.teamWatcher.on('taskUpdated', this.teamWatcherHandlers.taskUpdated);
  }

  /**
   * Clean up team watcher listeners to prevent memory leaks.
   */
  private cleanupTeamWatcherListeners(): void {
    if (this.teamWatcherHandlers) {
      this.teamWatcher.off('teamCreated', this.teamWatcherHandlers.teamCreated);
      this.teamWatcher.off('teamUpdated', this.teamWatcherHandlers.teamUpdated);
      this.teamWatcher.off('teamRemoved', this.teamWatcherHandlers.teamRemoved);
      this.teamWatcher.off('taskUpdated', this.teamWatcherHandlers.taskUpdated);
      this.teamWatcherHandlers = null;
    }
  }

  /**
   * Add a tentative session only after its owner layout accepts the creation.
   * The session enters the live map inside the layout service's owner lock, so
   * the placement it asked for (`tabGroupId`) lands in the same versioned write
   * that first records it.
   */
  private async registerSessionWithLayout(
    session: Session,
    placement?: SessionPlacementHint,
    admitted?: () => boolean
  ): Promise<TabLayout> {
    const id = session.id;
    const owner = session.owner;
    const original = this.sessions.get(id);
    const requireCurrent = () => {
      if (this.cleaningUp.has(id)) throw new Error('Session cleanup is in progress');
      if (
        session.id !== id ||
        session.owner !== owner ||
        (original && original !== session) ||
        this.sessions.get(id) !== original
      )
        throw new Error('Original session registration changed');
    };
    const requirePublished = () => {
      if (
        this.cleaningUp.has(id) ||
        session.id !== id ||
        session.owner !== owner ||
        this.sessions.get(id) !== session ||
        (admitted && !admitted())
      )
        throw new Error('Original session registration changed before publication');
    };
    requireCurrent();
    const layout = await this.tabLayouts.sessionCreated(
      ownerLayoutKey(owner),
      id,
      placement,
      () => {
        requireCurrent();
        if (admitted && !admitted()) throw new Error('Session creation admission changed before registration');
        if (admitted && this.sessions.has(session.id)) throw new Error('Fresh session identity is already registered');
        this.sessions.set(session.id, session);
        return () => {
          if (this.sessions.get(session.id) === session) {
            if (original) this.sessions.set(session.id, original);
            else this.sessions.delete(session.id);
          }
        };
      },
      requirePublished
    );
    requirePublished();
    return layout;
  }

  /**
   * Build a route context object satisfying all 5 port interfaces.
   * Single object with zero runtime cost — ISP enforced at the type level.
   */
  private readonly terminalInput = new TerminalInputService();

  private createRouteContext() {
    // eslint-disable-next-line @typescript-eslint/no-this-alias
    const self = this;
    return {
      // SessionPort
      terminalInput: this.terminalInput,
      sessions: this.sessions as ReadonlyMap<string, Session>,
      addSession: this.registerSessionWithLayout.bind(this),
      tabLayouts: this.tabLayouts,
      cleanupSession: this.cleanupSession.bind(this),
      setupSessionListeners: this.setupSessionListeners.bind(this),
      persistSessionState: this.persistSessionState.bind(this),
      persistSessionStateNow: this._persistSessionStateNow.bind(this),
      reapplyPersistedSessionState: this.reapplyPersistedSessionState.bind(this),
      discardPartiallyBuiltSession: this.discardPartiallyBuiltSession.bind(this),
      discardAbsentLaptopView: this.discardAbsentLaptopView.bind(this),
      retireDockerPlanSource: this.retireDockerPlanSource.bind(this),
      getSessionStateWithRespawn: this.getSessionStateWithRespawn.bind(this),
      // EventPort
      broadcast: this.broadcast.bind(this),
      sendPushNotifications: this.sendPushNotifications.bind(this),
      batchTerminalData: this.batchTerminalData.bind(this),
      broadcastSessionStateDebounced: this.broadcastSessionStateDebounced.bind(this),
      batchTaskUpdate: this.batchTaskUpdate.bind(this),
      getSseClientCount: () => this.sse.remoteClientCount,
      // RespawnPort
      respawnControllers: this.respawnControllers,
      respawnTimers: this.respawnTimers,
      setupRespawnListeners: this.setupRespawnListeners.bind(this),
      setupTimedRespawn: this.setupTimedRespawn.bind(this),
      restoreRespawnController: this.restoreRespawnController.bind(this),
      saveRespawnConfig: this.saveRespawnConfig.bind(this),
      // ConfigPort
      store: this.store,
      // A getter, not a snapshot: this context is built in setupRoutes(), BEFORE
      // listen() resolves an ephemeral `port: 0`, and the tunnel start reads it later.
      get port() {
        return self.port;
      },
      https: this.https,
      testMode: this.testMode,
      serverStartTime: this.serverStartTime,
      getGlobalNiceConfig: this.getGlobalNiceConfig.bind(this),
      getModelConfig: this.getModelConfig.bind(this),
      getClaudeModeConfig: this.getClaudeModeConfig.bind(this),
      getTerminalHistoryConfig: this.getTerminalHistoryConfig.bind(this),
      getAgentSkillEnabled: this.getAgentSkillEnabled.bind(this),
      getWorkspaceHooksEnabled: this.getWorkspaceHooksEnabled.bind(this),
      getDefaultClaudeMdPath: this.getDefaultClaudeMdPath.bind(this),
      getLightState: this.getLightState.bind(this),
      getLightSessionsState: this.getLightSessionsState.bind(this),
      startTranscriptWatcher: this.startTranscriptWatcher.bind(this),
      stopTranscriptWatcher: this.stopTranscriptWatcher.bind(this),
      getTranscriptPath: (sessionId: string) => this.transcriptWatchers.get(sessionId)?.getPath() ?? null,
      getReadMyMindModel: this.getReadMyMindModel.bind(this),
      // InfraPort
      mux: this.mux,
      runSummaryTrackers: this.runSummaryTrackers,
      activePlanOrchestrators: this.activePlanOrchestrators,
      scheduledRuns: this.scheduledRuns,
      teamWatcher: this.teamWatcher,
      tunnelManager: this.tunnelManager,
      pushStore: this.pushStore,
      startScheduledRun: this.startScheduledRun.bind(this),
      stopScheduledRun: this.stopScheduledRun.bind(this),
      // AuthPort
      authSessions: this.authSessions,
      qrAuthFailures: this.qrAuthFailures,
      // OrchestratorPort — use getter so routes always see current value (not a null snapshot)
      get orchestratorLoop() {
        return self._orchestratorLoop;
      },
      initOrchestratorLoop: () => this.initOrchestratorLoop(),
    };
  }

  /**
   * Current Host/Origin allowlist policy. Read per request so a tunnel started at
   * runtime (PUT /api/settings) is reflected without a restart.
   */
  private getHostPolicy(): HostPolicy {
    return buildHostPolicy(this.host, this.tunnelManager.getUrl());
  }

  /**
   * A new backend under the same session remembers nothing else: brief it again in each live room it is in, so it hears
   * who it is and where its memory lives (the briefing carries the journal recall). Returns how many briefs were queued.
   */
  private rebriefAfterBackendChange(sessionId: string): number {
    let briefed = 0;
    for (const room of this.chatroomService.rooms())
      if (!room.archivedAt && room.members.some((m) => m.sessionId === sessionId)) briefed += this.chatroomService.rebrief(room.id, sessionId);
    return briefed;
  }

  private async setupRoutes(): Promise<void> {
    // multipart/form-data: parser is provided by @fastify/multipart (registered
    // below). Its parser is a no-op marker that leaves the body on req.raw, so
    // a route may read the raw stream directly as well as use req.file() (e.g.
    // paste-image).

    // Enable gzip/brotli compression for all responses.
    // Massive win: 793KB uncompressed → ~120KB compressed for static assets.
    // Threshold 1024 = don't compress tiny responses (headers > savings).
    await this.app.register(fastifyCompress, {
      threshold: 1024,
    });

    // Cookie plugin (needed for auth session tokens)
    await this.app.register(fastifyCookie);

    // Egress: when mounted under a reverse-proxy sub-path, any root-absolute
    // `Location` we emit (redirects in system/webview/file routes, `/`, `/api/...`)
    // must carry the prefix or the browser resolves it against the origin root and
    // escapes the mount. One hook covers every current and future redirect, mirroring
    // the ingress strip in `rewriteUrl`. No-op when mounted at root (basePath === '').
    if (this.basePath) {
      this.app.addHook('onSend', (_req, reply, payload, done) => {
        const loc = reply.getHeader('location');
        if (typeof loc === 'string') {
          reply.header('location', joinBasePath(this.basePath, loc));
        }
        done(null, payload);
      });
    }

    installResponseEnvelope(this.app, this.basePath);

    // Requests a client left before their answer was written (client-churn.ts), for the owner's stats.
    countAbandonedRequests(this.app, this.clientChurn);

    // Anti-DNS-rebinding Host allowlist + cross-site (CSRF) Origin guard. Registered
    // before auth so forged cross-site / rebound requests are rejected up front, even
    // on the default no-password install. See docs/reports/security-review-2026-06-09.md.
    registerHostGuard(this.app, () => this.getHostPolicy(), this.basePath);

    // Auth middleware (Basic Auth + session cookies + rate limiting)
    const ownerAuth = new OfficeAuthService({
      store: new OwnerAuthStore(dataPath('owner-auth.json')),
      auditFile: dataPath('owner-auth-audit.jsonl'),
    }, () => ({ name: this.companyService?.settings().ownerName, avatar: this.companyService?.settings().ownerAvatar }));
    // While office-people.json cannot be read only the owner signs in, sign-in stays enforced, and it is read again.
    void this.holdStore(new StoreHold('office-people.json', "sign-in of the office's other people", () => ownerAuth.reloadPeople()));
    // A machine credential is verified before the human transport layer. An
    // unavailable/mixed boxed backend refuses startup rather than falling back.
    const dockerRuntime = openDockerEmployeeRuntime(dataPath('docker-runtime'));
    this.dockerEmployeeRuntime = dockerRuntime;
    if (dockerRuntime) {
      registerDockerWorkerIdentity(this.app, dockerRuntime.authentication, this.basePath, {requireMachineProof:true});
      this.app.addHook('onClose', async () => { dockerRuntime.close(); });
    }
    const authState = registerAuthMiddleware(this.app, this.https, this.basePath, ownerAuth, this.allowUnauthenticatedNetwork);
    if (authState) {
      this.authSessions = authState.authSessions;
      this.authFailures = authState.authFailures;
      this.qrAuthFailures = authState.qrAuthFailures;
      this.hookSecretFailures = authState.hookSecretFailures;
      this.userFailures = authState.userFailures;
    }

    // Owner sign-in (password, two-step, remembered devices) and the owner/agent route policy.
    // Inactive until the host bootstraps an account (`reverie owner bootstrap`); then `log` or
    // `enforce` per the account's policy. Runs after the Basic-auth layer above.
    const canonicalCompanyFile = dataPath('company.json');
    const goalBoundary = createGoalServerAssembly(
      ownerAuth, canonicalCompanyFile,
      this.goalPorts ?? dockerRuntime?.goalProvisioning(canonicalCompanyFile),
      dockerRuntime ? 'boxed' : 'broker'
    );
    goalBoundary.register(this.app);
    registerOwnerPolicy(this.app, {
      goalRequest: goalBoundary.authorizeRequest,
      service: ownerAuth,
      // Only the session map is read (to resolve an agent's parent-session header).
      ctx: { sessions: this.sessions } as unknown as OwnerPolicySessions,
      relations: relations({
        recordedParent: (id) => this.sessions.get(id)?.parentSessionId ?? this.store.getSession(id)?.parentSessionId,
        known: (id) => this.sessions.has(id) || !!this.store.getSession(id),
        rooms: () => this.chatroomService?.rooms() ?? [],
        // The runtime watcher's record lives next to the console's data dir (read-only).
        predecessor: runtimeLineage(
          process.env.REVERIE_RUNTIME_STATE || join(dirname(getDataDir()), 'controller-state.json')
        ),
        employeeOf: (sessionId) => this.companyService?.employeeRefs().find((e) => e.sessionId === sessionId)?.id,
        keepers: () => ownerAuth.keepers(),
        admins: () => ownerAuth.admins(),
      }),
      isCapabilityRequest: (req) => isCapabilityRequest(req, this.basePath) || isEmployeeRecoveryTransport(req, this.basePath) || isMuxMetadataTransport(req, this.basePath),
      basePath: this.basePath,
    });
    registerOwnerRoutes(this.app, ownerAuth, this.https);
    registerInputIdentityRoutes(this.app, ownerAuth, authState.authSessions !== null);
    registerResourceHistoryRoutes(this.app, req => callerOf(req, { service: ownerAuth, ctx }).kind === 'owner');
    // Marks user chat posts a signed-in owner made (whatever the policy); see owner-auth/marks.ts.
    const verifiedOwner = ownerVerifier({
      service: ownerAuth,
      ctx: { sessions: this.sessions } as unknown as OwnerPolicySessions,
    });
    // Who is told why a store is held (its file, the error and the retry times): the owner, or an admin in multi-user
    // mode. Everyone else, a guest or a pairing peer included, learns only which feature is held.
    const heldDetail = (req: FastifyRequest) =>
      verifiedOwner(req) || (isMultiUserMode() && req.authUser?.role === 'admin');

    // WebSocket support (terminal I/O — low-latency bidirectional channel)
    await this.app.register(fastifyWebsocket);
    const ownerTerminal = createOwnerTerminalRuntime(verifiedOwner, ownerAuth);
    registerOwnerTerminalRoutes(this.app, verifiedOwner, (request, employeeId) =>
      this.companyService?.employeeRefs(ownerFor(request)).some(employee => employee.id === employeeId) === true,
    ownerAuth, ownerTerminal);

    // Multipart parsing (used by paste-image). Replaces a hand-rolled
    // boundary scanner that had several edge-case bugs: literal boundary
    // anywhere in body was a match, LF-only clients silently corrupted the
    // last byte (hard-coded \r\n offsets), and there was no part-count cap.
    await this.app.register(fastifyMultipart, {
      limits: {
        fileSize: MAX_PASTE_IMAGE_BYTES, // per file (default 50MB) — large phone photos / screenshots
        files: 1, // paste-image sends one file per request (clients batch up to 20 requests)
        fields: 4, // small headroom for accompanying form fields
      },
    });

    // Security headers + CORS
    registerSecurityHeaders(this.app, this.https, this.basePath);
    this.app.get('/', async (req, reply) => {
      // A web-tab frame that reloaded on its dashboard's landing page. The proxy's
      // runtime shim maps `/webview/<cap>/` to exactly `/`, so that reload asks for
      // Reverie's own root as an iframe navigation, and it used to get the app
      // shell rendered inside the web tab. Only the credential-free form is taken
      // (nothing in Reverie frames its root; the sandboxed frame has no cookie and
      // no Authorization); under a password the auth hook has answered it already.
      if (isLostWebviewRootFrame(req)) return sendLostWebviewFramePage(reply);
      return reply
        .header('Cache-Control', 'no-cache')
        .type('text/html; charset=utf-8')
        .send(await this.renderIndexHtml());
    });
    this.app.get('/index.html', async (_req, reply) => {
      return reply
        .header('Cache-Control', 'no-cache')
        .type('text/html; charset=utf-8')
        .send(await this.renderIndexHtml());
    });
    // Detached single-session window (undock). Serves the same SPA shell but
    // flags the client into "solo mode" for one session. Auth applies normally
    // (the popup carries the dashboard's cookie on navigation). We serve 200
    // even for an unknown id — the client renders a friendly "session
    // unavailable" state, which also covers a session that ends while its
    // detached window is still open. Registered before the static plugin so the
    // explicit route wins over the '/' static prefix.
    this.app.get('/session/:id', async (req, reply) => {
      const { id } = req.params as { id: string };
      return reply
        .header('Cache-Control', 'no-cache')
        .type('text/html; charset=utf-8')
        .send(await this.renderIndexHtml(id));
    });
    // Installed app metadata must revalidate rather than inherit immutable asset caching.
    this.app.get('/manifest.json', async (_req, reply) => {
      return reply
        .header('Cache-Control', 'no-cache')
        .type('application/manifest+json')
        .sendFile('manifest.json', join(__dirname, 'public'));
    });

    // Service worker must never be cached — browsers check for SW updates on navigation
    this.app.get('/sw.js', async (_req, reply) => {
      return reply
        .header('Cache-Control', 'no-cache, no-store')
        .header('Service-Worker-Allowed', '/')
        .type('application/javascript')
        .sendFile('sw.js', join(__dirname, 'public'));
    });

    // Serve static files — content-hashed assets (e.g. app.a3f8c2e1.js) are immutable, cache aggressively.
    // HTML must revalidate every time so browsers pick up new hashed filenames after deploys, and every
    // HTML page has its own route that says so (/, /index.html, /session/:id). ⚠️ A new static .html
    // needs such a route too: this plugin would hand it a year of `immutable`.
    // cacheControl disabled so setHeaders owns Cache-Control for plain static assets.
    // preCompressed: serve pre-built .br/.gz files (from build step) to avoid per-request CPU compression
    await this.app.register(fastifyStatic, {
      root: join(__dirname, 'public'),
      prefix: '/',
      cacheControl: false,
      preCompressed: true,
      // ⚠️ @fastify/static v10 changed this callback's first argument from a Node
      // `ServerResponse` to a `FastifyReply`, so it is `reply.header()` here and
      // NOT `res.setHeader()`. A v9-style body throws TypeError on every static
      // request, which is every page load. See the v10.0.0 release notes.
      setHeaders: (reply) => {
        // ⚠️ That same change ALSO flipped precedence, and silently. Under v9 this
        // callback wrote to the raw response and Fastify's staged reply headers then
        // overwrote it, so a route that set its own Cache-Control before .sendFile()
        // won. Under v10 the callback writes to the reply itself and now wins instead,
        // which handed `/sw.js` a year of `immutable` in place of the `no-cache,
        // no-store` its route asks for — a service worker that can never update.
        // So: a route that already decided keeps its answer.
        if (reply.getHeader('Cache-Control') !== undefined) return;
        reply.header('Cache-Control', 'public, max-age=31536000, immutable');
      },
    });

    const subscriptionBinding = (req: FastifyRequest): import('./sse-stream-manager.js').SseSubscriptionBinding => {
      const identity = req.authUser;
      if (req.headers['x-reverie-parent-session'] !== undefined || req.headers[SERVICE_HEADER] !== undefined)
        return { kind: 'unverified', identity };
      const record = browserAuthSession(req);
      const basicFingerprint = verifiedBasicAuthentication(req);
      if (basicFingerprint) return { kind: 'basic', credentialFingerprint: basicFingerprint, identity };
      if (isMultiUserMode())
        return record && identity ? { kind: 'browser', record, identity } : { kind: 'unverified', identity };
      const token = req.cookies?.[OWNER_COOKIE];
      if (token && verifiedOwner(req) && ownerAuth.session(token))
        return { kind: 'owner', cookieDigest: createHash('sha256').update(token).digest('hex'), identity };
      if (record) return { kind: 'browser', record, identity };
      const publicScope = acknowledgedPublicTransport(req);
      return publicScope ? { kind: 'public', scope: publicScope } : { kind: 'unverified', identity };
    };

    // SSE endpoint for real-time updates
    this.app.get('/api/events', (req, reply) => {
      const readAdmission = ownerEventReadAdmission(req);
      if (!readAdmission || !readAdmission.current()) {
        reply.code(401).send(createErrorResponse(ApiErrorCode.UNAUTHORIZED, 'Current owner policy refuses this event stream'));
        return;
      }
      // Enforce SSE client limit to prevent memory exhaustion from too many connections
      if (this.sse.clientCount >= MAX_SSE_CLIENTS) {
        reply.code(503).send('Too many SSE connections');
        return;
      }

      // Parse optional session subscription filter from query parameter.
      // /api/events?sessions=id1,id2 — client only receives session:terminal
      //   events for those sessions (other events broadcast to all clients).
      // /api/events?clientId=<uuid> — enables live filter updates via
      //   POST /api/events/subscribe without reconnecting.
      const query = req.query as { sessions?: string; clientId?: string; streamNonce?: string };
      if (
        query.streamNonce !== undefined &&
        (typeof query.streamNonce !== 'string' || !SSE_CLIENT_ID_RE.test(query.streamNonce))
      ) {
        reply.code(400).send(createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Invalid stream nonce'));
        return;
      }
      let sessionFilter: Set<string> | null = null;
      if (query.sessions) {
        const ids = query.sessions
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean);
        if (ids.length > 0) {
          sessionFilter = new Set(ids);
        }
      }
      const clientId =
        typeof query.clientId === 'string' && SSE_CLIENT_ID_RE.test(query.clientId) ? query.clientId : undefined;

      // Carry over the headers the security hook already set on this reply.
      //
      // writeHead goes straight to the Node response and bypasses Fastify's header
      // store, so everything the onRequest hook granted is silently dropped —
      // including the Access-Control-Allow-Origin it emits for localhost origins.
      // The result is an internal contradiction: a localhost page may call every
      // /api endpoint cross-origin, but its EventSource fails CORS. The security
      // headers (nosniff, frame-options, CSP) were lost the same way.
      //
      // The other raw-writeHead routes live in file-routes.ts and share a helper;
      // this one keeps its own copy so the server does not import from a route
      // module it registers.
      const inherited: Record<string, number | string | string[]> = {};
      for (const [name, value] of Object.entries(reply.getHeaders())) {
        if (value !== undefined) inherited[name] = value;
      }
      reply.raw.writeHead(200, {
        ...inherited,
        'Content-Type': 'text/event-stream',
        'Cache-Control': 'no-cache',
        Connection: 'keep-alive',
        'X-Accel-Buffering': 'no', // Disable nginx buffering
      });

      // Track tunnel clients — cloudflared proxies locally so req.ip is always
      // 127.0.0.1; detect tunnel traffic via Cf-Connecting-Ip header instead.
      const isRemote = !!req.headers['cf-connecting-ip'];
      this.sse.addBoundClient(reply, sessionFilter, isRemote, clientId, subscriptionBinding(req), query.streamNonce, readAdmission);
      this.clientChurn.streamOpened(clientId ?? `peer:${churnPeer(req)}`, churnPeer(req));

      // Send initial state
      // Use light state for SSE init to avoid sending 2MB+ terminal buffers
      // Buffers are fetched on-demand when switching tabs
      this.sse.sendSSE(reply, SseEvent.Init, this.getLightState(req.authUser));
      // Flush Cloudflare tunnel buffer with padding — ensures the init event
      // (and any immediately following events) are delivered without proxy delay.
      this.sse.sendPadding(reply);

      req.raw.on('close', () => {
        this.sse.removeClient(reply);
      });
    });

    // Live subscription update — change a connected client's session filter
    // without forcing an SSE reconnect. Body: { clientId, sessions: string[] | null }
    // Empty/null sessions array = remove filter (receive all session:terminal events).
    this.app.post('/api/events/subscribe', async (req, reply) => {
      const body = (req.body || {}) as { clientId?: string; sessions?: string[] | null; streamNonce?: string };
      if (
        body.streamNonce !== undefined &&
        (typeof body.streamNonce !== 'string' || !SSE_CLIENT_ID_RE.test(body.streamNonce))
      ) {
        reply.code(400).send(createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Invalid stream nonce'));
        return;
      }
      if (typeof body.clientId !== 'string' || !SSE_CLIENT_ID_RE.test(body.clientId)) {
        reply.code(400).send(createErrorResponse(ApiErrorCode.INVALID_INPUT, 'clientId required'));
        return;
      }
      const sessions = Array.isArray(body.sessions)
        ? body.sessions.filter((s) => typeof s === 'string' && s.length > 0 && s.length <= 128).slice(0, 64)
        : null;
      const original = subscriptionBinding(req);
      if ((original.kind === 'basic' || original.kind === 'browser') && !(await recheckTransportAuthentication(req))) {
        reply.code(404).send();
        return;
      }
      const updated = this.sse.updateClientFilter(body.clientId, sessions, subscriptionBinding(req), body.streamNonce);
      reply.code(updated ? 204 : 404).send();
    });

    // Global error handler for structured errors thrown by findSessionOrFail /
    // parseBody. Shared with the route test harness so test behavior matches prod.
    installRouteErrorHandler(this.app);

    // Stable-contract 404 for unknown /api routes — without this, Fastify's
    // default not-found payload {message,error,statusCode} would be wrapped by
    // the envelope hook into a contradictory HTTP 404 {success:true,...}.
    this.app.setNotFoundHandler(async (req, reply) => {
      const notFound = `Route ${req.method}:${req.url} not found`;
      // A web-tab dashboard asking for a root-absolute asset (`fetch('/api/data')`,
      // `import('/chunk.js')`, `url(/img.png)` inside a stylesheet) lands here,
      // because `<base href>` cannot rewrite a URL built at runtime. Its Referer says
      // which dashboard to relay to. Deliberately placed on the 404 path so every
      // real Reverie route still wins.
      //
      // Tried BEFORE the API-shaped 404, because a dashboard's own assets commonly
      // live under its `/api/...` namespace and were the one class this could never
      // rescue. Reaching this handler at all already proves no Reverie route matched,
      // and the relay declines unless the Referer carries a live capability, so
      // genuinely unknown `/api` paths still get the envelope below.
      if (await tryWebviewRefererFallback(req, reply, this.basePath)) return reply;
      // An authenticated web-tab frame (Basic auth, or trusted mode with a cookie)
      // that navigated itself off its proxy prefix: the runtime shim masks the
      // prefix so the page's router sees its own path, and a reload of that page
      // lands here. The unauthenticated form is answered in the auth middleware.
      if (!req.url.startsWith('/api') && isLostWebviewFrameNavigation(req)) return sendLostWebviewFramePage(reply);
      if (req.url.startsWith('/api')) {
        return reply.code(404).send(createErrorResponse(ApiErrorCode.NOT_FOUND, notFound));
      }
      return reply.code(404).send({ message: notFound, error: 'Not Found', statusCode: 404 });
    });

    // Crash diagnostics beacon — frontend POSTs breadcrumbs, GET to read them.
    // text/plain is used ONLY by this beacon (navigator.sendBeacon sends text/plain).
    // Keep the body as a RAW STRING and parse it inside the handler — a global
    // text/plain -> JSON parser would let a cross-site "simple request" (no CORS
    // preflight) submit JSON to any route. See security review C2.
    // Keyed by the client's per-page-load id so (a) a page reload (fresh id)
    // ARCHIVES the previous page's breadcrumbs instead of overwriting them —
    // iOS PWA reloads used to wipe the trace of the very bug being chased —
    // and (b) concurrent clients (desktop + phone) don't clobber each other.
    // Same id replaces in place (each beacon carries the full ring buffer).
    const MAX_CRASH_PAGES = 10;
    const _crashPages = new Map<string, { at: number; data: string }>();
    this.app.addContentTypeParser('text/plain;charset=UTF-8', { parseAs: 'string' }, (_req, body, done) => {
      done(null, body);
    });
    this.app.addContentTypeParser('text/plain', { parseAs: 'string' }, (_req, body, done) => {
      done(null, body);
    });
    this.app.post('/api/crash-diag', (req, reply) => {
      const raw = typeof req.body === 'string' ? req.body : '';
      let data = raw;
      let pageId = 'legacy';
      try {
        const parsed = JSON.parse(raw) as { data?: unknown; id?: unknown };
        if (parsed && typeof parsed.data === 'string') data = parsed.data;
        if (parsed && typeof parsed.id === 'string' && parsed.id) pageId = parsed.id.slice(0, 64);
      } catch {
        /* not JSON — treat the raw beacon text as the breadcrumbs */
      }
      _crashPages.delete(pageId); // re-insert = move to MRU end
      _crashPages.set(pageId, { at: Date.now(), data: String(data || '') });
      if (_crashPages.size > MAX_CRASH_PAGES) {
        const oldest = _crashPages.keys().next().value;
        if (oldest !== undefined) _crashPages.delete(oldest);
      }
      reply.code(204).send();
    });
    this.app.get('/api/crash-diag', (_req, reply) => {
      const pages = [..._crashPages.entries()].map(([id, p]) => ({ id, at: p.at, data: p.data }));
      const breadcrumbs = pages
        .map((p) => `═══ page ${p.id} (last beacon ${new Date(p.at).toISOString()}) ═══\n${p.data}`)
        .join('\n\n');
      reply.code(200).send({ breadcrumbs, pages, timestamp: Date.now() });
    });

    // Register all route modules
    const ctx = this.createRouteContext();
    registerPushRoutes(this.app, ctx, verifiedOwner);
    registerTeamRoutes(this.app, ctx);
    registerTeammatePaneRoutes(this.app, ctx);
    registerMuxRoutes(this.app, ctx);
    registerFileRoutes(this.app, ctx);
    registerHtmlViewRoutes(this.app, ctx);
    registerStatusPageRoutes(this.app);
    registerScheduledRoutes(this.app, ctx, verifiedOwner);
    registerHookEventRoutes(this.app, ctx);
    registerApprovalRoutes(this.app, ctx);
    registerRebootRestoreRoutes(this.app, ctx, id => this.companyService.allowsPersonalSessionRestore(id));
    registerReadMyMindRoutes(this.app, ctx);
    registerGitStatusRoutes(this.app, ctx);
    // The room and company services are created later in start-up; the report reads them per request.
    registerAgentProfileRoutes(
      this.app,
      ctx,
      {
        ...profileEnvSources(),
        employees: () => this.companyService?.view(undefined).employees ?? [],
        rooms: () => this.chatroomService?.rooms() ?? [],
      },
      verifiedOwner
    );
    registerStatusTelemetryRoutes(this.app, ctx, this.planCosts);
    registerSubscriptionProfileRoutes(
      this.app,
      this.subscriptionUsageReader,
      async (profileId) => {
        const running = (await this.planService.rows()).accounts
          .filter((row) => row.profileId === profileId)
          .flatMap((row) => row.sessions.map((s) => s.name));
        // A sleeping employee retains its configured plan, even without a live process.
        const assigned = (this.companyService?.employeeRefs() ?? [])
          .filter((employee) => this.store.getSession(employee.sessionId)?.subscriptionProfile?.id === profileId)
          .map((employee) => employee.name);
        return [...new Set([...running, ...assigned])];
      },
      verifiedOwner,
      (req) =>
        !isMultiUserMode() &&
        ['plan-usage', 'routines'].some((name) => serviceVerifier({ service: ownerAuth, ctx }, name)(req)),
      this.rustRouteChannel(SUBSCRIPTION_PROFILES)
    );
    registerSystemRoutes(this.app, ctx, verifiedOwner, this.rustRouteChannel(SETTINGS), () => this.clientChurn.snapshot(), () =>
      modelContainerDown(this.modelContainer?.view())
    );
    registerOfficeUpdateRoutes(this.app);
    registerJobRoutes(this.app);
    registerLaptopPowerRoutes(this.app, {
      verifiedOwner,
      stopIntent: async () => {
        for (const employee of this.companyService?.registeredEmployees() ?? []) {
          await this.companyService!.setDesiredRunning(employee.sessionId, false);
        }
      },
    });
    const employees = () => this.companyService?.registeredEmployees() ?? [];
    registerCaseRoutes(this.app, ctx, { employees });
    // The registry's lifetime is the server's: it drops per-session wake state on every
    // cleanup path and resolves in-flight wakes on shutdown.
    // Company spawn hooks are registered after the shared room service is initialized.
    registerRespawnRoutes(this.app, ctx);
    registerRalphRoutes(this.app, ctx);
    registerPlanRoutes(this.app, ctx);
    registerClipboardRoutes(this.app, ctx);
    registerHandbookRoutes(this.app);
    registerBoardPageRoutes(this.app);
    registerPlansPageRoutes(this.app);
    registerSearchRoutes(this.app, ctx);
    registerMeRoutes(this.app, ctx);
    registerAdminRoutes(this.app, ctx, { employees });
    registerOrchestratorRoutes(this.app, ctx);
    registerWebviewRoutes(this.app, ctx, this.basePath);
    registerTabLayoutRoutes(this.app, ctx);
    registerMcpSyncRoutes(this.app);
    registerDoctorRoutes(this.app);
    this.localModel = officeLocalModel(
      {
        employees: () => this.companyService?.registeredEmployees() ?? [],
        sessions: () => this.sessions.values(),
        saved: (id) => this.store.getSession(id),
      },
      process.env,
      this.modelContainer
    );
    registerCustomModelRoutes(this.app, { localModel: () => this.localModel });
    registerCliRegistryRoutes(this.app, verifiedOwner);

    // Cron: build the service from the same context, recompute
    // due times for any persisted jobs, then expose it to its routes.
    this.cronService = new CronService(ctx);
    this.cronService.init();
    this.cronService.setAuthorQuota(new AuthorQuotaFile(dataPath('routines-author-quota.json')));
    // Only what CronPort declares: a spread of ctx would copy `port` by value (the
    // pre-listen 0 of an ephemeral bind) into an object nothing keeps in sync.
    this.cronPort = { cron: this.cronService };
    registerCronRoutes(this.app, this.cronPort, verifiedOwner);

    // Chatrooms: the user, an appointed coordinator session and worker sessions
    // in one room; messages reach member panes as single-line prompts.
    const chatroomFiles = new ChatFileStore(getDataDir());
    await chatroomFiles.initializeShared();
    let boardIssuesCache: { rev: number; issues: Issue[] } | undefined;
    // The projected cards per owner, rebuilt only when the Board or an employee name changes: a room view asks once per member.
    const boardViewCache = new Map<string, { rev: number; names: string; cards: ReturnType<NonNullable<ChatroomServiceDeps['boardIssues']>> }>();
    // The employee journal: opened on first use, in its own file beside the chat database. Briefs read its highlights.
    let employeeJournal: EmployeeJournalStore | undefined;
    this.app.addHook('onClose', async () => employeeJournal?.close());
    const openJournal = () => (employeeJournal ??= EmployeeJournalStore.open(dataPath('employee-journal.db')));
    // A brief without a recall is still a brief: an unreadable journal never blocks delivery, and says so instead of reading as empty.
    const journalHighlights = (employee: { id: string; owner?: string }): EmployeeMemoryRecall => {
      try { return openJournal().highlights(employee.owner ?? '', employee.id); } catch { return 'unreadable'; }
    };
    this.chatroomService = new ChatroomService({
      wakeReferences: true,
      file: dataPath('chatrooms.json'),
      employeeOf: (sessionId) => {
        return this.companyService?.employeeForSession(sessionId, this.sessions.get(sessionId)?.owner)?.id;
      },
      pronounsOf: (sessionId) => {
        return this.companyService?.employeeForSession(sessionId, this.sessions.get(sessionId)?.owner)?.pronouns;
      },
      restContextOf: (sessionId) => {
        const employee = this.companyService?.registeredEmployees().find((e) => e.sessionId === sessionId);
        return employee
          ? employeeBriefContext(employee, this.companyService.settings(employee.owner).coreBeliefs, journalHighlights(employee)) + `\nHuman-facing chat, deadline and reset times use ${displayTimeZone(this.companyService.settings(employee.owner).timeZone)}. Include the zone abbreviation; machine timestamps keep explicit offsets.`
          : undefined;
      },
      // Rooms and messages live in SQLite; chatrooms.json is imported once, when chat.db does not exist yet.
      database: dataPath('chat.db'),
      deferDeliveryRecovery: true,
      files: chatroomFiles,
      getSession: (id) => this.sessions.get(id),
      restoring: (id) => this.dockerEmployeeRuntime?.viewRestoringSession(id) === true,
      // A seat that stalls while the plan fallback is moving its employee off a plan at its limit says so.
      officeHandles: (id) => {
        const employee = this.companyService?.registeredEmployees().find((e) => e.sessionId === id);
        return employee
          ? fallbackHandles(this.planFallback?.reports(employee.owner).find((r) => r.employeeId === employee.id))
          : undefined;
      },
      providerHealth: (id, owner) => {
        const employee = this.companyService?.employeeForSession(id, owner);
        return employee ? this.workerProviderHealth?.read(employee, { owner }) : undefined;
      },
      workerViewers: !!process.env.REVERIE_WORKER_SOCKET,
      broadcast: (event, data) => this.broadcast(event, data),
      // An agent's `@Owner` counts as a mention of the owner: the name is the one set in the company settings.
      ownerNames: (owner) => [this.companyService?.settings(owner).ownerName ?? ''],
      // Dropped messages are archived in ISO-week files, weeks in the company zone.
      timeZone: (owner) => this.companyService?.settings(owner).timeZone,
      // An agent's digest lists its own Board cards and the cards they name, and room views show each member's 'doing'
      // cards (the Board store is created below, after chat).
      boardIssues: (owner) => {
        const names = new Map((this.companyService?.employeeRefs(owner) ?? []).map((e) => [e.id, e.name]));
        // One copy of the Board per revision, not one per room view.
        const store = this.boardStore;
        if (store && boardIssuesCache?.rev !== store.rev) boardIssuesCache = { rev: store.rev, issues: store.snapshot().issues };
        const key = owner ?? '', rev = boardIssuesCache?.rev ?? -1, signature = JSON.stringify([...names]);
        const cached = boardViewCache.get(key);
        if (cached && cached.rev === rev && cached.names === signature) return cached.cards;
        const cards = Object.freeze((boardIssuesCache?.issues ?? []).map((issue) => Object.freeze({
          id: issue.id, title: issue.title, status: issue.status, owner: issue.owner, reason: issue.reason,
          ownerName: issue.owner ? names.get(issue.owner) : undefined, updatedAt: issue.updatedAt, end: issue.end,
        })));
        boardViewCache.set(key, { rev, names: signature, cards });
        return cards;
      },
      // Chat refused to start or went read-only: a push to the owner's devices (5 s cap: a refusal exits next).
      alert: (text) => sendOwnerAlert(this.pushStore, text, { multiUser: isMultiUserMode(), timeoutMs: 5000 }),
      // A session retired by a plan switch leaves every tab list (its row carries `retired`); a restore brings it back.
      retiredChanged: (ids) => {
        this.cachedSessionsList = null;
        this.cachedLightState = null;
        for (const id of ids) {
          const session = this.sessions.get(id);
          if (session) this.broadcast(SseEvent.SessionUpdated, { session: this.getSessionStateWithRespawn(session) });
        }
      },
      // A bot's posts show its current picture (the registry is created further down).
      botOf: (botId) => this.chatBots?.get(botId),
    });
    await this.chatroomService.init();
    this.chatroomService.onMessage((room, message) => {
      void sendChatPush(this.pushStore, room, message, isMultiUserMode()).catch(() => undefined);
    });
    // Nightly chat.db backup at 03:30 company time (one catch-up at start when the newest is over a day
    // old), with retention of the copies made since it was first seen. The result goes to #reverie; a failure is
    // delivered to its members.
    this.chatBackup = new ChatBackupScheduler({
      database: dataPath('chat.db'),
      dir: dataPath('chat-backups'),
      pruneOlder: () => this.companyService?.settings(undefined).chatBackupPruneOlder === true,
      timeZone: () => this.companyService?.settings(undefined).timeZone,
      notify: (text, failed) => {
        if (failed)
          void sendOwnerAlert(this.pushStore, 'Nightly chat backup failed. Details in #reverie and the console log.', {
            multiUser: isMultiUserMode(),
          });
        const room = this.chatroomService
          .rooms()
          .find((r) => r.kind !== 'dm' && r.name.trim().toLowerCase() === 'reverie');
        if (!room) {
          console.error(`[chat-backup] no #reverie room to post to: ${text}`);
          return;
        }
        this.chatroomService.post(room.id, { kind: 'system', name: 'chat backup' }, text, 'all', { deliver: failed });
      },
    });
    this.chatBackup.start();
    const companyStore = new CompanyStore(canonicalCompanyFile);
    await companyStore.init();
    registerCommandFailureRoutes(this.app, {
      verifiedOwner,
      employees: () => {
        const snapshot = companyStore.snapshot();
        return [...snapshot.employees, ...snapshot.retired].map(({ id, owner }) => ({ id, owner }));
      },
    });
    registerHealthMetadataProviderRoutes(this.app, {
      authorized: (req, id) =>
        verifiedOwner(req) && !!this.sessions.get(id) && this.sessions.get(id)!.owner === ownerFor(req),
      provider: new ServerHealthMetadataProvider({
        authority: goalBoundary.metadataReader,
        canonical: () => companyStore.healthMetadataSnapshot(),
        session: (id) => this.sessions.get(id),
      }),
    });
    const research = new DurableCompanyResearchBackend({
      file: dataPath('company-research.json'),
      workspaceRoot:
        envValue(process.env, 'RESEARCH_ROOT') ||
        join(homedir(), 'scratch', 'reverie', 'research', resolveTmuxSocketName()),
      runtime: companySessionRuntime(ctx),
    });
    await this.holdStore(new StoreHold('company-research.json', 'company research', () => research.init()));
    // ONE service config load: its purpose registry goes to the canonical issuance facade AND to service authentication.
    const serviceConfig =
      this.serviceAuthConfig === undefined ? undefined : loadServiceAuthConfig(this.serviceAuthConfig);
    this.companyService = new CompanyService(companyStore, {
      goalAuthentication: goalBoundary.authentication,
      servicePurposes: serviceConfig?.purposes,
      memoryScopes: serviceConfig?.memoryScopes,
      getSession: (id) => this.sessions.get(id),
      providerHealth: (employee) => this.workerProviderHealth?.read(employee),
      workerViewers: !!process.env.REVERIE_WORKER_SOCKET,
      runtimeRecipeOf: (id) => {
        const session = this.sessions.get(id);
        return session ? expertRuntimeRecipe(session) : undefined;
      },
      stopSession: async (id) => {
        const controller = this.respawnControllers.get(id);
        controller?.stop();
        controller?.removeAllListeners();
        this.respawnControllers.delete(id);
        const timer = this.respawnTimers.get(id);
        if (timer) clearTimeout(timer.timer);
        this.respawnTimers.delete(id);
        const pending = this.pendingRespawnStarts.get(id);
        if (pending) clearTimeout(pending);
        this.pendingRespawnStarts.delete(id);
        const session = this.sessions.get(id);
        await this.discardPartiallyBuiltSession(id);
        if (session) {
          this._persistSessionStateNow(session);
          const saved = this.store.getSession(id);
          if (saved) this.store.setSession(id, { ...saved, status: 'stopped', pid: null, respawnEnabled: false });
        }
      },
      keepsRecord: (id) => this.store.getSession(id)?.pinned === true,
      // Reads only `openCodeConfig.continueSession`: a hand-started session has none, so its employee gets no `threadId`
      // from here.
      threadOf: (id) => {
        const thread = this.store.getSession(id)?.openCodeConfig?.continueSession;
        return typeof thread === 'string' ? thread : undefined;
      },
      chatrooms: this.chatroomService,
      research,
      // An open office supervisor escalation grants its one agent these permissions for its one employee only.
      escalationGrant: (actor, target, permission) =>
        this.supervisorEscalations?.permits(actor, target, permission) === true,
      escalationScope: (actor) => this.supervisorEscalations?.grantScope(actor),
      escalationActed: (actor, target, permission) => this.supervisorEscalations?.noteAction(actor, target, permission),
      escalationPlanMove: (actor, target, toAccount) =>
        this.supervisorEscalations?.permitsPlanMove(actor, target, toAccount) === true,
      bindIdentity: (employee) => {
        const session = this.sessions.get(employee.sessionId);
        if (!session || session.owner !== employee.owner) return;
        session.name = employee.name;
        this.persistSessionState(session);
        this.broadcast(SseEvent.SessionUpdated, { session: this.getSessionStateWithRespawn(session) });
      },
      ownerProfileChanged: (owner) => {
        this.broadcast(SseEvent.ChatroomChanged, { owner: owner ?? '@single', roomId: '', action: 'profile' });
      },
      showSelfProfile: (sessionId, name) => {
        const session = this.sessions.get(sessionId);
        if (!session) return;
        if (name !== undefined) {
          session.name = name;
          this.mux.updateSessionName(sessionId, name);
        }
        this.persistSessionState(session);
        this.broadcast(SseEvent.SessionUpdated, { session: this.getSessionStateWithRespawn(session) });
      },
    });
    dockerRuntime?.attach(this.companyService, ctx);
    dockerRuntime?.registerRoutes(this.app, { verifiedOwner, owner: ownerFor });
    const providerHealthChanged = () => {
        this.cachedSessionsList = null;
        for (const session of this.sessions.values())
          this.broadcast(SseEvent.SessionUpdated, { session: this.getSessionStateWithRespawn(session) });
        for (const owner of new Set(this.companyService.registeredEmployees().map(e => e.owner)))
          this.broadcast(SseEvent.ChatroomChanged, { owner: owner ?? '@single', roomId: '', action: 'profile' });
    };
    this.workerProviderHealth = dockerRuntime ? dockerRuntime.providerHealthObserver(providerHealthChanged) : new WorkerProviderHealth({
      employees: () => this.companyService.registeredEmployees(),
      query: signal => laptopPower('provider-health', undefined, signal),
      changed: providerHealthChanged,
    });
    goalBoundary.attach(this.companyService, {
      getSession: (id) => this.sessions.get(id),
      restSessionMetadata: (id) => restSessionMetadataFromRegistry(this.sessions, id),
    }, this.chatroomService);
    registerGoalServiceRoutes(this.app, this.companyService.goals);
    // Service decisions reuse the Goal private bootstrap's projected custody and nonce store (owner-only mode suffices);
    // without that provisioning they stay unavailable. Grants and the setup page use the existing canonical facade.
    const provisioning =
      this.goalPorts && 'kind' in this.goalPorts && this.goalPorts.kind === 'canonical-goal-provisioning'
        ? this.goalPorts
        : undefined;
    const serviceAuthorization =
      serviceConfig && provisioning
        ? createServiceAuthorization(serviceConfig, {
            company: this.companyService,
            custody: goalBoundary.authentication,
            nonce: provisioning.nonce,
          })
        : undefined;
    registerServiceDecisionRoute(
      this.app,
      serviceAuthorization
        ? new ServiceDecisions({
            loaded: serviceAuthorization.loaded,
            auth: serviceAuthorization.auth,
            binding: serviceAuthorization.source.binding,
          })
        : undefined
    );
    const memoryScopePublisher = serviceAuthorization?.loaded.memoryScopes
      ? new MemoryScopePublisher(serviceAuthorization)
      : undefined;
    registerServiceGrantRoutes(this.app, serviceConfig ? this.companyService.goals : undefined);
    registerServiceGrantSetupPage(
      this.app,
      serviceConfig && { loaded: serviceConfig, company: this.companyService, owner: goalBoundary.authentication }
    );
    this.companyWake = new CompanyWake({
      company: () => companyStore.snapshot(),
      saved: (id) => this.store.getSession(id) ?? undefined,
      // A terminal attached by a wake (the supervisor's reconnect after a restore gave up) also resumes the chat that
      // waited for it, as the restore's own attach does.
      ...(dockerRuntime ? { dockerWake: async (employee: CompanyEmployee, allowed: () => boolean) => {
        const outcome = await dockerRuntime.attachExistingEmployee(employee, allowed);
        if (outcome === 'attached') void this.chatroomService.resumeDelivery(employee.sessionId).catch(() => undefined);
        return outcome;
      },
      // A laptop's terminal ends with the agent inside it, and the office still holds it as attached.
      terminalEnded: async (id: string) => (await this.sessions.get(id)?.terminalPaneEnded()) === true } : {}),
      ...(process.env.REVERIE_WORKER_SOCKET ? { nativeHealth: (id: string) => {
        const employee=this.companyService.registeredEmployees().find(e=>e.sessionId===id);
        return employee ? this.workerProviderHealth?.read(employee)?.state ?? 'unknown' as const : 'unknown' as const;
      }} : {}),
      live: (id) => {
        const session = this.sessions.get(id);
        return !!session && session.pid !== null && !session.paneExit && session.status !== 'stopped';
      },
      // A terminal that the office is still attaching after its start is the restore's to attach, not a wake's.
      closing: (id) =>
        !this.companyWakeReady || this.cleaningUp.has(id) || this.dockerEmployeeRuntime?.viewRestoringSession(id) === true,
      noteRunning: (id) => this.companyService.recordObservedRunning(id, () => !this.cleaningUp.has(id)),
      begin: (employeeId, sessionId) => this.companyService.prepareWake(employeeId, sessionId),
      claim: (employeeId, sessionId, now, automatic, stillCurrent) =>
        this.companyService.claimWake(employeeId, sessionId, now, automatic, stillCurrent),
      wake: async (entry, allowed) => {
        if (!allowed() || !rebootRestoreRegistry.beginSpending(entry.owner)) return false;
        const parked = rebootRestoreRegistry.take((owner) => owner === entry.owner, [entry.sessionId], entry.owner);
        const unspent = new Set(parked);
        try {
          if (!allowed()) return false;
          const existing = this.sessions.get(entry.sessionId);
          if (
            existing?.pid !== null &&
            existing?.pid !== undefined &&
            !existing.paneExit &&
            existing.status !== 'stopped' &&
            (!process.env.REVERIE_WORKER_SOCKET || !this.companyService.view(entry.owner).employees.some(e=>
              e.sessionId===entry.sessionId && e.providerHealth?.state==='dead'))
          )
            return false;
          if (existing) await this.discardPartiallyBuiltSession(entry.sessionId);
          if (!allowed()) return false;
          const result = await spendRebootRestore(this.createRouteContext(), [entry], unspent, allowed);
          return result.restored.some((s) => s.id === entry.sessionId);
        } finally {
          rebootRestoreRegistry.releaseFlight(entry.owner, [...unspent]);
          rebootRestoreRegistry.endSpending(entry.owner);
        }
      },
      kickoff: async (employee, allowed) => {
        const session = this.sessions.get(employee.sessionId);
        if (!session) return;
        const roster = companyStore
          .snapshot()
          .employees.filter((e) => e.owner === employee.owner)
          .map((e) => ({
            agentId: e.id,
            name: e.name,
            role: e.position,
            reportsTo: e.reportsTo ?? 'owner',
            desiredRunning: e.desiredRunning !== false,
            sleepEnabled: e.sleepEnabled,
            dreamEnabled: e.dreamEnabled,
            restPreferences: employeeRestContext(e),
          }));
        await deliverRecoveryPrompt(
          session,
          employeeMemoryContext(employee, journalHighlights(employee)) + ' ' +
          'Crash recovery: you are the owner-selected recovery expert. Continue with your existing memory and conversation. Wake all eligible desired-running experts in organization order; managers may delegate downward. Preserve deliberately stopped, paused and retired experts, skip already-live agents, and report failures. Stable agent IDs identify experts independently of their runtime sessions or models. With an explicit owner-granted recoverEmployees permission, call POST /api/company/employees/:id/wake through the authenticated console API; selection alone grants no permission. If permission is absent, ask the owner. Organization: ' +
            JSON.stringify(roster),
          () => allowed() && this.sessions.get(employee.sessionId) === session
        );
      },
    });
    // The hire's one-time permissions to save a new employee's session without launching it in the office: in the
    // laptop runtime the laptop's set-up launches the agent, in the employee's own laptop.
    const deferredLaunches = new DeferredLaunches();
    this.remoteWake = registerSessionRoutes(this.app, ctx, {
      verifiedOwner,
      company: this.companyService,
      deferredLaunches,
      resumeTakeover: {
        rooms: () => this.chatroomService.rooms(),
        audit: (entry) => this.chatroomService.auditEntry(entry),
      },
      // A replacement that fails after the old session was stopped leaves the employee without one: record it and tell the owner.
      onReplacementFailed: (info) => {
        void this.chatroomService.auditEntry({ event: 'replacement_failed', ...info }).catch(() => {});
        void sendOwnerAlert(
          this.pushStore,
          `Replacing ${info.employeeId ?? 'an employee'} failed after the old session was stopped; they have no running session. ${info.error}`,
          {
            multiUser: isMultiUserMode(),
            timeoutMs: 5000,
          }
        );
      },
    });
    const publicationVault = new PublicationCredentialVault(dataPath('publication-credentials'), {
      audit: entry => this.chatroomService.auditEntry({ ...entry }),
    });
    const currentAgentSession = (request: FastifyRequest): string | undefined => {
      // Sensitive self APIs retain the independent authenticated API boundary.
      // A deployment without it must not turn a known parent header into PAT access.
      if (!ctx.authSessions) return undefined;
      const caller = callerOf(request, { service: ownerAuth, ctx });
      return caller.kind === 'agent' ? caller.session : undefined;
    };
    registerPublicationRoutes(this.app, ctx, {
      vault: publicationVault,
      verifiedOwner,
      agentSession: currentAgentSession,
      company: owner => this.companyService.view(owner),
    });
    registerEmployeeContextRoutes(this.app, ctx, {
      verifiedOwner,
      agentSession: currentAgentSession,
      company: owner => this.companyService.view(owner),
    });
    registerEmployeeJournalRoutes(this.app, ctx, {
      verifiedOwner,
      agentSession: currentAgentSession,
      company: owner => this.companyService.view(owner),
      journal: openJournal,
      resume: (sessionId, employeeId) => {
        const board = this.boardStore;
        const issues = board && !board.held ? board.committed().issues.filter(i => i.owner === employeeId) : undefined;
        const latest = (status: string) => issues?.filter(i => i.status === status).sort((a,b) => b.updatedAt - a.updatedAt)[0];
        const card = issues && assignmentQueue(issues).available[0];
        const completed = latest('done');
        const summary = this.chatroomService.turnSummary(sessionId);
        return {
          activeCard: card ? { id: card.id, title: card.title.slice(0, 100), status: card.status } : null,
          lastRecordedCompletion: completed ? { id: completed.id, at: completed.doneAt ?? completed.updatedAt } : null,
          boardAvailable: !!issues,
          requests: summary.messages.filter(m => m.transport !== 'unknown').slice(0, 3).map(m => ({ roomId: m.roomId, messageId: m.messageId, state: m.state })),
          pending: summary.total,
        };
      },
      visibleMessage: (sessionId, roomId, messageId) => this.chatroomService.agentVisibleMessage(sessionId, roomId, messageId),
      // A CLI without office hooks reads its memory brief at each session start: the only sign of its new context.
      sessionStarted: (sessionId) => {
        const session = this.sessions.get(sessionId);
        if (session && getCli(session.mode)?.capabilities.hooks !== 'always') session.noteContextReset('session-start');
      },
    });
    registerMemoryScopeRoutes(this.app, ctx, {
      agentSession: currentAgentSession,
      company: owner => this.companyService.view(owner),
    }, memoryScopePublisher);
    const employeeGpu = new EmployeeGpuClient(process.env.REVERIE_WORKER_SOCKET, ownerAuth);
    registerEmployeeGpuRoutes(this.app, this.companyService, employeeGpu, verifiedOwner);
    this.app.addHook('onClose', async () => employeeGpu.close());
    // Per-employee disk budget: measures case folders in the background and tells an employee that is over.
    const employeeDiskBudget = new EmployeeDiskBudgetService({
      employees: () => this.companyService.registeredEmployees(),
      workingDir: (id) => this.sessions.get(id)?.workingDir ?? this.store.getSession(id)?.workingDir,
      session: (id) => this.sessions.get(id),
      measure: caseFolderMeasurer(getCasesDir),
    });
    registerEmployeeDiskBudgetRoutes(this.app, this.companyService, employeeDiskBudget, verifiedOwner);
    employeeDiskBudget.start();
    this.app.addHook('onClose', async () => employeeDiskBudget.stop());
    // Employee models: a recorded choice per employee, applied with /model at an idle empty composer, and a switch off a
    // model that reached its per-model usage limit (employee-model-service.ts). Owner and manageModels-granted agents only.
    const employeeModels = new EmployeeModelService({
      store: new EmployeeModelStore(dataPath('employee-models.json')),
      employees: () => this.companyService.registeredEmployees().map(modelEmployee),
      session: (id) => this.sessions.get(id),
      takesModel: (mode) => cliTakesSessionModel(mode as SessionMode),
      glyph: (mode) => getCli(mode)?.capabilities.workDetect?.promptGlyph ?? '❯',
      fallbackModel: (owner) => modelLimitFallback(this.companyService.settings(owner)),
      timeZone: (owner) => this.companyService.settings(owner).timeZone,
      post: (owner, text) => {
        const room = fullAccessAlertRoom(this.chatroomService.rooms(), owner);
        if (room && !room.archivedAt) this.chatroomService.post(room.id, { kind: 'system', name: 'Models' }, text, 'all', { deliver: false });
      },
      // As chat delivery: nothing is typed into a terminal the office is still attaching after it started.
      restoring: (id) => this.dockerEmployeeRuntime?.viewRestoringSession(id) === true,
    });
    registerEmployeeModelRoutes(this.app, { ctx, company: this.companyService, models: employeeModels, verifiedOwner });
    employeeModels.start();
    this.app.addHook('onClose', async () => employeeModels.stop());
    registerCompanyRoutes(
      this.app,
      ctx,
      this.companyService,
      new AvatarStore(dataPath('agent-avatars')),
      new AvatarStore(dataPath('owner-avatars')),
      (id, options) => this.companyWake.wakeOne(id, options),
      {
        verifiedOwner,
        boxedRuntime: this.dockerEmployeeRuntime !== undefined,
        boxedViewRestorations: () => this.dockerEmployeeRuntime?.restorationReports ?? [],
        employeeSupervisor: (owner) => this.employeeSupervisor?.reports(owner) ?? [],
        employeeEscalation: (id) => this.supervisorEscalations?.forEmployee(id),
        assignmentGoal: (id) => this.assignmentGoals?.status(id),
        planFallback: (owner) => this.planFallback?.reports(owner) ?? [],
        demandChanged: () => this.localModel?.nudge(),
        serviceRebind: (req) => !isMultiUserMode() && serviceVerifier({ service: ownerAuth, ctx }, 'watcher')(req),
        boardCoordinator: (sessionId) => isBoardCoordinator(this.chatroomService.rooms(), sessionId),
        publicationTokens: publicationVault,
        resourceReplacement: this.resourceReplacementEnabled === true,
        refreshHealth: async () => { await this.workerProviderHealth?.refresh(); },
        startEmployee: (id, req, reply, current) => {
          if (!startOfficeEmployee) throw new CompanyError('Employee startup is not ready',503);
          return startOfficeEmployee(id,req,reply,current);
        },
      }
    );
    registerProviderHoldRoutes(this.app, ctx, verifiedOwner);
    const startOfficeEmployee = registerSessionRuntimeRoutes(this.app, ctx, verifiedOwner, (id, req) => {
      // Boxed creation/reattachment belongs to its authenticated runtime. A
      // missing saved row must never create a local control-plane employee.
      if (dockerRuntime) return undefined;
      const employee = this.companyService.registeredEmployees().find((e) => e.sessionId === id);
      const recipe = employee?.runtimeRecipe;
      const saved = this.store.getSession(id) ?? (recipe ? { ...recipe, ...recipe.configs, id, owner: employee?.owner, name: employee?.name } : undefined);
      if (!saved || !employee || employee.onVacation || saved.owner !== ownerFor(req)) return undefined;
      const session = new Session({ ...saved, useMux: true, mux: this.mux,
        envOverrides: (saved as { __envOverrides?: Record<string, string> }).__envOverrides });
      const custom = (saved as { __customModel?: ReturnType<Session['getCustomModelForPersist']> }).__customModel;
      if (custom) session.setCustomModel(custom);
      if (!custom && recipe?.customModel) session.setCustomModel({ ...recipe.customModel, label: 'Local model', envKeys: [] });
      return session;
    }, this.companyService, async (session, stillCurrent, preserveRecipe) => {
      // Attendance/restart preserves the canonical saved recipe, including absent optional fields.
      if (!preserveRecipe) await this.companyService.saveRuntimeRecipe(session.id, expertRuntimeRecipe(session), stillCurrent);
      await this.companyService.setDesiredRunning(session.id, true, stillCurrent);
      if (!stillCurrent()) throw new CompanyError('Employee changed during runtime publication',409);
      this.rebriefAfterBackendChange(session.id);
    }, laptopAgentStop);
    registerCompanyHireRoutes(this.app, {
      company: this.companyService,
      verifiedOwner,
      captureRuntime: (id) => {
        const saved = this.store.getSession(id);
        const session = this.sessions.get(id) ?? (saved ? new Session({ ...saved }) : undefined);
        if (!session) throw new CompanyError('Expert launch stopped before durable registration', 409);
        session.setPinned(true);
        this._persistSessionStateNow(session);
        return expertRuntimeRecipe(session);
      },
      profiles: readSubscriptionProfiles,
      endpoints: () => readCustomModelHosts(getDataDir()),
      start: async (req, body) => {
        const headers: Record<string, string> = { 'content-type': 'application/json' };
        for (const name of ['cookie', 'authorization', 'origin', 'host']) {
          const value = req.headers[name];
          if (typeof value === 'string') headers[name] = value;
        }
        const deferral = dockerRuntime ? deferredLaunches.issue() : undefined;
        let response: Awaited<ReturnType<typeof this.app.inject>>;
        try {
          response = await this.app.inject({
            method: 'POST',
            url: '/api/quick-start',
            headers,
            payload: deferral ? { ...body, launchDeferral: deferral } : body,
          });
        } finally {
          if (deferral) deferredLaunches.release(deferral);
        }
        const json = response.json() as {
          success?: boolean;
          error?: string;
          data?: { sessionId?: unknown };
          sessionId?: unknown;
        };
        const sessionId = json.data?.sessionId ?? json.sessionId;
        if (response.statusCode >= 400 || json.success === false || typeof sessionId !== 'string')
          throw new CompanyError(
            json.error || 'Could not start this expert; check the harness installation and local model configuration.',
            response.statusCode >= 400 ? response.statusCode : 409
          );
        return sessionId;
      },
      stop: (id) => this.cleanupSession(id, true, 'hire_rollback'),
      forget: (owner, id) => this.companyService.removeTemporaryAgent(owner, id).catch(() => undefined),
      ...(dockerRuntime
        ? {
            laptop: {
              request: (sessionId: string, owner: string | undefined) => dockerRuntime.requestFirstLaptop(sessionId, owner),
              hired: (sessionId: string) => this.discardPartiallyBuiltSession(sessionId),
            },
          }
        : {}),
    });
    // The server's board (one per console): issues, milestones, wins, blockers, decisions, focus. Audited writes.
    const boardStore = new BoardStore(dataPath('board.json'));
    guardHeldRoutes(this.app, await this.heldStore(new StoreHold('board.json', 'the Board', () => boardStore.init())), ['/api/board'], heldDetail);
    this.boardStore = boardStore;
    // Room views show each member's 'doing' cards: a saved Board write re-announces the rooms whose cards moved.
    boardStore.onChange(() => this.chatroomService.noteBoardChanged());
    // Each employee's own goal loop follows their open Board items, and an agent with a new or shortened context is told
    // to reread the rules room; both typed only at an idle empty composer (assignment-goal-service.ts).
    const assignmentGoals = new AssignmentGoalService({
      store: new AssignmentGoalStore(dataPath('assignment-goals.json')),
      employees: () => this.companyService.registeredEmployees().map(modelEmployee),
      session: (id) => this.sessions.get(id),
      issues: () => (boardStore.held ? undefined : boardStore.committed().issues),
      rooms: () => this.chatroomService.rooms(),
      settings: (owner) => this.companyService.settings(owner),
      takesGoal: (mode) => getCli(mode)?.capabilities.nativeGoal === 'claude-slash-goal',
      takesTypedLine: (mode) => {
        const capabilities = getCli(mode)?.capabilities;
        return !!capabilities?.workDetect?.promptGlyph && capabilities.chatDelivery !== 'poll';
      },
      glyph: (mode) => getCli(mode)?.capabilities.workDetect?.promptGlyph ?? '❯',
      // Nothing is typed before the terminal is attached again and chat has put back what it owed from before the start.
      restoring: (id) =>
        this.dockerEmployeeRuntime?.viewRestoringSession(id)
          ? 'the office has attached its terminal again after the start'
          : this.chatroomService.deliveryRestoring(id)
            ? 'chat delivery has put back what it owed from before the restart'
            : undefined,
      // The plan fallback's money facts: a goal loop is started only where its turns cannot cost money.
      billing: async (employee) => {
        const recipe = this.companyService.registeredEmployees().find((e) => e.id === employee.id)?.runtimeRecipe;
        const profile = recipe?.subscriptionProfile;
        const money = profile ? await this.planFallback?.moneyFacts(profile.id) : undefined;
        return {
          subscription: !!profile && !recipe?.customModel,
          readable: money?.readable === true,
          payPerUse: money?.payPerUse === true,
          extraUsageAt: money ? money.extraUsageAt : null,
          ...(money?.limitAt === undefined ? {} : { limitAt: money.limitAt }),
        };
      },
      // What the goal service reads of a screen, mid-turn too, goes into the same money facts.
      noteMoney: (employee, seen) => {
        const profile = this.companyService.registeredEmployees().find((e) => e.id === employee.id)?.runtimeRecipe
          ?.subscriptionProfile;
        if (profile) this.planFallback?.noteMoneyScreen(profile.id, seen);
      },
      // A goal the provider dropped at a refused sign-in is given again once the reconciler has read a usable
      // sign-in in that laptop.
      signIn: (employee) => {
        const profile = this.companyService.registeredEmployees().find((e) => e.id === employee.id)?.runtimeRecipe
          ?.subscriptionProfile;
        const report = profile ? this.planSignIn?.report(profile.id) : undefined;
        const holder = report?.holders.find((value) => value.id === laptopSignInHolderId(employee.id));
        return report && holder ? { usable: holder.state === 'usable', checkedAt: report.checkedAt } : undefined;
      },
      audit: (entry) => this.chatroomService.auditEntry({ ...entry }),
    });
    this.assignmentGoals = assignmentGoals;
    assignmentGoals.start();
    this.app.addHook('onClose', async () => assignmentGoals.stop());
    registerBoardRoutes(this.app, ctx, {
      build: { version: APP_VERSION, revision: /^[0-9a-f]{40}$/.test(process.env.REVERIE_BUILD_REVISION ?? '') ? process.env.REVERIE_BUILD_REVISION! : null },
      verifiedOwner,
      store: boardStore,
      // Persistent Reverie setting, captured once. Saving a change requires a website restart;
      // Board GET exposes the effective value separately from the desired settings value.
      structuredDecisionWrites: decisionWritesEnabled(await this.readSettings(true)),
      company: (owner) => this.companyService.view(owner),
      rooms: () => this.chatroomService.rooms(),
      audit: (entry) => this.chatroomService.auditEntry(entry),
      plans: async () => (this.planService ? (await this.planService.plans()).accounts : []),
      usageHistory: async () => (this.planService ? this.planService.usageHistory() : {}),
    });
    // New decisions and polls waiting on the owner reach their devices as one batched push per 10 minutes (decision-alert.ts).
    const decisionAlerts = new DecisionAlerts({
      waiting: () => waitingForOwner(boardStore.snapshot(), this.chatroomService.rooms(), Date.now()),
      alert: (text) =>
        sendOwnerAlert(this.pushStore, text, {
          multiUser: isMultiUserMode(),
          timeoutMs: 5000,
          title: 'Decision waiting',
          board: true,
        }),
    });
    void decisionAlerts.check().catch(() => undefined);
    this.decisionAlertTimer = setInterval(() => void decisionAlerts.check().catch(() => undefined), 60_000);
    this.decisionAlertTimer.unref();
    registerWorkspaceFileRoutes(this.app, verifiedOwner);
    registerBotsPageRoutes(this.app, verifiedOwner);
    registerPreviewRoutes(this.app, verifiedOwner);
    registerWorkspaceIconRoutes(this.app, new WorkspaceIconStore(dataPath('workspace-icons')), verifiedOwner);
    registerChatPluginRoutes(this.app, verifiedOwner);

    // Roles (src/roles.ts): who holds Admin or Moderator is instance data in roles.json; the first holders come from
    // REVERIE_ROLES_SEED, a JSON array of {employeeId, roleId}, read only while the file does not exist.
    const roles = new RolesStore(
      dataPath('roles.json'),
      seedAssignmentsFromEnv(process.env.REVERIE_ROLES_SEED, (line) => console.warn(line))
    );
    await this.holdStore(new StoreHold('roles.json', 'roles', () => roles.init()));
    // Embassy rooms joined as a guest: own files, never the chatroom store, so imports wake nothing. The routes need a
    // verified owner session in every policy mode (not only under enforce) and refuse any agent session header.
    const embassyGuest = (this.embassyGuestClient = new EmbassyGuestClient({ file: dataPath('embassy-guest.json') }));
    // Deliberate protection stays: an unreadable guest state is never reset. It holds only the rooms joined as a guest.
    const guestHold = await this.heldStore(
      new StoreHold('embassy-guest.json', 'embassy rooms joined as a guest', async () => {
        await embassyGuest.init();
        if (this.embassyLoopsStarted) embassyGuest.start();
      })
    );
    guardHeldRoutes(this.app, guestHold, ['/api/embassy-guest', '/api/embassy-pairing'], heldDetail);
    registerEmbassyGuestRoutes(this.app, this.embassyGuestClient, verifiedOwner);
    // Two-scan pairing (contract r2): hosting through the loopback embassy channel, and pairing as a guest. The
    // channel secret stays in this backend. Fresh installations initialize a private built-in room.
    // Preserve explicitly configured external channels. Fresh installations host on this existing service.
    const builtinFile = dataPath('embassy-host', 'builtin.json');
    const externalChannel = existsSync(dataPath('embassy-channel', 'channel.json')) && !existsSync(builtinFile);
    const builtinEmbassy = externalChannel
      ? undefined
      : new BuiltinEmbassy({
          file: builtinFile,
          channelFile: dataPath('embassy-channel', 'channel.json'),
          secretFile: dataPath('embassy-channel', 'secret'),
          origin: process.env.REVERIE_EMBASSY_ORIGIN,
        });
    const embassyGuestAvatars = new EmbassyGuestAvatars(
      new AvatarStore(dataPath('embassy-guest-avatars')),
      dataPath('embassy-host', 'guest-avatars.json')
    );
    this.embassyHost = new EmbassyHost({
      dir: dataPath('embassy-channel'),
      opsFile: dataPath('embassy-host', 'ops.json'),
      guestAvatars: embassyGuestAvatars,
      transport: builtinEmbassy?.channelTransport,
      localStatus: builtinEmbassy
        ? async () => {
            const { builtin, needsAdvertisedOrigin } = await builtinEmbassy.settings();
            return { builtin, needsAdvertisedOrigin };
          }
        : undefined,
    });
    await this.embassyHost
      .init()
      .catch(() => console.warn('[embassy] channel secret unavailable; hosting stays unconfigured'));
    if (builtinEmbassy) {
      await builtinEmbassy.init();
      registerBuiltinEmbassyRoutes(this.app, builtinEmbassy, verifiedOwner, () => this.getHostPolicy());
    }
    const embassyPairing = (this.embassyPairing = new EmbassyPairing({ dir: dataPath('embassy-pairings'), guest: this.embassyGuestClient }));
    this.embassyPairingHold = await this.heldStore(
      new StoreHold('embassy-pairings', 'pairing with another office as a guest', async () => {
        await embassyPairing.init();
        if (this.embassyLoopsStarted) embassyPairing.start();
      })
    );
    guardHeldRoutes(this.app, this.embassyPairingHold, ['/api/embassy-pairing'], heldDetail);
    registerEmbassyPairingRoutes(
      this.app,
      this.embassyHost,
      this.embassyPairing,
      verifiedOwner,
      () => this.getHostPolicy(),
      embassyGuestAvatars
    );
    registerOfficeRoutes(this.app, ownerAuth, this.chatroomService);
    guardHeldRoutes(this.app, this.chatroomService.chatHold, ['/api/chatrooms'], heldDetail);
    registerChatroomRoutes(
      this.app,
      ctx,
      this.chatroomService,
      chatroomFiles,
      verifiedOwner,
      roles,
      (sessionId) =>
        this.companyService?.employeeRefs(this.sessions.get(sessionId)?.owner).find((e) => e.sessionId === sessionId)
          ?.id,
      { pendingStatus: (req) => !isMultiUserMode() && serviceVerifier({ service: ownerAuth, ctx }, 'stall-watch')(req), human: req => ownerAuth.identity(req.cookies?.[OWNER_COOKIE]), humanNames: room => ownerAuth.members(room).map(person => person.name), messageOwner: id => ownerAuth.isMessageOwner(id), readAt: (id, roomId) => ownerAuth.cursor(id, roomId), markRead: (id, roomId, at) => ownerAuth.markRead(id, roomId, at) }
    );
    registerBrowserJobEvidence(this.app, { sessions: ctx, chat: this.chatroomService, company: companyStore, currentOwner: id => ownerAuth.isMessageOwner(id), policy: { service: ownerAuth, ctx } });
    // Chat bots: the sender a scheduled 'post' job speaks as (see chat-bots.ts). The registry is instance data.
    const chatBots = new ChatBotRegistry(dataPath('chat-bots.json'));
    this.chatBots = chatBots;
    registerChatBotRoutes(this.app, chatBots, verifiedOwner, (id) =>
      this.cronService.listJobs().some((job) => job.action === 'post' && job.botId === id) || botWatches.github.usesBot(id),
      (bot) => this.chatroomService.botChanged(bot.id, bot.rooms)
    );
    const botWatches = await registerBotWatches(this.app, {
      dataPath, bots: chatBots, chat: this.chatroomService, board: boardStore,
      employees: () => structuredClone(companyStore.view().employees),
      timeZone: owner => this.companyService?.settings(owner).timeZone,
      coordinatorId: owner => companyStore.view().settings.find(s => s.owner === owner)?.coordinatorEmployeeId,
      running: id => { const s = this.sessions.get(id); return !!s && s.pid !== null && s.pid > 0 && !s.paneExit; },
      verifiedOwner, multiUser: isMultiUserMode(), credentials:publicationVault,
      alert: (text) => sendOwnerAlert(this.pushStore, text, { multiUser: isMultiUserMode(), title: 'Disk critical', timeoutMs: 5000 }),
    });
    this.cleanup.setInterval(() => void botWatches.tick(), 30_000, { description: 'typed assignment, public issue and disk-space watchers' });
    this.inputWatch = createInputWatch({
      ledgerFile: dataPath('input-watch-ledger.json'),
      timeZone: owner => this.companyService.settings(owner).timeZone,
      bot: () => (isMultiUserMode() ? undefined : chatBots.get('input-watch')),
      employee: (sessionId) => {
        const session = this.sessions.get(sessionId);
        if (!session || session.pid === null) return undefined;
        return this.companyService.view().employees.find((e) => e.sessionId === sessionId);
      },
      room: (roomId) => this.chatroomService.room(roomId),
      post: (bot, roomId, text, recent) => {
        this.chatroomService.checkBotPost(bot, roomId, recent);
        // Visibility only: never wake members or create owed replies from an alert.
        return this.chatroomService.post(
          roomId,
          { kind: 'bot', botId: bot.id, name: bot.name, icon: bot.icon ?? '🤖' },
          text,
          'all',
          { deliver: false }
        );
      },
      failed: (text) => {
        console.warn(text);
        void sendOwnerAlert(this.pushStore, text, {
          multiUser: isMultiUserMode(),
          timeoutMs: 5000,
          title: 'Bot alert failed',
        }).catch(() => undefined);
      },
    });
    // The checks an author routine post makes, without posting; a run preview asks the same question.
    const authorFor = (employeeId: string, roomId: string) => {
      const employee = companyStore.snapshot().employees.find((x) => x.id === employeeId);
      if (!employee) throw new Error('The author is no longer an employee');
      const room = this.chatroomService.room(roomId);
      if (!room) throw new Error('The room no longer exists');
      if (room.archivedAt) throw new Error('This room is archived');
      if (!room.members.some((m) => m.sessionId === employee.sessionId))
        throw new Error(`${employee.name} is no longer a member of this room`);
      return employee;
    };
    this.cronService.setBotPoster({
      getBot: (id) => chatBots.get(id),
      check: (bot, roomId, recent) => this.chatroomService.checkBotPost(bot, roomId, recent),
      post: (bot, roomId, text, recent) => void this.chatroomService.postAsBot(bot, roomId, text, recent),
      postWatchNotice: (bot, roomId, text, recent, owner) => this.chatroomService.postWatchNotice(bot, roomId, text, recent, owner),
      // An author routine speaks as the employee, found by employee id each time so a restart or rebind changes nothing.
      canPostAsAuthor: (employeeId, roomId) => void authorFor(employeeId, roomId),
      postAsAuthor: (employeeId, roomId, text) => {
        const employee = authorFor(employeeId, roomId);
        this.chatroomService.post(
          roomId,
          { kind: 'agent', sessionId: employee.sessionId, name: employee.name },
          `⏰ routine: ${text}`,
          'all'
        );
        return { name: employee.name };
      },
      notifyDisabled: (employeeId, roomId, text) => {
        const employee = companyStore.snapshot().employees.find((x) => x.id === employeeId);
        if (employee) this.chatroomService.noticeMember(roomId, employee.sessionId, text);
        else this.chatroomService.post(roomId, { kind: 'system', name: 'system' }, text, 'all', { deliver: false });
      },
    });
    // Delegated post-job authoring: the owner grants it to roles or employees (routines-grants.json, instance data).
    const routinesGrants = new RoutinesGrants(dataPath('routines-grants.json'));
    guardHeldRoutes(
      this.app,
      await this.heldStore(new StoreHold('routines-grants.json', 'who besides the owner may author routines', () => routinesGrants.init())),
      ['/api/routines-grants'],
      heldDetail
    );
    this.cronPort.routines = {
      grants: routinesGrants,
      findEmployee: (sessionId) => {
        const e = companyStore.snapshot().employees.find((x) => x.sessionId === sessionId);
        return e && { id: e.id, name: e.name, position: e.position };
      },
      isMember: (roomId, sessionId) => {
        const room = this.chatroomService.room(roomId);
        return !!room && !room.archivedAt && room.members.some((m) => m.sessionId === sessionId);
      },
      notificationRoomId: (owner) =>
        routineAnnouncementRoomId(this.chatroomService.rooms(), owner, process.env.REVERIE_ROUTINE_ANNOUNCEMENT_ROOM_ID),
      notify: (roomId, text, owner) => {
        try {
          // Revalidate audience immediately before the notice. Explicit bad configuration
          // must never silently fall back or post into a DM/archived/other-owner room.
          if (
            roomId !==
            routineAnnouncementRoomId(this.chatroomService.rooms(), owner, process.env.REVERIE_ROUTINE_ANNOUNCEMENT_ROOM_ID)
          )
            return false;
          this.chatroomService.post(roomId, { kind: 'system', name: 'system' }, text, 'all', { deliver: false });
          return true;
        } catch {
          return false;
        }
      },
    };
    // Experts: owner-kept templates hired as employees (see expert-routes.ts). The record is instance data.
    // Preserve the caller's credentials. A validated delegate keeps its lineage and
    // gets private one-use authority for this exact template payload, never an owner cookie.
    const company = this.companyService;
    registerExpertRoutes(this.app, {
      verifiedOwner,
      store: new ExpertStore(dataPath('experts.json'), envValue(process.env, 'EXPERTS_SEED_DIR') || undefined),
      callerSession: (req) => resolveParentSessionId(ctx, req, undefined, ownerFor(req)),
      createSession: async (req, launch, admission) => {
        const headers: Record<string, string> = { 'content-type': 'application/json' };
        for (const name of ['cookie', 'authorization', 'origin', 'host']) {
          const value = req.headers[name];
          if (typeof value === 'string') headers[name] = value;
        }
        const payload = sessionCreateBody(launch);
        const delegateSessionId = admission.delegateSessionId;
        if (delegateSessionId) {
          // A delegate is always evaluated as an agent, even when an owner browser
          // also supplied cookies on the outer request. Basic auth still identifies
          // the same multi-user principal; no owner credential is synthesized.
          delete headers.cookie;
          headers['x-reverie-parent-session'] = delegateSessionId;
          payload.parentSessionId = delegateSessionId;
        }
        const inject = () =>
          this.app.inject({
            method: 'POST',
            url: '/api/sessions',
            headers,
            payload,
          });
        const res = await withSessionCreateAdmission(
          { owner: ownerFor(req), payload, authorized: admission.authorized },
          () => delegateSessionId
            ? withDelegatedSessionCreate(
                { sessionId: delegateSessionId, owner: ownerFor(req), payload, authorized: admission.authorized },
                inject
              )
            : inject()
        );
        let json:
          | { success?: boolean; error?: string; session?: { id?: unknown }; data?: { session?: { id?: unknown } } }
          | undefined;
        try {
          json = res.json();
        } catch {
          json = undefined;
        }
        const id = json?.data?.session?.id ?? json?.session?.id;
        if (res.statusCode >= 400 || json?.success === false || typeof id !== 'string') {
          // An error response is not proof of no creation and grants no authority to stop a returned ID.
          const status = res.statusCode >= 400 && res.statusCode < 500 ? res.statusCode : 502;
          throw new ExpertError(`Session creation was not confirmed: ${json?.error ?? `status ${res.statusCode}`}`, status);
        }
        return id;
      },
      startSession: async (id, admitted) => {
        const session = this.sessions.get(id);
        if (!session) throw new ExpertError('The newly hired runtime no longer exists', 409);
        await session.startInteractive(admitted);
        if (!admitted()) throw new ExpertError('Hire authorization changed after launch; inspect the retained employee', 409);
        await company.saveRuntimeRecipe(id, expertRuntimeRecipe(session), admitted);
        if (!admitted()) throw new ExpertError('Hire authorization changed before running intent publication', 409);
        await company.setDesiredRunning(id, true, admitted);
      },
      stopSession: (id) => this.cleanupSession(id, true, 'expert_retire'),
      sessionExists: (id) => this.sessions.has(id),
      employeeSession: (id, owner) => company.view(owner).employees.find((employee) => employee.id === id)?.sessionId,
      employeeForSession: (id, owner) => company.view(owner).employees.find((employee) => employee.sessionId === id),
      employeeNames: (owner) => company.view(owner).employees.map((employee) => employee.name),
      validateHireReportingLine: (owner, reportsTo) => company.validateHireReportingLine(owner, reportsTo),
      // Nightly research stays off: putting an expert on a schedule is a separate owner step.
      hireEmployee: (input, admitted) => company.hire({ ...input, researchEnabled: false }, admitted),
      inviteEmployee: async (employeeId, roomId, owner) => { await company.invite(employeeId, roomId, owner); },
      postNotice: (roomId, text) => void this.chatroomService.post(roomId, { kind: 'system', name: 'experts' }, text),
      audit: appendAdminAudit,
      noticeRoomFallback: envValue(process.env, 'EXPERTS_NOTICE_ROOM') || undefined,
      roomExists: (roomId) => !!this.chatroomService.room(roomId),
      // Budget stops read the same rows as GET /api/plans: `pace.weekly` is sevenDay.usedPercentage.
      readPlans: async () =>
        (await this.planService.rows()).accounts.map((row) => ({
          id: row.id,
          weeklyPercent: row.pace.weekly,
          updatedAt: row.updatedAt,
        })),
      sendToSession: (roomId, sessionId, text) =>
        void this.chatroomService.post(roomId, { kind: 'system', name: 'experts' }, text, [sessionId]),
    });
    // Built-in data sources for post jobs (plans-pace reads the plan service created just below).
    this.cronService.setPostSources({
      'plans-pace': async () => plansPaceData((await this.planService.plans()).accounts),
      'host-load': hostLoadData,
      'burn-watch': async ({ preview }) => {
        const rows = (await this.planService.plans()).accounts;
        // The hourly log records real runs; a run preview reads and writes nothing.
        if (!preview) appendBurnLog(dataPath('burn-hourly.log'), burnLogLines(rows));
        return burnWatchData(rows);
      },
      github: async ({ args, last }) => {
        if (!args) throw new Error('github source needs postSourceArgs');
        if (args.pull !== undefined) {
          const snapshot = await readFixedPr(args, last);
          return { items: snapshot.events.length, lines: '', message: snapshot.message, _key: JSON.stringify(snapshot.cursor), _watchSnapshot: JSON.stringify(snapshot) };
        }
        return githubData(args as unknown as GithubArgs, last);
      },
    });
    // Push-to-talk turns from the chat panel, relayed to the local voice service.
    registerVoiceTurnRoutes(this.app, this.chatroomService, { verifiedOwner });
    registerVoiceSpeakRoutes(this.app, this.chatroomService, {
      employeeVoice: (sessionId) => {
        const employees = this.companyService.store
          .snapshot()
          .employees.filter((employee) => employee.sessionId === sessionId);
        return employees.length === 1 ? employees[0].voice : undefined;
      },
    });
    // Plans: every subscription account paced against its weekly window, plus the GPU.
    this.planService = new PlanService({
      // Pages answer from the last reading and refresh it behind the scenes; the five-minute refresh below keeps it warm.
      reader: { read: (profile) => this.subscriptionUsageReader.readCached(profile) },
      sessions: () => this.sessions.values(),
      coordinatorIds: () =>
        this.chatroomService
          .rooms()
          .flatMap((r) => r.members.filter((m) => m.role === 'coordinator').map((m) => m.sessionId)),
      historyFile: dataPath('plan-usage-history.json'),
      costs: this.planCosts,
    });
    // One-click sign-in: the provider's login CLI in a hidden pane on its own tmux socket.
    this.accountLogins = new AccountLoginService(
      defaultLoginDeps({
        socket: `${resolveTmuxSocketName()}-login`,
        claudeBinary: getClaudeBinaryPath(),
        codexBinary: resolveCodexBinaryPath(),
        path: getAugmentedPath(),
      })
    );
    // Every account is visible to whoever holds plans.view_all: Admin, or a Lead of a live (not archived) room.
    const leadsALiveRoom = (id: string) =>
      this.chatroomService
        .rooms()
        .some((r) => !r.archivedAt && r.members.some((m) => m.sessionId === id && m.role === 'coordinator'));
    registerPlansRoutes(
      this.app,
      this.planService,
      this.accountLogins,
      {
        callerSession: (req) => resolveParentSessionId(ctx, req, undefined, ownerFor(req)),
        timeZone: owner => this.companyService.settings(owner).timeZone,
        employees: (owner) =>
          this.companyService.employeeRefs(owner).map(({ id, name, sessionId, icon, avatar }) => ({
            id,
            name,
            sessionId,
            icon,
            avatar,
          })),
        canViewAll: (id) =>
          this.companyService
            .view()
            .employees.some(
              (employee) =>
                employee.sessionId === id && (employee.permissions.managePlans || employee.permissions.moveOwnPlan)
            ) ||
          roles.can(
            {
              employeeId: this.companyService?.employeeRefs().find((e) => e.sessionId === id)?.id,
              leadOfAny: leadsALiveRoom(id),
              memberId: id,
            },
            'plans.view_all'
          ),
      },
      verifiedOwner
    );

    const planMoveStore = new PlanMoveStore(dataPath('plan-moves.json'));
    const planMoveRuntime: Omit<PlanMoveRuntime, 'authorized' | 'request'> = {
      company: this.companyService,
      plans: this.planService,
      chat: this.chatroomService,
      sessions: this.sessions,
      mux: this.mux,
      cleanup: (id, killMux, reason) => this.cleanupSession(id, killMux, reason),
      dockerReplacement: dockerRuntime?.planMoveActor(this.planService, planMoveStore, this.chatroomService),
      // A move the plan fallback requested (for itself or an escalation agent) is held before its stop once a turn
      // has started; the owner's own forced move passes unread (PlanFallback.sourceStopFence).
      sourceStopFence: (record) => this.planFallback?.sourceStopFence(record),
      ...(dockerRuntime ? {
        verifyBoxedLegacyTarget: (record, current) => dockerRuntime.verifyBoxedLegacyTarget(record, current),
      } : {}),
    };
    const requirePlanRuntime = () => {
      if (!dockerRuntime?.current()) throw new PlanMoveError('The boxed runtime changed', 403);
    };
    const originalPlanRequester = (request: FastifyRequest, id: string) =>
      captureDockerPlanMoveOriginalRequester(request, id, planMoveStore, this.companyService,
        ctx, ownerAuth, requirePlanRuntime);
    // One HTTP request owns its grants. Neither a preview nor another caller
    // can replace an operation's captured requester or select a native adapter.
    const requestPlanRuntime = (request: FastifyRequest): Omit<PlanMoveRuntime, 'authorized' | 'request'> => ({
      ...planMoveRuntime,
      dockerRequester: target => captureDockerPlanMoveRequester(request, target, this.companyService,
        ctx, ownerAuth, requirePlanRuntime),
      dockerOriginalRequester: id => originalPlanRequester(request, id),
    });
    const unavailableMoveExecutor = planMoveExecutor({
      ...planMoveRuntime,
      authorized: () => false,
      request: async () => {
        throw new PlanMoveError('A signed-in browser request is required', 403);
      },
    });
    const planMoves = new PlanMoves({
      ...unavailableMoveExecutor,
      load: () => planMoveStore.load(),
      save: (records) => planMoveStore.save(records),
      archiveSettled: (ids) => planMoveStore.archiveSettled(ids),
      recoveryPending: (record) => planMoveStore.recoveryPending(record),
      recoveryConfirmed: (record) => planMoveStore.recoveryConfirmed(record),
      ...(dockerRuntime
        ? {
            sourceViewRetirementComplete: (record: Readonly<import('../plan-move.js').PlanMoveRecord>) => {
              const saved = this.store.getSession(record.oldSession);
              return (
                !this.store.statePublicationHeld &&
                !this.sessions.has(record.oldSession) &&
                saved?.owner === record.owner &&
                saved?.nativePlanRetiredBy === record.id &&
                saved.pid === null &&
                saved.status === 'stopped' &&
                saved.providerDispatchHeld === true &&
                saved.terminalInputHeld === true
              );
            },
          }
        : {}),
      dockerJournal: {
        reserve: (...args) => planMoveStore.dockerReserve(...args),
        readCurrent: (...args) => planMoveStore.dockerReadCurrent(...args),
        record: id => planMoveStore.dockerRecord(id),
        current: (...args) => planMoveStore.dockerCurrent(...args),
        publish: (...args) => planMoveStore.dockerPublish(...args),
        claim: (...args) => planMoveStore.dockerClaim(...args),
        phase: (...args) => planMoveStore.dockerPhase(...args),
        closeRestored: (...args) => planMoveStore.closeRestoredDockerMove(...args),
        abandonAbsent: (...args) => planMoveStore.abandonAbsentDockerMove(...args),
        abandonOwner: (...args) => planMoveStore.abandonOwnerDockerMove(...args),
      },
    });
    dockerRuntime?.bindPlanMoves(planMoves);
    dockerRuntime?.bindSeatAccounts(this.planService);
    // What the office decided about its own laptop image, where that is not the configured one, told once in the
    // owner's office room (docker-laptop-image-selection.ts). False while there is no room: it is tried again.
    dockerRuntime?.bindOwnerNotice((text) => {
      const room = fullAccessAlertRoom(this.chatroomService.rooms(), undefined);
      if (!room || room.archivedAt) return false;
      this.chatroomService.post(room.id, { kind: 'system', name: 'Laptops' }, text, 'all', { deliver: false });
      return true;
    });
    if (dockerRuntime) {
      // One Claude or Codex plan sign-in is held by the office and by every laptop that was given a copy of it, and each
      // copy is renewed by a different client. This keeps them the same sign-in (plan-signin-sync.ts says how).
      // An employee whose plan is being moved is left to the move, a held move included. The laptop holder is the
      // employee's recorded laptop, filed under the plan they are on; a move's candidate keeps the sign-in of the
      // plan it moves TO in a folder of its own, and the move verifies exactly the account material it reserved. A
      // copy placed there from here would be another plan's, or one the move's own check refuses.
      // A Codex client keeps its copy too: it rotates the refresh token at each renewal exactly as Claude does, so a
      // laptop's days-old copy is revoked by the time its agent starts and it stops at "refresh token was revoked".
      const synced = (provider: string | undefined): provider is SignInProvider =>
        provider === 'anthropic' || provider === 'openai';
      const officeSignIn = (accountId: string, provider: SignInProvider) =>
        new OfficeSignInCopy(async () => {
          const account = await this.planService.account(accountId);
          return account?.provider === provider ? account.realDir : undefined;
        }, provider);
      const movingPlan = async (owner: string | undefined) =>
        new Set(
          (await planMoves.list(owner))
            .filter((row) => !['completed', 'failed'].includes(row.phase))
            .map((row) => row.employeeId)
        );
      const planSignIn = new PlanSignInReconciler({
        now: Date.now,
        ready: () => this.companyWakeReady && dockerRuntime.current(),
        plans: async () => {
          const laptops = new Map<string, SignInHolderPort[]>();
          const providers = new Map<string, SignInProvider>();
          const moving = new Map<string | undefined, Set<string>>();
          for (const employee of this.companyService.registeredEmployees()) {
            const profile = employee.runtimeRecipe?.subscriptionProfile;
            if (!profile || !synced(profile.provider) || employee.bindingMigration) continue;
            if (!moving.has(employee.owner)) moving.set(employee.owner, await movingPlan(employee.owner));
            if (moving.get(employee.owner)!.has(employee.id)) continue;
            const holder = dockerRuntime.signInHolder(employee.id, employee.name, profile.id, false, profile.provider);
            if (!holder) continue;
            laptops.set(profile.id, [...(laptops.get(profile.id) ?? []), holder]);
            providers.set(profile.id, profile.provider);
          }
          return [...laptops].map(([accountId, holders]) => ({
            accountId,
            holders: [officeSignIn(accountId, providers.get(accountId)!), ...holders],
          }));
        },
        // Only a launch asks for the office's copy alone, and only for a plan an employee is on.
        office: (accountId) => {
          const provider = this.companyService
            .registeredEmployees()
            .map((employee) => employee.runtimeRecipe?.subscriptionProfile)
            .find((profile) => profile?.id === accountId)?.provider;
          return officeSignIn(accountId, synced(provider) ? provider : 'anthropic');
        },
        log: (line) => console.log(line),
        // A plan that is signed in nowhere is told once in each owner's office room, with who runs on it, before
        // those employees stop at a sign-in screen. Only the account holder can sign a plan in.
        notice: ({ accountId, usable }) => {
          const onPlan = this.companyService
            .registeredEmployees()
            .filter((employee) => employee.runtimeRecipe?.subscriptionProfile?.id === accountId);
          for (const owner of new Set(onPlan.map((employee) => employee.owner))) {
            const rows = onPlan.filter((employee) => employee.owner === owner);
            const room = fullAccessAlertRoom(this.chatroomService.rooms(), owner);
            if (!room || room.archivedAt) continue;
            const line = describePlanSignInNotice(
              rows[0]!.runtimeRecipe!.subscriptionProfile!.label,
              rows.map((employee) => employee.name),
              usable
            );
            this.chatroomService.post(room.id, { kind: 'system', name: 'Plans' }, line, 'all', { deliver: false });
          }
        },
      });
      this.planSignIn = planSignIn;
      // A laptop is a holder above once its agent runs. The copy a stopped laptop kept is days old by then and its
      // agent's first request is refused ("Login expired"), so the laptop's set-up asks for one pass that includes
      // its copy before it starts the agent. The same employees are left out as above.
      dockerRuntime.bindLaunchSignIn(async (employeeId) => {
        const employee = this.companyService.registeredEmployees().find((value) => value.id === employeeId);
        const profile = employee?.runtimeRecipe?.subscriptionProfile;
        if (!employee || !profile || !synced(profile.provider) || employee.bindingMigration) return;
        if ((await movingPlan(employee.owner)).has(employee.id)) return;
        const holder = dockerRuntime.signInHolder(employee.id, employee.name, profile.id, true, profile.provider);
        if (!holder) return;
        const report = await planSignIn.prepare(profile.id, holder);
        // One line for each start, so that a start whose copy was not looked at can be told from one that was.
        const state = report?.holders.find((value) => value.id === holder.id)?.state;
        const placed = report?.transfers.some((value) => value.to === holder.id && value.outcome === 'written');
        console.log(
          `[signin-sync] ${profile.id}: before ${employee.name}'s agent starts, the laptop's copy ` +
            (placed ? 'was replaced' : state === 'usable' ? 'is current' : state ? `is ${state}` : 'could not be read')
        );
      });
    }
    if (dockerRuntime) {
      // The office recovery supervisor. Every step it takes is a call to the service method behind the owner's
      // own route for that step; what it presents instead of an owner request is documented in
      // employee-supervisor-office.ts and docker-employee-supervisor-laptops.ts.
      // A laptop runtime that is no longer the one the office started with is settled by a new office process and
      // by nothing else. office-self-restart.ts says when the office may end itself for it, and how often.
      const restartRecord = new OfficeSelfRestartRecord(dataPath('office-self-restart.json'));
      // The mount table names the office's own container; without it the host name alone is tried.
      const ownMounts = () => {
        try {
          return readFileSync('/proc/self/mountinfo', 'utf8');
        } catch {
          return '';
        }
      };
      const officeSelfRestart = new OfficeSelfRestart({
        now: Date.now,
        started: () => this.companyWakeReady,
        stale: () => !dockerRuntime.current(),
        stamp: () => dockerRuntime.identityStamp(),
        startable: () => dockerRuntime.restartWouldKeepIdentity(),
        allowed: () => this.companyService.view(undefined).settings.supervisorAutoRepair !== false,
        // Every employee is asked, in the office or not: a move or a laptop operation of anyone is cut off by a restart.
        operation: async () => {
          const move = await planMoveHoldsRestart(planMoves);
          if (move) return move;
          if (
            this.companyService
              .registeredEmployees()
              .some((employee) => operationHoldsRestart(dockerRuntime.laptopOperations(employee.id), Date.now()))
          )
            return 'a laptop operation that is running';
          // The supervisor's own steps: one for the pool every laptop shares belongs to no employee, and a wake, a
          // sign-in put back or an owed handoff being typed is no laptop operation, so neither of the two checks
          // above sees them. A handoff cut off while it is typed can never be typed again.
          // The passes on their own timers that type into a pane or start an agent: a crash wake or owner start, a key
          // an escalation asked for, a rules reminder or goal, a model switch. Each runs for seconds, so it is waited for.
          return (
            this.employeeSupervisor?.stepInFlight() ??
            this.companyWake.passRunning() ??
            this.supervisorEscalations?.typing() ??
            this.assignmentGoals?.typing() ??
            employeeModels.typing()
          );
        },
        restartPolicy: () => ownRestartPolicy((args) => dockerRuntime.engineRead(args), getHostname(), ownMounts()),
        // The engine refused a laptop the GPU a moment ago. Docker would refuse the office container the same way
        // when it requests a CDI device too, or when the office cannot tell whether it does.
        gpuRefusal: async () => {
          const refused = dockerRuntime.gpuRefusal();
          if (!refused) return undefined;
          const own = await ownCdiDevices((args) => dockerRuntime.engineRead(args), getHostname(), ownMounts());
          return own === null || own.length ? refused : undefined;
        },
        load: () => restartRecord.load(),
        save: (times) => restartRecord.save(times),
        // The process's usual graceful shutdown, as for a stop signal from outside.
        exit: () => void process.emit('SIGTERM'),
        log: (line) => console.log(line),
        audit: (entry) => void appendAdminAudit(entry),
      });
      this.officeSelfRestart = officeSelfRestart;
      const supervisorStore = new EmployeeSupervisorStore(dataPath('employee-supervisor.json'));
      // The handoff a closed plan move still owes: typed once, through the terminal's own guarded writer.
      const owedHandoffs = new PlanMoveOwedHandoffs({
        moves: planMoves,
        store: new PlanMoveHandoffStore(dataPath('plan-move-handoffs.json')),
        session: (id) => this.sessions.get(id),
        capturePane: (muxName) => this.mux?.capturePaneText?.(muxName, undefined, { escapes: true }),
      });
      this.employeeSupervisor = new EmployeeSupervisor(
        officeSupervisorPorts({
          company: this.companyService,
          session: (id) => this.sessions.get(id),
          inputHeldOnRecord: (id) => this.store.getSession(id)?.terminalInputHeld === true,
          ready: () => this.companyWakeReady && dockerRuntime.current(),
          notReady: () => officeSelfRestart.status(),
          officeRestart: {
            request: (reason) => officeSelfRestart.request(reason),
            lastAt: () => officeSelfRestart.lastAt(),
            nextAt: () => officeSelfRestart.nextAllowedAt(),
          },
          laptops: dockerRuntime.supervisorLaptops({
            // While a rebuild is about to stop a laptop its agent runs in, nothing may be typed into that session and
            // chat for it stays queued. Both are the holds a plan move takes; the chat is delivered to the new laptop.
            holdInput: (sessionId) => {
              const releases = [
                this.chatroomService.delivery.pauseForMigration(sessionId),
                this.sessions.get(sessionId)?.pauseCapacityRetry() ?? (() => {}),
              ];
              return () => {
                for (const release of releases) release();
              };
            },
          }),
          restorations: () => dockerRuntime.restorationReports,
          viewRestoring: (id) => dockerRuntime.viewRestoring(id),
          providerHealth: (employee) => this.workerProviderHealth?.read(employee),
          ownerStopPending,
          moves: planMoves,
          // Only the original of a held move, and only while the supervisor may act: no new choice, no session
          // start and no HTTP request of its own.
          moveExecutor: (employee, current) =>
            planMoveExecutor(
              {
                ...planMoveRuntime,
                actor: 'office supervisor',
                authorized: () => this.companyWakeReady && current(),
                request: async () => {
                  throw new PlanMoveError('The office supervisor cannot start or replay a session', 403);
                },
                dockerRequester: () => {
                  throw new PlanMoveError('The office supervisor never chooses a plan', 403);
                },
                dockerOriginalRequester: (id) =>
                  captureDockerPlanMoveSupervisorRequester(id, planMoveStore, this.companyService, requirePlanRuntime, {
                    current: () => this.companyWakeReady && current(),
                  }),
              },
              employee.owner
            ),
          ...(this.planSignIn ? { signIn: this.planSignIn } : {}),
          planSignedIn: async (accountId) =>
            (await this.planService.rows()).accounts.find((account) => account.id === accountId)?.signedIn,
          handoffs: owedHandoffs,
          wake: (id, options) => this.companyWake.wakeOne(id, options),
          load: () => supervisorStore.load(),
          save: (histories) => supervisorStore.save(histories),
          audit: (entry) => void appendAdminAudit(entry),
        })
      );
      // An employee whose own plan cannot be used is moved to another plan and back, under the owner's standing
      // grant (company setting supervisorPlanFallback). The move is the owner's forced move with the supervisor's
      // plan fallback requester where the owner's sign-in stands; a held move is continued and closed by the
      // supervisor as every other. Signing a plan in stays the owner's (plan-fallback.ts).
      const planFallbackStore = new PlanFallbackStore(dataPath('plan-fallback.json'));
      this.planFallback = new PlanFallback(
        officePlanFallbackPorts({
          company: this.companyService,
          session: (id) => this.sessions.get(id),
          ready: () => this.companyWakeReady && dockerRuntime.current(),
          ...(this.planSignIn ? { signIn: this.planSignIn } : {}),
          plans: this.planService,
          moves: planMoves,
          ...(this.accountLogins ? { logins: this.accountLogins } : {}),
          supervisorExecutor: (owner, current) =>
            planMoveExecutor(
              {
                ...planMoveRuntime,
                actor: 'office supervisor',
                authorized: () => this.companyWakeReady && current(),
                request: async () => {
                  throw new PlanMoveError('The office supervisor cannot start or replay a session', 403);
                },
                dockerRequester: (target) =>
                  captureDockerPlanMoveFallbackRequester(target, this.companyService, requirePlanRuntime, {
                    owner,
                    current: () => this.companyWakeReady && dockerRuntime.current() && current(),
                  }),
                dockerOriginalRequester: (id) =>
                  captureDockerPlanMoveSupervisorRequester(id, planMoveStore, this.companyService, requirePlanRuntime, {
                    current: () => this.companyWakeReady && current(),
                  }),
              },
              owner
            ),
          busy: (id) =>
            operationHoldsRestart(dockerRuntime.laptopOperations(id), Date.now())
              ? 'a laptop operation'
              : dockerRuntime.viewRestoring(id)
                ? 'the office attaching its terminal again after a restart'
                : this.employeeSupervisor?.stepInFlight(),
          post: (owner, text) => {
            const room = fullAccessAlertRoom(this.chatroomService.rooms(), owner);
            if (room && !room.archivedAt)
              this.chatroomService.post(room.id, { kind: 'system', name: 'Plans' }, text, 'all', { deliver: false });
          },
          // Each agent that coordinates one of the owner's open rooms, once, in the first such room, between turns.
          tellCoordinators: (owner, text) => {
            const told = new Set<string>();
            for (const room of this.chatroomService.rooms())
              if (room.owner === owner && !room.archivedAt)
                for (const member of room.members)
                  if (member.role === 'coordinator' && !told.has(member.sessionId)) {
                    told.add(member.sessionId);
                    this.chatroomService.noticeMember(room.id, member.sessionId, text);
                  }
          },
          coordinates: (sessionId) =>
            this.chatroomService
              .rooms()
              .some((room) => !room.archivedAt && room.members.some((m) => m.sessionId === sessionId && m.role === 'coordinator')),
          audit: (entry) => void appendAdminAudit(entry),
          load: () => planFallbackStore.load(),
          save: (state) => planFallbackStore.save(state),
        })
      );
      // The supervisor's last rung (supervisor-escalation.ts): another agent, under a grant scoped to one employee.
      const escalationStore = new SupervisorEscalationStore(dataPath('supervisor-escalations.json'));
      this.supervisorEscalations = new SupervisorEscalations(
        officeEscalationPorts({
          company: this.companyService,
          session: (id) => this.sessions.get(id),
          ready: () => this.companyWakeReady && dockerRuntime.current(),
          reports: (owner) => this.employeeSupervisor?.reports(owner) ?? [],
          rebuild: (id) =>
            this.employeeSupervisor?.requestRebuild(id) ??
            Promise.resolve({ outcome: 'refused', detail: 'this office has no supervisor' }),
          fallback: this.planFallback,
          glyph: (mode) => getCli(mode)?.capabilities.workDetect?.promptGlyph ?? '❯',
          chat: this.chatroomService,
          newId: () => randomUUID(),
          load: () => escalationStore.load(),
          save: (state) => escalationStore.save(state),
          audit: (entry) => void appendAdminAudit(entry),
          log: (line) => console.log(line),
        })
      );
    }
    registerSupervisorEscalationRoutes(this.app, () => this.supervisorEscalations, {
      verifiedOwner,
      owner: (req) => ownerFor(req),
      // The agent's own request carries its laptop identity into the move service; the escalation's grant is asked
      // again at every later check of the move (supervisor-escalation.ts).
      planMoveActor: (request, name, current) => ({
        name,
        executor: (owner) =>
          planMoveExecutor(
            {
              ...requestPlanRuntime(request),
              actor: name,
              authorized: () => this.companyWakeReady && current(),
              request: async () => {
                throw new PlanMoveError('An escalation agent cannot start or replay a session', 403);
              },
            },
            owner
          ),
      }),
    });
    this.workerViewerReconnect = new WorkerViewerReconnect({
      company: this.companyService,
      session: id => this.sessions.get(id),
      ready: () => this.companyWakeReady,
      providerHealthy: employee => this.workerProviderHealth?.read(employee)?.state === 'healthy',
      diagnosticViewer: () => !!process.env.REVERIE_WORKER_VIEWER_SOCKET,
      diagnosticMoveGuard: (id, owner) => planMoves.viewerInspectionGuard(id, owner),
      ...(dockerRuntime ? {
        dockerReconnect: (employee: import('../company-types.js').CompanyEmployee, admitted: () => boolean,
          revalidate?: () => Promise<boolean>) => dockerRuntime.reconnectViewer(employee.id,
          {sessionId: employee.sessionId, sessionGeneration: employee.sessionGeneration}, employee.owner, admitted, revalidate),
      } : {}),
      moveGuard: id => {
        const employee = this.companyService.registeredEmployees().find(row => row.id === id);
        return planMoves.viewerReconnectGuard(id, employee ? { owner: employee.owner, sessionId: employee.sessionId,
          executor: planMoveExecutor({ ...planMoveRuntime, authorized: () => this.companyWakeReady,
            request: async () => { throw new PlanMoveError('Viewer repair cannot launch or replay a move', 403); } }, employee.owner),
        } : undefined);
      },
      pause: id => this.chatroomService.delivery.pauseForMigration(id),
      publish: session => {
        this._persistSessionStateNow(session);
        this.broadcast(SseEvent.SessionUpdated, { session: this.getSessionStateWithRespawn(session) });
      },
    });
    const recoveryAuthentication = new WorkerRecoveryAuthentication(getDataDir(),
      () => this.companyService.registeredEmployees(), provisioning?.nonce.flockExecutable);
    recoveryAuthentication.register(this.app);
    const employeeRecovery = new EmployeeRecoveryService(this.companyService, ownerAuth,
      process.env.REVERIE_WORKER_SOCKET, planMoves, serviceAuthorization, recoveryAuthentication);
    registerEmployeeRecoveryRoutes(this.app, employeeRecovery);
    this.app.addHook('onClose', async () => employeeRecovery.close());
    if (this.mux instanceof TmuxManager) {
      this.muxMetadataPublisher = serviceAuthorization
        ? new OfficeScopedActionPublisher(serviceAuthorization, recoveryAuthentication, ownerAuth) : undefined;
      this.muxMetadataService = new MuxMetadataReconciliationService(this.mux, this.companyService,
        verifiedOwner, this.muxMetadataPublisher);
      registerMuxMetadataReconciliation(this.app, this.muxMetadataService);
    }
    registerWorkerViewerReconnect(this.app, this.workerViewerReconnect, verifiedOwner, recoveryAuthentication);
    const capturePlanMove = (request: FastifyRequest) =>
      planMoveExecutor(
        {
          ...requestPlanRuntime(request),
          authorized: () => authenticatedPlanMover(request, ctx.authSessions, ownerAuth),
          request: async (method, url, payload) => {
            if (!authenticatedPlanMover(request, ctx.authSessions, ownerAuth))
              throw new PlanMoveError('The owner sign-in expired', 403);
            const result = await this.app.inject({
              method,
              url,
              headers: {
                cookie: request.headers.cookie ?? '',
                host: request.headers.host ?? '',
                origin: String(request.headers.origin ?? ''),
                ...(payload === undefined ? {} : { 'content-type': 'application/json' }),
              },
              ...(payload === undefined ? {} : { payload: JSON.stringify(payload) }),
            });
            return planMoveSessionResponse(result.statusCode, result.json());
          },
        },
        ownerFor(request)
      );
    const fleetResources = new FleetResourcesService(this.companyService, ownerAuth, process.env.REVERIE_WORKER_SOCKET, {
        wakeEmployee: (id, options) => this.companyWake.wakeOne(id, options),
        refreshHealth: async () => {
          if (!this.workerProviderHealth) throw new Error('Native employee health is unavailable');
          await this.workerProviderHealth.refresh();
        },
        providerHealth: (employee) => this.workerProviderHealth?.read(employee),
        observeUninstalledPool: () => laptopPower('pool-recovery-status'),
    }, dataPath('fleet-setup-recovery.json'), dataPath('fleet-migration-operations.json'));
    registerFleetResourceRoutes(this.app, verifiedOwner, fleetResources);
    this.app.addHook('onClose', async () => fleetResources.close());
    const employeeResources = new EmployeeResourcesService(this.companyService, ownerAuth, process.env.REVERIE_WORKER_SOCKET);
    registerEmployeeResourceRoutes(this.app, verifiedOwner, employeeResources);
    this.app.addHook('onClose', async () => employeeResources.close());
    const poolInstallation = new PoolInstallationController(ownerAuth, process.env.REVERIE_WORKER_SOCKET);
    registerPoolInstallationRoutes(this.app, poolInstallation);
    this.app.addHook('onClose', async () => poolInstallation.close());
    if (this.resourceReplacementEnabled === true) {
      const resources = new ResourceReplacementController(this.app, ownerAuth, this.companyService,
        this.planService, this.chatroomService, planMoves, planMoveStore, ctx, this.mux,
        process.env.REVERIE_WORKER_SOCKET);
      registerResourceReplacementRoutes(this.app, resources);
      this.app.addHook('onClose', async () => resources.close());
    }
    const availablePlanTarget = async (target: string) => {
      const account = await this.planService.account(target);
      if (!account) throw new PlanMoveError('Choose an available destination plan');
      const row = (await this.planService.rows()).accounts.find((item) => item.id === target);
      if (!row?.signedIn) throw new PlanMoveError('Sign in to the destination plan before moving an expert');
      return { mode: planMoveHarness(account) };
    };
    registerPlanFallbackRoutes(this.app, verifiedOwner, () => this.planFallback, (owner) =>
      planFallbackGranted(this.companyService.view(owner).settings));
    registerPlanMoveRoutes(
      this.app,
      planMoves,
      ctx,
      ownerAuth,
      capturePlanMove,
      async (target) => (await availablePlanTarget(target)).mode,
      request => {
        const caller = callerOf(request, { service: ownerAuth, ctx });
        return caller.kind === 'agent' && request.headers['x-reverie-parent-session'] === caller.session
          ? ownPlanRecovery(request, requestPlanRuntime(request)) : undefined;
      },
      async (request, input) => {
        let authority;
        try { authority = await recoveryAuthentication.authenticate(request); } catch { return undefined; }
        return agentPlanRequestExecution(request, input, requestPlanRuntime(request), async (method, url, payload) => {
          const result = await this.app.inject({ method, url, headers: {
            ...(request.headers.authorization ? { authorization: request.headers.authorization } : {}),
            'x-reverie-parent-session': input.sessionId,
            ...(payload === undefined ? {} : { 'content-type': 'application/json' }),
          }, ...(payload === undefined ? {} : { payload: JSON.stringify(payload) }) });
          const body = result.json();
          if (result.statusCode >= 400 || body?.success === false)
            throw new PlanMoveError(body?.error ?? 'The delegated migration request was refused', result.statusCode >= 400 ? result.statusCode : 409);
          return body;
        }, authority);
      },
      async (request, employeeId) => {
        try {
          const authority = await recoveryAuthentication.authenticate(request);
          return agentPlanJournalRecovery(authority, employeeId, requestPlanRuntime(request));
        } catch { return undefined; }
      },
      async (request, id) => {
        const record = await planMoveStore.dockerRecord(id);
        const proof = await originalPlanRequester(request, id);
        return () => { requireDockerPlanMoveRequesterSource(proof, record.employeeId, record.owner); };
      }
    );
    const planRequestStore = new PlanRequestStore(dataPath('plan-requests.json'));
    const planRequestCapabilities = new PlanRequestCapabilities();
    const planRequests = new PlanMoveRequests({
      load: () => planRequestStore.load(),
      save: (records) => planRequestStore.save(records),
      moves: planMoves,
      binding: (employeeId, owner) =>
        this.companyService.employeeRefs(owner).find((employee) => employee.id === employeeId)?.sessionId,
      validateTarget: async (_snapshot, target) => availablePlanTarget(target),
      capability: {
        write: value => planRequestCapabilities.write(value),
        remove: (sessionId, requestId) => planRequestCapabilities.remove(sessionId, requestId),
      },
      notify: (record, _file, allowed, expiredUnseen) => deliverPlanRequest(record, this.chatroomService, allowed, undefined, {
        workerRouting: planRequestWorkerRouting(record, this.companyService.registeredEmployees()),
        expiredUnseen,
        // Multi-user alerts reach every admin, so an expired request is reported only where one owner holds the plans.
        ownerAlert: (text) => isMultiUserMode() ? undefined
          : sendOwnerAlert(this.pushStore, text, { multiUser: false, title: 'Plan move expired', timeoutMs: 5000 }),
      }),
      audit: entry => this.chatroomService.auditEntry(entry),
    });
    registerPlanRequestRoutes(this.app, planRequests, ctx, ownerAuth, request => ({
      executor: capturePlanMove(request),
      authorized: () => authenticatedPlanMover(request, ctx.authSessions, ownerAuth),
    }), (request, input) => agentPlanRequestExecution(request, input, requestPlanRuntime(request), async (method, url, payload) => {
      const result = await this.app.inject({ method, url, headers: {
        ...(request.headers.authorization ? { authorization: request.headers.authorization } : {}),
        ...(request.headers.cookie ? { cookie: request.headers.cookie } : {}),
        'x-reverie-parent-session': input.sessionId,
        ...(payload === undefined ? {} : { 'content-type': 'application/json' }),
      }, ...(payload === undefined ? {} : { payload: JSON.stringify(payload) }) });
      const body = result.json();
      if (result.statusCode >= 400 || body?.success === false)
        throw new PlanMoveError(body?.error ?? 'The migration session request was refused', result.statusCode >= 400 ? result.statusCode : 409);
      return body;
    }), request => {
      const caller = callerOf(request, { service: ownerAuth, ctx });
      if (caller.kind !== 'agent' || !caller.session || request.headers['x-reverie-parent-session'] !== caller.session) return undefined;
      const current = this.sessions.get(caller.session);
      return current ? { sessionId: caller.session, owner: current.owner } : undefined;
    }, (request,id)=>captureDockerPlanRequestDecision(request,id,this.companyService,planRequests,planRequestCapabilities,()=>{
      if(!dockerRuntime?.current())throw new PlanMoveError('The boxed runtime changed',403);
    }));

    registerWsRoutes(this.app, ctx, () => this.getHostPolicy());
  }

  /**
   * Start a transcript watcher for a session.
   * Creates a new watcher or updates an existing one with the new transcript path.
   */
  private startTranscriptWatcher(sessionId: string, transcriptPath: string): void {
    let watcher = this.transcriptWatchers.get(sessionId);

    if (!watcher) {
      watcher = new TranscriptWatcher();

      // Wire up transcript events to the respawn controller
      watcher.on('transcript:complete', () => {
        const controller = this.respawnControllers.get(sessionId);
        if (controller) {
          controller.signalTranscriptComplete();
        }
        this.broadcast(SseEvent.TranscriptComplete, { sessionId, timestamp: Date.now() });
      });

      watcher.on('transcript:plan_mode', () => {
        const controller = this.respawnControllers.get(sessionId);
        if (controller) {
          controller.signalTranscriptPlanMode();
        }
        this.broadcast(SseEvent.TranscriptPlanMode, { sessionId, timestamp: Date.now() });
      });

      watcher.on('transcript:tool_start', (toolName: string) => {
        this.broadcast(SseEvent.TranscriptToolStart, { sessionId, toolName, timestamp: Date.now() });
      });

      watcher.on('transcript:tool_end', (toolName: string, isError: boolean) => {
        this.broadcast(SseEvent.TranscriptToolEnd, {
          sessionId,
          toolName,
          isError,
          timestamp: Date.now(),
        });
      });

      watcher.on('transcript:error', (error: Error) => {
        console.error(`[Transcript] Error for session ${sessionId}:`, error.message);
      });

      watcher.on('transcript:user_prompt', (text: string) => {
        void this.captureIntentPrompt(sessionId, text);
      });

      this.transcriptWatchers.set(sessionId, watcher);
    }

    // Start or update the watcher with the transcript path
    watcher.updatePath(transcriptPath);
  }

  /**
   * Read My Mind intent capture: fold one transcript user prompt into the
   * case's intent profile (docs/readmymind-plan.md). Opt-in via
   * `readMyMindEnabled` (default OFF) and claude-only; the mode gate is
   * belt-and-braces since only hook-fed sessions have a transcript watcher.
   */
  private async captureIntentPrompt(sessionId: string, text: string): Promise<void> {
    const session = this.sessions.get(sessionId);
    // `mode === 'claude'` directly: the intent profile is fed from Claude's own
    // transcript, so this is a claude question, not a hooks-available one (which
    // `deepseek` now answers yes to).
    if (!session || session.mode !== 'claude') return;
    try {
      const settings = await this.readSettings();
      if (settings.readMyMindEnabled !== true) return;
      intentStore.recordPrompt(session.owner, session.workingDir, sessionId, text);
    } catch (err) {
      console.warn(`[IntentStore] Capture failed for session ${sessionId}:`, err);
    }
  }

  /**
   * Stop the transcript watcher for a session.
   */
  private stopTranscriptWatcher(sessionId: string): void {
    const watcher = this.transcriptWatchers.get(sessionId);
    if (watcher) {
      watcher.removeAllListeners(); // Prevent memory leaks from attached listeners
      watcher.stop();
      this.transcriptWatchers.delete(sessionId);
    }
  }

  /** Debounced wrapper — coalesces rapid persistSessionState calls per session */
  private persistSessionState(session: Session): void {
    if (this.cleaningUp.has(session.id)) return;
    this.persistDeb.schedule(session.id, () => {
      // A same-SID successor is not the original deferred writer.
      if (this.sessions.get(session.id) === session && !this.cleaningUp.has(session.id)) {
        this._persistSessionStateNow(session);
      }
    });
  }

  /**
   * Recovery half of Custom Model Endpoint Profiles: the env values a selection injects
   * are never persisted (they carry the API key), so they are computed again from the
   * endpoint store, through the SAME apply path the route uses. Undefined when the
   * endpoint is gone or the CLI is unregistered: the bookkeeping is still restored so
   * the selection can be cleared, and the pane keeps running on tmux's retained env.
   */
  private async _rebuildCustomModelEnv(
    session: Session,
    saved: CustomModelBookkeeping
  ): Promise<Record<string, string> | undefined> {
    const entry = getCli(session.mode);
    if (!entry) return undefined;
    const endpoint = (await readCustomModelHosts(getDataDir())).find((h) => h.id === saved.endpointId);
    if (!endpoint) {
      console.warn(
        `[WebServer] custom-model endpoint ${saved.endpointId} no longer exists; selection kept for clearing`
      );
      return undefined;
    }
    try {
      return applyCustomModelInjection(
        entry,
        endpoint,
        saved.modelId,
        session.id,
        endpoint.modelContextLengths?.[saved.modelId]
      )?.envOverrides;
    } catch (err) {
      console.warn('[WebServer] Failed to rebuild custom-model env on recovery:', err);
      return undefined;
    }
  }

  /** Persists full session state including respawn config to state.json */
  private _persistSessionStateNow(session: Session): void {
    // See session-manager.updateSessionState: __envOverrides is an internal disk-only
    // field kept off SessionState to avoid leaking via API broadcasts.
    const state = session.toPersistedState();
    const controller = this.respawnControllers.get(session.id);
    if (controller) {
      const config = controller.getConfig();
      const timerInfo = this.respawnTimers.get(session.id);
      const durationMinutes = timerInfo ? Math.round((timerInfo.endAt - timerInfo.startedAt) / 60000) : undefined;
      state.respawnConfig = { ...config, durationMinutes };
      // Use config.enabled instead of controller.state - this way the respawn
      // will be restored on server restart even if it was temporarily stopped
      // due to errors. Intentional stops via /respawn/stop call clearRespawnConfig().
      state.respawnEnabled = config.enabled;
    } else {
      // Don't overwrite respawnConfig if it exists in state - preserve it for restart
      const existingState = this.store.getSession(session.id);
      if (existingState?.respawnConfig) {
        state.respawnConfig = existingState.respawnConfig;
        state.respawnEnabled = existingState.respawnConfig.enabled ?? false;
      } else {
        state.respawnEnabled = false;
      }
    }
    this.store.setSessionFromOwner(session, state, 'authoritative');
    if (session.pid !== null && !session.paneExit && !this.cleaningUp.has(session.id)) {
      void this.companyService
        ?.recordObservedRunning(
          session.id,
          () =>
            this.sessions.get(session.id) === session &&
            !this.cleaningUp.has(session.id) &&
            session.pid !== null &&
            !session.paneExit
        )
        .catch((error) => console.error('[company] could not persist running intent:', getErrorMessage(error)));
    }
  }

  private saveRespawnConfig(sessionId: string, config: RespawnConfig, durationMinutes?: number): void {
    saveRespawnConfig(sessionId, config, this.mux, durationMinutes);
  }

  // Clean up all resources associated with a session
  // Track sessions currently being cleaned up to prevent concurrent cleanup races
  private cleaningUp: Set<string> = new Set();
  /**
   * The subset of {@link cleaningUp} whose tmux session is being KILLED rather
   * than detached. The paste-image guard needs the difference: a detaching
   * session keeps running in tmux and still uses its working directory.
   */
  private killingSessions: Set<string> = new Set();

  private async cleanupSession(sessionId: string, killMux: boolean = true, reason?: string,
    expected?: {session: Session; owner: string | undefined}): Promise<void> {
    const assertCurrent = () => {
      if (expected && (this.sessions.get(sessionId) !== expected.session || expected.session.id !== sessionId
        || expected.session.owner !== expected.owner))
        throw new Error('Candidate cleanup required: original session is no longer current');
    };
    assertCurrent();
    // Capture local transport before intent changes or any await. Native jobs
    // without original-attempt stop authority are retained, never stopped by SID.
    const stopOriginal = expected && expected.session.captureCleanupStop(() => {
      assertCurrent(); return true;
    });
    // Guard against concurrent cleanup of the same session
    if (this.cleaningUp.has(sessionId)) {
      if (expected) throw new Error('Candidate cleanup required: another cleanup is in progress');
      return;
    }
    this.cleaningUp.add(sessionId);
    if (killMux) this.killingSessions.add(sessionId);
    // Refuse a start or attach from here on (Ark0N/Codeman#446): a start that
    // raced this cleanup would launch a CLI in a tmux session whose record is
    // about to be deleted, leaving an orphan the next boot rediscovers.
    const session = this.sessions.get(sessionId);
    session?.markClosing(true);

    try {
      if (killMux) {
        if (expected) await this.companyService?.setDesiredRunning(sessionId, false, () => { stopOriginal!.require(); return true; });
        else await this.companyService?.setDesiredRunning(sessionId, false);
      }
      assertCurrent();
      if (expected) await this._doCleanupSession(sessionId, killMux, reason, true, {assertCurrent, stop: stopOriginal!.stop});
      else await this._doCleanupSession(sessionId, killMux, reason);
    } finally {
      this.cleaningUp.delete(sessionId);
      this.killingSessions.delete(sessionId);
      // A cleanup that failed leaves the session on the board, so it must be
      // startable again.
      if (this.sessions.get(sessionId) === session) session?.markClosing(false);
    }
  }

  private async _doCleanupSession(
    sessionId: string,
    killMux: boolean,
    reason?: string,
    coordinateLayout = true,
    expected?: {assertCurrent: () => void; stop: () => Promise<void>}
  ): Promise<void> {
    expected?.assertCurrent();
    const session = this.sessions.get(sessionId);
    const pinned = session?.pinned === true || this.store.getSession(sessionId)?.pinned === true;
    if (coordinateLayout && session && killMux && !pinned) {
      return this.tabLayouts.runSessionDeletion([{ id: sessionId, owner: session.owner }], () =>
        this._doCleanupSession(sessionId, killMux, reason, false, expected), () => {
          if (expected && this.sessions.has(sessionId))
            throw new Error('Candidate cleanup required: a successor appeared before layout publication');
        });
    }
    // Guarded candidate cleanup stops the original transport before touching any
    // SID-keyed observer state. A stale/unknown stop leaves those records intact.
    if (expected) {
      expected.assertCurrent();
      await expected.stop();
      expected.assertCurrent();
    }
    const lifecycleLog = getLifecycleLog();
    lifecycleLog.log({
      event: killMux ? 'deleted' : 'detached',
      sessionId,
      name: session?.name,
      mode: session?.mode,
      reason: reason || 'unknown',
    });

    // Stop watching @fix_plan.md for this session
    if (session) {
      session.ralphTracker.stopWatchingFixPlan();
    }

    // Custom Model Endpoint Profiles: drop this session's swap-displacement notify flag
    // (see _checkCustomModelSwapDisplacements below) so it can't linger in that Set forever.
    this._customModelDisplacedNotified.delete(sessionId);

    // Kill all subagents spawned by this session (scoped to sessionId to avoid cross-session kills)
    if (session && killMux && !expected) {
      try {
        await subagentWatcher.killSubagentsForSession(session.workingDir, sessionId);
      } catch (err) {
        console.error(`[Server] Failed to kill subagents for session ${sessionId}:`, err);
      }
    }

    // Stop and remove respawn controller - but save config first for restart recovery
    const controller = this.respawnControllers.get(sessionId);
    if (controller) {
      // Save the config BEFORE removing controller, so it can be restored on restart
      const config = controller.getConfig();
      const timerInfo = this.respawnTimers.get(sessionId);
      const durationMinutes = timerInfo ? Math.round((timerInfo.endAt - timerInfo.startedAt) / 60000) : undefined;
      this.saveRespawnConfig(sessionId, config, durationMinutes);

      controller.stop();
      controller.removeAllListeners();
      this.respawnControllers.delete(sessionId);
      // Notify UI that respawn is stopped for this session
      this.broadcast(SseEvent.RespawnStopped, { sessionId, reason: 'session_cleanup' });
    }

    // Clear respawn timer
    const timerInfo = this.respawnTimers.get(sessionId);
    if (timerInfo) {
      clearTimeout(timerInfo.timer);
      this.respawnTimers.delete(sessionId);
    }

    // Clear pending respawn start timer (from restoration grace period)
    const pendingStart = this.pendingRespawnStarts.get(sessionId);
    if (pendingStart) {
      clearTimeout(pendingStart);
      this.pendingRespawnStarts.delete(sessionId);
    }

    // Stop transcript watcher
    this.stopTranscriptWatcher(sessionId);

    // Stop and remove run summary tracker
    const summaryTracker = this.runSummaryTrackers.get(sessionId);
    if (summaryTracker) {
      summaryTracker.recordSessionStopped();
      summaryTracker.stop();
      this.runSummaryTrackers.delete(sessionId);
    }

    // Clear pending persist-debounce timer (prevents stale closure holding session ref)
    this.persistDeb.cancelKey(sessionId);

    // Clear batches, per-session timers, and pending state updates
    this.sse.cleanupSessionBatches(sessionId);

    // Reset Ralph tracker on the session before cleanup
    if (session) {
      session.ralphTracker.fullReset();
    }

    // Clear Ralph state from store
    this.store.removeRalphState(sessionId);

    // Broadcast Ralph cleared to update UI
    this.broadcast(SseEvent.SessionRalphLoopUpdate, {
      sessionId,
      state: {
        enabled: false,
        active: false,
        completionPhrase: null,
        startedAt: null,
        cycleCount: 0,
        maxIterations: null,
        lastActivity: Date.now(),
        elapsedHours: null,
      },
    });
    this.broadcast(SseEvent.SessionRalphTodoUpdate, {
      sessionId,
      todos: [],
      stats: { total: 0, pending: 0, inProgress: 0, completed: 0 },
    });

    // Stop session and remove listeners
    if (session) {
      // Accumulate tokens to global stats before removing session
      // This preserves lifetime usage even after sessions are deleted
      if (killMux && (session.inputTokens > 0 || session.outputTokens > 0 || session.totalCost > 0)) {
        this.store.addToGlobalStats(session.inputTokens, session.outputTokens, session.totalCost);
        // Record to daily stats (for what hasn't been recorded yet via periodic recording)
        const lastRecorded = this.lastRecordedTokens.get(sessionId) || { input: 0, output: 0 };
        const deltaInput = session.inputTokens - lastRecorded.input;
        const deltaOutput = session.outputTokens - lastRecorded.output;
        if (deltaInput > 0 || deltaOutput > 0) {
          this.store.recordDailyUsage(deltaInput, deltaOutput, sessionId);
        }
        this.lastRecordedTokens.delete(sessionId);
        console.log(
          `[Server] Added to global stats: ${session.inputTokens + session.outputTokens} tokens, $${session.totalCost.toFixed(4)} from session ${sessionId}`
        );
      }

      // Explicitly remove stored listeners to break closure references (prevents memory leak)
      const listeners = this.sessionListenerRefs.get(sessionId);
      if (listeners) {
        detachSessionListeners(session, listeners);
        this.sessionListenerRefs.delete(sessionId);
      }

      session.removeAllListeners();
      // Close any active file streams for this session
      fileStreamManager.closeSessionStreams(sessionId);
      // Drop live external attachment registrations for this session
      attachmentRegistry.clearSession(sessionId);
      folderGrants.clearSession(sessionId);
      // Stop watching for images in this session's directory
      imageWatcher.unwatchSession(sessionId);
      // Clean up pasted images directory for this session. The dir belongs to the
      // working directory rather than the session, so it stays while another live
      // session in the same case still uses it (Ark0N/Codeman#446).
      if (
        killMux && !expected &&
        session.workingDir &&
        !pasteImageDirInUseByOtherSession({
          live: this.sessions.values(),
          persisted: Object.entries(this.store.getSessions()).map(([id, record]) => ({
            id,
            workingDir: record.workingDir,
            status: record.status,
          })),
          closingId: sessionId,
          workingDir: session.workingDir,
          killing: this.killingSessions,
        })
      ) {
        // Both upload dirs, the pre-move one too; uploadDirs() lists only real
        // directories that are not the data dir and do not contain it, none for a
        // remote session, and nothing on a workspace whose bounded probe did not
        // answer (pastCap: this acts on one path at the user's request).
        for (const uploadDir of await uploadDirs(session, { pastCap: true })) {
          try {
            await fs.rm(uploadDir, { recursive: true, force: true });
          } catch {
            // Best-effort cleanup
          }
        }
      }
      // Drop the agent skill's preamble cache for this session (seeded at create).
      // killMux only: a detach leaves the session recoverable, and its agent would
      // come back to a loader whose file we deleted.
      if (killMux && !expected) {
        void removeAgentSessionPreamble(sessionId);
        // The per-session custom-model config dir carries the endpoint's API key (pi and
        // omp embed it literally); it must not outlive the session it was written for.
        removeConfigDir(customModelConfigDir(sessionId));
      }
      if (!expected) await session.stop(killMux);
      expected?.assertCurrent();
      this.sessions.delete(sessionId);
      // Only remove from state.json if we're also killing the mux session.
      // When killMux=false (server shutdown), preserve state for recovery.
      if (killMux) {
        this.store.demoteOrRemoveSession(sessionId);
      }
    }

    // Release anything blocked on this session, in the documented order: 'exit'
    // first so an until=exit caller gets its signal, then cancelAll so everyone
    // else resolves with ended:true instead of timing out.
    //
    // The 'exit' here is NOT redundant with the PTY-exit listener: listeners are
    // detached a few lines above, before `session.stop()`, so on a delete the
    // session's own exit event never reaches the registry.
    sessionWaits.notifySignal(sessionId, 'exit');
    sessionWaits.cancelAll(sessionId);
    approvalInbox.resolveForSession(sessionId, 'session_ended');
    // Wake state goes with the session on EVERY cleanup path (delete routes, the cron
    // and admin paths, scheduled-run teardown, error paths) — that is why it lives here
    // rather than in the two delete routes, where it left an entry behind, including up
    // to 4 KB of the user's buffered keystrokes.
    this.remoteWake?.drop(sessionId);

    this.broadcast(SseEvent.SessionDeleted, { id: sessionId });
  }

  private async renderIndexHtml(soloSessionId?: string): Promise<string> {
    // Detached-session windows intentionally skip App Settings during server
    // rendering (their client bootstrap loads the synced name moments later).
    const persistedSettings: Record<string, unknown> = soloSessionId ? {} : await this.readSettings(true);
    const configuredDisplayName =
      typeof persistedSettings.displayName === 'string' ? persistedSettings.displayName.trim() : '';
    const displayName = configuredDisplayName || 'Reverie';
    // Solo renders read no settings; recomputing here would reset the shared
    // push-notification prefix (hostTitle) to the default name.
    if (!soloSessionId) {
      this.windowTitle = `${displayName === 'Reverie' ? 'reverie' : displayName}:${this.titleHostname}`;
    }
    let html = this.indexHtmlTemplate.replace(
      '<title>Reverie</title>',
      `<title>${escapeHtmlText(this.windowTitle)}</title>`
    );
    // Reverse-proxy sub-path support. The template ships `<base href="/">` and all
    // static asset refs are RELATIVE, so pointing the base at the mount prefix
    // rewrites every asset URL for free. `window.__REVERIE_BASE__` gives the
    // frontend the same prefix for the root-absolute URLs it builds at runtime
    // (fetch/SSE/WS), which `<base>` cannot touch. Injected right after `<base>`
    // so it is set before any (deferred) script runs. ONLY when a base is set —
    // at root ('') the template is left byte-identical to the historical output
    // (the frontend reads a missing `__REVERIE_BASE__` as root anyway).
    if (this.basePath) {
      html = html.replace(
        '<base href="/">',
        `<base href="${escapeHtmlText(this.basePath + '/')}">\n  <script>window.__REVERIE_BASE__=${JSON.stringify(this.basePath)};</script>`
      );
    }
    // Cache-bust same-origin module scripts + stylesheets so a normal reload
    // always serves the latest (static assets carry a 1-year immutable cache).
    html = this.cacheBustAssets(html);
    // The conversation shell is injected dynamically rather than referenced in
    // index.html. Version those resources too; browser caches survive restarts.
    const chatAssets = Object.fromEntries(
      ['chat-app.css', 'chat-app.js'].map((name) => {
        const version = this.assetVersion(join(__dirname, 'public', name));
        return [name, version ? `${name}?v=${version}` : name];
      })
    );
    html = html.replace(
      '</head>',
      () => `<script>window.__REVERIE_CHAT_ASSETS__=${JSON.stringify(chatAssets)};</script>\n</head>`
    );
    // Per-user App-Settings flags, read server-side so the page renders in the
    // right initial state on every normal reload (the client apply* functions
    // only run on save). Read FRESH (bypass the 2s cache): a setting toggled
    // moments ago triggers a reload here, and the cached value would render the
    // pre-toggle state (e.g. the gesture bundle wouldn't inject until a 2nd
    // reload). Skipped for solo popups (their header differs).
    const settings: Record<string, unknown> = soloSessionId ? {} : persistedSettings;
    // Multi-monitor header button: carries the `btn-multimonitor--hidden` class
    // in the template by default (App Settings → Display → "Header Displays");
    // reveal by stripping that class when the user enabled it. Matching a unique
    // class token (not user-facing copy) keeps this robust against template edits.
    if (settings.showMultiMonitorButton === true) {
      html = html.replace(' btn-multimonitor--hidden', '');
    }
    // Plan-usage chip: ships hidden (`header-plan-usage--hidden`) and is revealed
    // PER-DEVICE by the client (settings-ui.js applyHeaderVisibilitySettings). It
    // used to be server-revealed from a synced setting, but that leaked the desktop
    // choice onto mobile — display is now per-device only (like the response viewer).
    // Telemetry collection stays server-side, reading `showPlanUsageLimits` fresh
    // from settings.json at every claude session create/respawn (see
    // readPlanUsageTelemetryEnabled in hooks-config.ts) — the same setting this
    // display-visibility check reads, doing double duty.
    // Detached single-session ("solo") window: inject the target session id so
    // the client can enter solo mode even if a (network-first) service worker
    // later serves a cached shell. The client primarily detects solo mode from
    // the /session/:id URL path; this global is a belt-and-suspenders fallback.
    // The id is gated to JSON + <-escaped so it can't break out of the inline
    // <script> (ids are UUIDs in practice, but defense-in-depth is cheap).
    //
    // Every `</head>` injection below passes a replacer FUNCTION, never a
    // replacement STRING: `String.replace` interprets `$&`, `$'`, `` $` `` and
    // `$<n>` inside a string replacement, so a payload carrying `$'` would splice
    // the rest of the document (the whole <body>) into the inline script, past
    // any escaping applied to the payload itself. The custom-model list below
    // carries a user-settable `label` (clis.json), which is the site that made
    // this real; the others follow the same rule so the class of bug stays out.
    if (soloSessionId) {
      const safeId = JSON.stringify(soloSessionId).replace(/</g, '\\u003c');
      html = html.replace('</head>', () => `<script>window.__REVERIE_SOLO__=${safeId};</script>\n</head>`);
    }
    // Gesture-control overlay (Phase 5): dashboard only (not solo popups, which
    // have no tab strip). `REVERIE_GESTURE=1` makes the feature *available* on
    // this instance (it also widens CSP + serves the assets); the per-user
    // `gestureControlEnabled` setting (App Settings → Input, default OFF) is the
    // actual on/off. We expose `__reverieGestureAvailable` so the settings UI can
    // show the toggle only when the feature is available, and inject the bundle
    // (served same-origin from /gesture/, so 'self' covers it) only when enabled.
    // Tool availability (#200/#201): the welcome-screen run buttons, the run-mode
    // dropdown entries and the App Settings "Codex CLI" tab are all offers that a
    // box without the binary cannot keep — picking one spawns a session that
    // errors out immediately. One object answers all three.
    //
    // INJECTED, not fetched per surface. The `/api/<cli>/status` routes exist and
    // stay (they mirror each other and are a fine API surface), but as the source
    // for UI gating they buy nothing: every resolver memoizes its PATH probe on
    // the server, so a fetch is exactly as stale as an injected value, while
    // costing a round trip each time the dropdown opens and leaving the welcome
    // buttons to flicker in after paint. Installing a CLI later needs a server
    // restart either way. Memoized probes also make this cheap per render.
    //
    // Solo popups skip it: no settings modal, no welcome screen, no run menu.
    if (!soloSessionId) {
      const [{ isDeepSeekAvailable }, { isCloudflaredAvailable }, { isGitAvailable }, stockAvailability] =
        await Promise.all([
          import('../utils/deepseek-cli-resolver.js'),
          import('../utils/cloudflared-resolver.js'),
          import('../git-clone.js'),
          // Shared with GET /api/clis so the Settings badge and the Run menu cannot disagree.
          probeStockCliAvailability(),
        ]);
      const available: Record<string, boolean> = {
        ...stockAvailability,
        // `deepseek` above is RUNNABLE (binary + a pane-capable profile). The Add-Profile
        // affordance in the run menu keys off `deepseekBinary` instead, so a user who has
        // the binary but no profile is offered the fix rather than a greyed-out entry.
        deepseekBinary: isDeepSeekAvailable(),
        cloudflared: isCloudflaredAvailable(),
        // Not a run mode: the Add Case → Clone tab is an offer this box cannot
        // keep without git (issue #236), same reasoning as cloudflared above.
        git: isGitAvailable(),
      };
      // A CLI disabled via the registry (docs/cli-enable-disable-plan.md's Settings UI,
      // or a hand-edited clis.json) must read as unavailable here too — `isCliAvailable()`
      // on the frontend is what the welcome screen, the Run-menu dropdown and the mobile
      // overview all gate on, and none of them otherwise know the registry's `enabled`
      // flag exists; without this, disabling a CLI in Settings toggled the row there but
      // left every launch surface still offering it. `git`/`cloudflared` are utility
      // binaries, not CLI registry entries, and `deepseekBinary` is a secondary
      // installed-only flag for the "add a profile" affordance — none of the three are
      // registry ids, so only the nine real SessionMode entries are gated.
      const cliCatalog = listClis().map((entry) => {
        const id = entry.id as string;
        const installed = isCliEntryInstalled(entry, stockAvailability);
        const enabled = entry.enabled;
        available[id] = enabled && installed;
        return {
          ...cliPublicDescriptor(entry),
          available: enabled && installed,
        };
      });
      html = html.replace(
        '</head>',
        () => `<script>window.__reverieCliAvailable=${JSON.stringify(available)};</script>\n</head>`
      );
      // The launch surfaces consume this deliberately small projection rather than
      // carrying a second hand-maintained list of CLI ids. It includes disabled
      // entries so Settings can redraw immediately after a toggle, while each
      // renderer filters on `enabled`/`available` before offering a launch action.
      const cliCatalogJson = escapeScriptJson(JSON.stringify(cliCatalog));
      html = html.replace('</head>', () => `<script>window.__reverieCliCatalog=${cliCatalogJson};</script>\n</head>`);
      // Which run modes the Run-menu picker (docs/custom-model-endpoints-plan.md) may
      // generate an entry for: read generically off the registry's `capabilities`
      // (never an id list here) so a CLI whose customModelInjection lands later shows
      // up in the picker with no frontend change, and one that ships `unsupported`
      // (antigravity, and `shell`'s `kind !== 'agent'`) never does.
      const customModelClis = cliCatalog
        .filter((entry) => entry.enabled && entry.supportsCustomModel)
        .map((entry) => ({ id: entry.id, label: entry.label }));
      // Unlike the boolean-only __reverieCliAvailable above, this payload carries
      // `label`, a string a user's own clis.json can set (CliEntry.label, up to 60
      // chars) — see escapeScriptJson's own doc comment for why that needs escaping
      // and __reverieCliAvailable's booleans never did.
      const customModelClisJson = escapeScriptJson(JSON.stringify(customModelClis));
      html = html.replace(
        '</head>',
        () => `<script>window.__reverieCustomModelClis=${customModelClisJson};</script>\n</head>`
      );
    }
    // How many columns each run mode indents its transcript by, so a copy can drop
    // that much. Read off `capabilities` like the payload above and never as an id
    // list here, so a CLI that declares a gutter later needs no frontend change.
    // Ids and small integers only, no user-settable strings, so JSON.stringify
    // alone is enough (same reasoning as __reverieCliAvailable's booleans).
    //
    // ⚠️ Outside the `if (!soloSessionId)` block above, unlike every other payload
    // here: a detached session window (`/session/:id`) runs a terminal, so Ctrl+C
    // copies there, and an absent map reads as "no session gets a strip". The
    // toggle used to work in the main window and do nothing in the popup on the
    // same device. This needs no availability probe, so it costs a solo window
    // nothing that the run menu's own payloads would have cost it.
    const gutterClis: Record<string, number> = {};
    for (const entry of enabledClis()) {
      const columns = entry.capabilities.transcriptGutter;
      if (typeof columns === 'number') gutterClis[entry.id] = columns;
    }
    html = html.replace(
      '</head>',
      () => `<script>window.__reverieTranscriptGutter=${JSON.stringify(gutterClis)};</script>\n</head>`
    );
    // Which run modes page their own transcript on PageUp/PageDown, for the scroll
    // fallback over a pane with no local history (`_maybePageCliTranscript`). Read off
    // the `transcriptPageKeys` capability, never an id list here, and injected for a
    // solo window too for the same reason as the gutter map: it scrolls a terminal.
    // Ids only, which the registry schema bounds to kebab tokens, so JSON.stringify
    // alone is enough.
    const pageKeyClis = enabledClis()
      .filter((entry) => entry.capabilities.transcriptPageKeys === true)
      .map((entry) => entry.id);
    html = html.replace(
      '</head>',
      () => `<script>window.__reverieTranscriptPageKeys=${JSON.stringify(pageKeyClis)};</script>\n</head>`
    );
    if (!soloSessionId && process.env.REVERIE_GESTURE === '1') {
      html = html.replace('</head>', () => `<script>window.__reverieGestureAvailable=true;</script>\n</head>`);
      if (settings.gestureControlEnabled === true) {
        const v = this.gestureBundleVersion();
        // Relative src so the injected `<base href>` resolves it under the mount
        // prefix (a root-absolute `/gesture/...` would escape a sub-path mount).
        html = html.replace(
          '</head>',
          () => `<script type="module" src="gesture/gesture-reverie.js${v}"></script>\n</head>`
        );
      }
    }
    return html;
  }

  /** Content versions survive reproducible builds whose asset mtimes are all zero.
   * Memoize for one second to avoid rereading assets on each index render. */
  private _assetVersionMemo = new Map<string, { v: string; ts: number }>();
  private assetVersion(absPath: string): string | null {
    const now = Date.now();
    const hit = this._assetVersionMemo.get(absPath);
    if (hit && now - hit.ts < 1000) return hit.v;
    try {
      const v = createHash('sha256').update(readFileSync(absPath)).digest('hex').slice(0, 16);
      this._assetVersionMemo.set(absPath, { v, ts: now });
      return v;
    } catch {
      return null;
    }
  }

  /** Cache-busting query for the gesture bundle: its content digest (memoized, see
   *  assetVersion). The bundle is served from /gesture/ with a 1-year cache, so
   *  without a version that changes on redeploy the browser would keep running a
   *  stale bundle forever. Empty string if the file is missing. */
  private gestureBundleVersion(): string {
    const v = this.assetVersion(join(__dirname, 'public', 'gesture', 'gesture-reverie.js'));
    return v === null ? '' : `?v=${v}`;
  }

  /** Append ?v=<content digest> to every same-origin .js/.css reference in the page so a
   *  normal reload always serves the latest. Reverie's static assets are sent
   *  with `Cache-Control: max-age=1y, immutable` and the script/link tags carry
   *  no version, so without this an edited module (panels-ui.js, styles.css, …)
   *  stays cached until a manual hard refresh. The digest is memoized (1s TTL) so a
   *  changed file is picked up with no server restart. External URLs (have a
   *  `:` scheme), already-versioned refs (have a `?`), and refs with no matching
   *  file on disk are left untouched. */
  private cacheBustAssets(html: string): string {
    const publicDir = join(__dirname, 'public');
    return html.replace(/(\s(?:src|href)=")([^"?:]+\.(?:js|css))(")/g, (full, pre, ref, post) => {
      const v = this.assetVersion(join(publicDir, ref));
      return v === null ? full : `${pre}${ref}?v=${v}${post}`;
    });
  }

  private async setupSessionListeners(session: Session): Promise<void> {
    const current = () => this.sessions.get(session.id) === session && !this.cleaningUp.has(session.id);
    if (!current()) return;
    // Idempotent: the wiring exit handler detaches ALL listeners on every PTY exit
    // (removeSessionListenerRefs), so the re-attach routes (/interactive,
    // /interactive-respawn, /shell) call this again to restore observability
    // (terminal SSE, error/exit broadcasts, the COD-118 respawnBreakerTripped
    // handler). Skip when the refs are still attached to avoid double-wiring.
    if (this.sessionListenerRefs.has(session.id)) return;

    const imagesEnabled = await this.isImageWatcherEnabled();
    if (!current() || this.sessionListenerRefs.has(session.id)) return;

    // Create run summary tracker for this session
    const summaryTracker = new RunSummaryTracker(session.id, session.name);
    this.runSummaryTrackers.set(session.id, summaryTracker);
    summaryTracker.recordSessionStarted(session.mode, session.workingDir);

    // Set working directory for Ralph tracker to auto-load @fix_plan.md (not supported for external CLIs)
    if (!isExternalCliMode(session.mode)) {
      session.ralphTracker.setWorkingDir(session.workingDir);
    }

    // Start watching for new images in this session's working directory (if enabled globally and per-session)
    if (imagesEnabled && session.imageWatcherEnabled) {
      imageWatcher.watchSession(session.id, session.workingDir);
    }

    // Create and attach all listener handlers via dependency injection
    const listeners = createSessionListeners(session, this.buildSessionListenerDeps());
    this.sessionListenerRefs.set(session.id, listeners);
    attachSessionListeners(session, listeners);
  }

  /** Build the deps object for session listener wiring. */
  private buildSessionListenerDeps() {
    return {
      broadcast: this.broadcast.bind(this),
      batchTerminalData: this.batchTerminalData.bind(this),
      batchTaskUpdate: this.batchTaskUpdate.bind(this),
      broadcastSessionStateDebounced: this.broadcastSessionStateDebounced.bind(this),
      sendPushNotifications: this.sendPushNotifications.bind(this),
      persistSessionState: this.persistSessionState.bind(this),
      getSessionStateWithRespawn: this.getSessionStateWithRespawn.bind(this),
      getRunSummaryTracker: (id: string) => this.runSummaryTrackers.get(id),
      stopTranscriptWatcher: this.stopTranscriptWatcher.bind(this),
      cleanupSessionBatches: (id: string) => this.sse.cleanupSessionBatches(id),
      cancelPersistDebounce: (id: string) => this.persistDeb.cancelKey(id),
      removeRunSummaryTracker: (id: string) => {
        const tracker = this.runSummaryTrackers.get(id);
        if (tracker) {
          tracker.recordSessionStopped();
          tracker.stop();
          this.runSummaryTrackers.delete(id);
        }
      },
      removeSessionListenerRefs: (id: string) => {
        const refs = this.sessionListenerRefs.get(id);
        const sess = this.sessions.get(id);
        if (refs && sess) {
          detachSessionListeners(sess, refs);
        }
        this.sessionListenerRefs.delete(id);
      },
      cleanupRespawnOnExit: (id: string) => {
        const controller = this.respawnControllers.get(id);
        if (controller) {
          controller.stop();
          controller.removeAllListeners();
          this.respawnControllers.delete(id);
        }
        const timerInfo = this.respawnTimers.get(id);
        if (timerInfo) {
          clearTimeout(timerInfo.timer);
          this.respawnTimers.delete(id);
        }
      },
      getStore: () => this.store,
      registerAttachment: (id: string, filePath: string, source: 'external' | 'codex-generated') =>
        this.registerAttachment(id, filePath, source),
      updateSessionName: (id: string, name: string) => this.mux.updateSessionName(id, name),
      // Opt-in: the first prompt lands in the tab name, mux-sessions.json, every
      // session:updated broadcast and /api/search, so it is a choice, not a default.
      isAutoNameEnabled: async () => (await this.readSettings()).autoNameSessions === true,
      // The same two paths as the chat backup: a #reverie system line (shown, not typed into
      // members' panes) and an owner push.
      alertFullAccessMissing: (session: Session, data: FullAccessMissing) => {
        const why =
          data.reason === 'no-cli'
            ? `no ${session.mode} process was found under pane pid ${data.pid}`
            : `pane pid ${data.pid} lacks ${data.missing.join(' ')}`;
        const text = `${session.name || session.id} started without full access: ${why}. Check its permissions before relying on it.`;
        void sendOwnerAlert(this.pushStore, text, {
          multiUser: isMultiUserMode(),
          timeoutMs: 5000,
          title: 'Full access missing',
        });
        const room = fullAccessAlertRoom(this.chatroomService?.rooms() ?? [], session.owner);
        if (!room) {
          console.error(
            `[full-access] no #reverie room of owner ${session.owner ?? '(single-user)'} to post to: ${text}`
          );
          return;
        }
        this.chatroomService.post(room.id, { kind: 'system', name: 'full access' }, text, 'all', { deliver: false });
      },
    };
  }

  /**
   * Register a terminal-requested external file as a live attachment and
   * broadcast it. Triggered by the session's `attachmentRequested` event
   * (reverie://attach magic links). Because terminal output is
   * attacker-influenceable (a prompt-injected session can print an arbitrary
   * `reverie://attach?path=` link), the scanned path is FORCE-confined to the
   * session workspace — passive magic links can't expose arbitrary host files.
   * Deliberate cross-workspace attachment goes through the explicit,
   * Origin-guarded `POST /attachments` route (and `reverie attach`, which POSTs
   * directly inside a managed session). Codex-mode `Saved to:` requests
   * (`source: 'codex-generated'`) instead go through
   * registerGeneratedArtifactAttachment, which stays force-confined unless the
   * realpath-resolved target is inside the workspace or a home-anchored
   * `~/.codex*` generated-artifact directory. Registration also enforces the
   * COD-53 blocklist as defense-in-depth.
   */
  private async registerAttachment(
    sessionId: string,
    filePath: string,
    source: 'external' | 'codex-generated'
  ): Promise<void> {
    const session = this.sessions.get(sessionId);
    if (!session) return;
    const event =
      source === 'codex-generated'
        ? await registerGeneratedArtifactAttachment({
            sessionId,
            filePath,
            sessionWorkingDir: session.workingDir,
            remote: session.remote,
          })
        : await registerExternalAttachment(sessionId, filePath, {
            sessionWorkingDir: session.workingDir,
            forceWorkspaceConfinement: true,
            remote: session.remote,
          });
    const record = attachmentRegistry.get(sessionId, event.attachmentId);
    if (record) {
      session.upsertAttachmentHistory(
        buildExternalAttachmentHistoryItem({
          sessionId,
          externalPath: record.filePath,
          fileName: record.fileName,
          extension: record.extension,
          size: record.size,
          mtimeMs: record.mtimeMs,
          timestamp: event.timestamp,
        })
      );
      this.persistSessionState(session);
    }
    this.broadcast(SseEvent.AttachmentDetected, event);
  }

  private setupRespawnListeners(sessionId: string, controller: RespawnController): void {
    wireRespawnListeners(sessionId, controller, this.buildRespawnWiringDeps());
  }

  private setupTimedRespawn(sessionId: string, durationMinutes: number): void {
    setupTimedRespawn(sessionId, durationMinutes, this.buildRespawnWiringDeps());
  }

  private restoreRespawnController(session: Session, config: PersistedRespawnConfig, source: string): void {
    restoreRespawnController(session, config, source, this.buildRespawnWiringDeps());
  }

  private buildRespawnWiringDeps(): RespawnWiringDeps {
    return {
      broadcast: this.broadcast.bind(this),
      sendPushNotifications: this.sendPushNotifications.bind(this),
      persistSessionState: this.persistSessionState.bind(this),
      getSession: (id) => this.sessions.get(id),
      sessionExists: (id) => this.sessions.has(id),
      getRunSummaryTracker: (id) => this.runSummaryTrackers.get(id),
      getRespawnControllers: () => this.respawnControllers,
      getRespawnTimers: () => this.respawnTimers,
      getPendingRespawnStarts: () => this.pendingRespawnStarts,
      teamWatcher: this.teamWatcher,
      serverStartTime: this.serverStartTime,
      respawnRestoreGracePeriodMs: 2 * 60 * 1000,
      mux: this.mux,
    };
  }

  // Helper to get custom CLAUDE.md template path from settings
  private async getDefaultClaudeMdPath(): Promise<string | undefined> {
    const settingsPath = dataPath('settings.json');

    try {
      const content = await fs.readFile(settingsPath, 'utf-8');
      const settings = JSON.parse(content);
      if (settings.defaultClaudeMdPath) {
        return settings.defaultClaudeMdPath;
      }
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'ENOENT') {
        console.error('Failed to read settings:', err);
      }
    }
    return undefined;
  }

  // Read ~/.reverie/settings.json once and return the parsed object.
  // Cached for 2s to avoid redundant reads during session creation bursts.
  // The settings PUT route writes the file without invalidating this cache, so
  // callers that must observe a just-saved value (e.g. renderIndexHtml on a
  // post-save reload) pass forceFresh=true to bypass the cache.
  private _settingsCache: { data: Record<string, unknown>; ts: number } | null = null;
  private async readSettings(forceFresh = false): Promise<Record<string, unknown>> {
    const now = Date.now();
    if (!forceFresh && this._settingsCache && now - this._settingsCache.ts < 2000) {
      return this._settingsCache.data;
    }
    const settingsPath = dataPath('settings.json');
    try {
      const content = await fs.readFile(settingsPath, 'utf-8');
      const data = JSON.parse(content) as Record<string, unknown>;
      this._settingsCache = { data, ts: now };
      return data;
    } catch {
      return {};
    }
  }

  // Helper to get global Nice priority config from settings
  private async getGlobalNiceConfig(): Promise<NiceConfig | undefined> {
    const settings = await this.readSettings();
    const nice = settings.nice as { enabled?: boolean; niceValue?: number } | undefined;
    if (nice && nice.enabled) {
      return {
        enabled: nice.enabled ?? false,
        niceValue: nice.niceValue ?? DEFAULT_NICE_CONFIG.niceValue,
      };
    }
    return undefined;
  }

  // Helper to get Claude CLI startup mode from settings
  private async getClaudeModeConfig(): Promise<{ claudeMode?: ClaudeMode; allowedTools?: string }> {
    const settings = await this.readSettings();
    const claudeMode = settings.claudeMode as string | undefined;
    const allowedTools = settings.allowedTools as string | undefined;
    // Only return valid modes
    if (
      claudeMode === 'dangerously-skip-permissions' ||
      claudeMode === 'auto' ||
      claudeMode === 'normal' ||
      claudeMode === 'allowedTools'
    ) {
      return { claudeMode, allowedTools };
    }
    return {};
  }

  // Resolve the bounds-clamped terminal-history config from settings.json.
  private async getTerminalHistoryConfig() {
    const settings = await this.readSettings();
    return resolveTerminalHistoryConfig(settings);
  }

  // Whether the Reverie agent skill is injected into cases on Claude session create
  // (synced `agentSkillEnabled` setting, default OFF; docs/agent-control-plan.md §2).
  private async getAgentSkillEnabled(): Promise<boolean> {
    const settings = await this.readSettings();
    return settings.agentSkillEnabled === true;
  }

  // Whether a Claude session installs Reverie's hooks block into its workspace
  // (synced `workspaceHooksEnabled` setting). Default ON — an absent key means a
  // user who has never seen this setting, and OFF for them would mean no tab
  // alerts, no Approvals Inbox and no respawn idle signals in every workspace
  // Reverie did not scaffold itself.
  private async getWorkspaceHooksEnabled(): Promise<boolean> {
    const settings = await this.readSettings();
    return settings.workspaceHooksEnabled !== false;
  }

  /**
   * Read My Mind predictor model (docs/readmymind-plan.md): `readMyMindModel`
   * setting, defaulting to the AI-checker opus model. Prediction quality is
   * the product and runs only on an explicit press, so the cost profile is
   * nothing like the idle checker's.
   */
  private async getReadMyMindModel(): Promise<string> {
    const settings = await this.readSettings();
    const model = typeof settings.readMyMindModel === 'string' ? settings.readMyMindModel.trim() : '';
    return model || AI_CHECK_MODEL;
  }

  // Helper to get model configuration from settings
  private async getModelConfig(): Promise<{
    defaultModel?: string;
    agentTypeOverrides?: Record<string, string>;
  } | null> {
    const settings = await this.readSettings();
    return (
      (settings.modelConfig as {
        defaultModel?: string;
        agentTypeOverrides?: Record<string, string>;
      }) || null
    );
  }

  private async startScheduledRun(
    prompt: string,
    workingDir: string,
    durationMinutes: number,
    owner?: string
  ): Promise<ScheduledRun> {
    const id = uuidv4();
    const now = Date.now();

    const run: ScheduledRun = {
      id,
      prompt,
      workingDir,
      durationMinutes,
      startedAt: now,
      endAt: now + durationMinutes * 60 * 1000,
      status: 'running',
      sessionId: null,
      completedTasks: 0,
      totalCost: 0,
      logs: [`[${new Date().toISOString()}] Scheduled run started`],
      // Multi-user: stamp the requesting user so the spawned Session is owned +
      // permission-downgraded, and list/delete stay owner-scoped.
      owner,
    };

    this.scheduledRuns.set(id, run);
    this.broadcast(SseEvent.ScheduledCreated, run);

    // Start the run loop (fire-and-forget with error handling)
    this.runScheduledLoop(id).catch((err) => {
      console.error(`[WebServer] Scheduled run ${id} failed:`, err);
      const failedRun = this.scheduledRuns.get(id);
      if (failedRun && failedRun.status === 'running') {
        failedRun.status = 'stopped';
        failedRun.logs.push(`[${new Date().toISOString()}] Error: ${getErrorMessage(err)}`);
        this.broadcast(SseEvent.ScheduledStopped, { id, reason: 'error' });
      }
    });

    return run;
  }

  private async runScheduledLoop(runId: string): Promise<void> {
    const run = this.scheduledRuns.get(runId);
    if (!run || run.status !== 'running') return;

    const addLog = (msg: string) => {
      run.logs.push(`[${new Date().toISOString()}] ${msg}`);
      this.broadcast(SseEvent.ScheduledLog, { id: runId, log: run.logs[run.logs.length - 1] });
    };

    while (Date.now() < run.endAt && run.status === 'running') {
      // Check session limit before creating new session
      if (this.sessions.size >= MAX_CONCURRENT_SESSIONS) {
        addLog(`Waiting: maximum concurrent sessions (${MAX_CONCURRENT_SESSIONS}) reached`);
        await new Promise((r) => setTimeout(r, SESSION_LIMIT_WAIT_MS));
        continue;
      }

      let session: Session | null = null;
      try {
        // Workspace hooks for this iteration's session — legacy scheduled runs are
        // always claude-mode and always local, and used to bypass the shared decision
        // entirely: a scheduled run firing in a linked case that never had an
        // interactive session ran hook-blind (see applyWorkspaceHooks in hooks-config;
        // it reads the `workspaceHooksEnabled` setting itself, skips a vanished
        // workingDir, and swallows failures — a run must never fail on hooks).
        await applyWorkspaceHooks(run.workingDir);

        // Create a session for this iteration.
        if (isMultiUserMode()) {
          // §6.3: resolve the permission mode with the RUN OWNER (a non-granted user
          // must not regain --dangerously-skip-permissions here) and stamp the owner so
          // list/delete stay scoped. owner + mode + allowedTools mirror quick-start.
          const scheduledClaudeCfg = await this.getClaudeModeConfig();
          session = new Session({
            workingDir: run.workingDir,
            owner: run.owner,
            claudeMode: await resolveClaudeModeForUsername(scheduledClaudeCfg.claudeMode, run.owner),
            allowedTools: scheduledClaudeCfg.allowedTools,
          });
        } else {
          // Single-user: build EXACTLY as master (bare workingDir → Session's default
          // mode) so the flag-off path stays byte-identical.
          session = new Session({ workingDir: run.workingDir });
        }
        await this.registerSessionWithLayout(session);
        this.store.incrementSessionsCreated();
        this.persistSessionState(session);
        await this.setupSessionListeners(session);
        run.sessionId = session.id;

        addLog(`Starting task iteration with session ${session.id.slice(0, 8)}`);
        this.broadcast(SseEvent.ScheduledUpdated, run);

        // Run the prompt
        const timeRemaining = Math.round((run.endAt - Date.now()) / 60000);
        const enhancedPrompt = `${run.prompt}\n\nNote: You have approximately ${timeRemaining} minutes remaining in this scheduled run. Work efficiently.`;

        const result = await session.runPrompt(enhancedPrompt);
        run.completedTasks++;
        run.totalCost += result.cost;

        addLog(`Task completed. Cost: $${result.cost.toFixed(4)}. Total tasks: ${run.completedTasks}`);
        this.broadcast(SseEvent.ScheduledUpdated, run);

        // Clean up the session after iteration to prevent memory leaks
        await this.cleanupSession(session.id, true, 'scheduled_run');
        run.sessionId = null;

        // Small pause between iterations
        await new Promise((r) => setTimeout(r, ITERATION_PAUSE_MS));
      } catch (err) {
        addLog(`Error: ${getErrorMessage(err)}`);
        this.broadcast(SseEvent.ScheduledUpdated, run);

        // Clean up the session on error too
        if (session) {
          try {
            await this.cleanupSession(session.id, true, 'scheduled_run_error');
          } catch {
            // Ignore cleanup errors
          }
          run.sessionId = null;
        }

        // Continue despite errors
        await new Promise((r) => setTimeout(r, SESSION_LIMIT_WAIT_MS));
      }
    }

    if (run.status === 'running') {
      run.status = 'completed';
      addLog(`Scheduled run completed. Total tasks: ${run.completedTasks}, Total cost: $${run.totalCost.toFixed(4)}`);
    }

    this.broadcast(SseEvent.ScheduledCompleted, run);
  }

  private async stopScheduledRun(id: string): Promise<void> {
    const run = this.scheduledRuns.get(id);
    if (!run) return;

    run.status = 'stopped';
    run.logs.push(`[${new Date().toISOString()}] Run stopped by user`);

    // Use cleanupSession for proper resource cleanup (listeners, respawn, etc.)
    if (run.sessionId && this.sessions.has(run.sessionId)) {
      await this.cleanupSession(run.sessionId, true, 'scheduled_run_stopped');
      run.sessionId = null;
    }

    this.broadcast(SseEvent.ScheduledStopped, run);
  }

  /**
   * Get session state with respawn controller info included.
   * Use this for session:updated broadcasts to preserve respawn state on the frontend.
   */
  private getSessionStateWithRespawn(session: Session) {
    const controller = this.respawnControllers.get(session.id);
    return {
      ...session.toLightDetailedState(),
      providerHealth: this.workerProviderHealth?.read(session.id, { owner: session.owner }),
      viewerHealth: viewerHealth(session),
      respawnEnabled: controller?.getConfig()?.enabled ?? false,
      respawnConfig: controller?.getConfig() ?? null,
      respawn: controller?.getStatus() ?? null,
      // Replaced by its successor after a plan switch: the page keeps it out of every tab list (the chat's "Retired sessions" has it).
      ...(this.chatroomService?.isRetired(session.id) ? { retired: true } : {}),
    };
  }

  /**
   * Get lightweight session state for SSE init - excludes full terminal buffers
   * to prevent browser freezes on SSE reconnect. Full buffers are fetched
   * on-demand when switching tabs via /api/sessions/:id/buffer
   */
  private getLightSessionsState() {
    const now = Date.now();
    if (this.cachedSessionsList && now - this.cachedSessionsList.timestamp < SESSIONS_LIST_CACHE_TTL) {
      return this.cachedSessionsList.data;
    }
    // getSessionStateWithRespawn already uses toLightDetailedState() which
    // excludes terminalBuffer and textOutput — no extra stripping needed
    const data = Array.from(this.sessions.values()).map((s) => this.getSessionStateWithRespawn(s));
    this.cachedSessionsList = { data, timestamp: now };
    return data;
  }

  // Clean up old completed scheduled runs
  private cleanupScheduledRuns(): void {
    const now = Date.now();
    const toDelete: string[] = [];

    for (const [id, run] of this.scheduledRuns) {
      // Only clean up completed, failed, or stopped runs
      if (run.status !== 'running') {
        const age = now - (run.endAt || run.startedAt);
        if (age > SCHEDULED_RUN_MAX_AGE) {
          toDelete.push(id);
        }
      }
    }

    for (const id of toDelete) {
      this.scheduledRuns.delete(id);
      this.broadcast(SseEvent.ScheduledDeleted, { id });
    }

    if (toDelete.length > 0) {
      console.log(`[Server] Cleaned up ${toDelete.length} old scheduled run(s)`);
    }
  }

  /**
   * Cleans up stale sessions from state file that don't have active sessions.
   * Called on startup and can be called via API endpoint.
   * @returns Number of sessions cleaned up
   */
  private async cleanupStaleSessions(): Promise<number> {
    const activeSessionIds = new Set(this.sessions.keys());
    for (const employee of this.companyService?.registeredEmployees() ?? []) {
      // Stopped employees still own their saved native launch settings.
      activeSessionIds.add(employee.sessionId);
    }
    const result = await this.tabLayouts.runStaleSessionCleanup(activeSessionIds, (ids) =>
      this.store.cleanupSessionsByIds(ids)
    );
    const lifecycleLog = getLifecycleLog();
    for (const s of result.cleaned) {
      lifecycleLog.log({ event: 'stale_cleaned', sessionId: s.id, name: s.name });
    }
    return result.count;
  }

  /** Load an optional store under `hold`: never throws; a store that cannot be loaded holds only its feature. */
  private async holdStore(hold: StoreHold): Promise<boolean> {
    this.storeHolds.push(hold);
    return hold.attempt();
  }

  private async heldStore(hold: StoreHold): Promise<StoreHold> {
    await this.holdStore(hold);
    return hold;
  }

  /**
   * Get lightweight state for SSE init - excludes full terminal buffers
   * to prevent browser freezes. Terminal buffers are fetched on-demand.
   */
  private getLightState(identity?: import('../types/user.js').AuthUser) {
    const base = { ...this.computeLightState(), statePublication: this.store.getStatePublicationStatus(),
      // Optional stores that could not be loaded: what each holds, why, and when it is tried again.
      heldStores: heldStores(),
      muxMetadataPublication: this.mux instanceof TmuxManager ? this.mux.getMuxMetadataPublicationStatus()
        : { version: 1, kind: 'unsupported' },
      versionBackup: versionBackupFailure() ?? null };
    // Multi-user: filter the shared cached blob per connection identity (the plan's
    // "filter AFTER the cache" approach). No-op for admins / single-user.
    if (isMultiUserMode() && identity && identity.role !== 'admin') {
      return this.filterLightStateForUser(base, identity.username);
    }
    return base;
  }

  /** Shallow-filter the light-state blob to what a non-admin user may see. */
  private filterLightStateForUser(base: Record<string, unknown>, username: string): Record<string, unknown> {
    const authoritativeOwners = new Map<string, string | undefined>();
    for (const [id, session] of Object.entries(this.store.getSessions())) authoritativeOwners.set(id, session.owner);
    for (const [id, session] of this.sessions) authoritativeOwners.set(id, session.owner);
    const ownedIds = new Set([...authoritativeOwners].filter(([, owner]) => owner === username).map(([id]) => id));
    const ownedClaudeIds = new Set<string>();
    for (const s of this.sessions.values()) {
      if (s.owner === username) {
        if (s.claudeSessionId) ownedClaudeIds.add(s.claudeSessionId);
      }
    }
    const sessions = Array.isArray(base.sessions)
      ? (base.sessions as Array<{ owner?: string }>).filter((s) => s.owner === username)
      : base.sessions;
    const respawnStatus: Record<string, unknown> = {};
    for (const [id, v] of Object.entries((base.respawnStatus as Record<string, unknown>) ?? {})) {
      if (ownedIds.has(id)) respawnStatus[id] = v;
    }
    const bySession = (arr: unknown, key: 'sessionId' | 'sessionUuid') =>
      Array.isArray(arr)
        ? (arr as Array<Record<string, unknown>>).filter((x) => ownedClaudeIds.has(String(x[key])))
        : arr;
    const filtered: Record<string, unknown> = {
      ...base,
      // Which features are held, never why: the reasons name files and carry error text.
      heldStores: heldFeatures((base.heldStores as HeldStoreStatus[] | undefined) ?? []),
      sessions,
      sessionOrder: Array.isArray(base.sessionOrder)
        ? (base.sessionOrder as string[]).filter((id) => ownedIds.has(id))
        : [],
      respawnStatus,
      scheduledRuns: [], // legacy ScheduledRun has no owner yet → admin-only
      subagents: bySession(base.subagents, 'sessionId'),
      workflowRuns: bySession(base.workflowRuns, 'sessionUuid'),
      planUsage: null, // host-plan telemetry is admin-only
    };
    // #29: globalStats is a machine-wide aggregate (all users' tokens/cost + active
    // count) with no per-user attribution — never expose it to a non-admin. The
    // header falls back to per-active-session totals when it is absent.
    delete filtered.globalStats;
    delete filtered.versionBackup;
    return filtered;
  }

  private computeLightState() {
    const now = Date.now();
    if (this.cachedLightState && now - this.cachedLightState.timestamp < WebServer.LIGHT_STATE_CACHE_TTL_MS) {
      return this.cachedLightState.data;
    }

    const respawnStatus: Record<string, ReturnType<RespawnController['getStatus']>> = {};
    for (const [sessionId, controller] of this.respawnControllers) {
      respawnStatus[sessionId] = controller.getStatus();
    }

    const activeSessionTokens: Record<string, { inputTokens?: number; outputTokens?: number; totalCost?: number }> = {};
    for (const [sessionId, session] of this.sessions) {
      activeSessionTokens[sessionId] = {
        inputTokens: session.inputTokens,
        outputTokens: session.outputTokens,
        totalCost: session.totalCost,
      };
    }

    const result = {
      version: APP_VERSION,
      buildId: this.frontendBuildId,
      sessions: this.getLightSessionsState(),
      sessionOrder: this.store.getSessionOrder(),
      scheduledRuns: Array.from(this.scheduledRuns.values()),
      respawnStatus,
      globalStats: this.store.getAggregateStats(activeSessionTokens),
      subagents: subagentWatcher.getRecentSubagents(15), // 15 min to avoid stale agents
      workflowRuns: workflowRunWatcher.getAllRunSummaries(), // ultracode run summaries (no agents[]) for the LEFT list
      timestamp: now,
      inputCjkForm: process.env.INPUT_CJK_FORM?.toUpperCase() === 'ON',
      planUsage: getLatestPlanUsage(), // last-known plan-usage telemetry, for the header chip on fresh load
    };

    this.cachedLightState = { data: result, timestamp: now };
    return result;
  }

  // ========== SSE Delegates (SseStreamManager) ==========

  private broadcast(event: string, data: unknown): void {
    // Invalidate caches on structural changes (creation/deletion)
    if (event === SseEvent.SessionCreated || event === SseEvent.SessionDeleted) {
      this.cachedLightState = null;
      this.cachedSessionsList = null;
    }
    // Multi-user: derive an ownership routing hint so an event only reaches the
    // clients entitled to it (no-op in single-user — hint stays undefined).
    this.sse.broadcast(event, data, isMultiUserMode() ? this.deriveSseHint(event, data) : undefined);
  }

  /**
   * Map an SSE event + payload to a routing hint (multi-user). Session-scoped
   * families resolve the owner from a sessionId in the payload (fail closed if it
   * can't be resolved); machine-level families are admin-only; host-plan telemetry
   * is admin-only; everything else stays global. Default is fail-closed for the
   * session-scoped prefixes so a missed field starves rather than leaks.
   */
  private deriveSseHint(event: string, data: unknown): import('./sse-stream-manager.js').SseRoutingHint | undefined {
    // Machine-level / host-wide: admins only.
    if (
      event.startsWith('docker:') ||
      event.startsWith('tunnel:') ||
      event.startsWith('update:') ||
      event.startsWith('system:') ||
      event.startsWith('cron:') ||
      event === SseEvent.SessionStatusTelemetry
    ) {
      return { adminOnly: true };
    }
    // Layout payloads contain only trusted routing metadata. Route them to that
    // exact owner plus admins, never by resolving a client-supplied ref.
    if (event.startsWith('tab:')) {
      return deriveTabLayoutSseHint(data);
    }
    // Saved-webview invalidations carry the trusted resource owner. Route them to
    // that owner (plus admins), so an admin editing a user's web tab notifies the
    // user, and no other user learns the ids of someone else's web tabs.
    if (event.startsWith('webview:')) {
      return deriveWebviewSseHint(data);
    }
    // Chatroom payloads carry the room's trusted owner (stamped by ChatroomService).
    if (event.startsWith('chatroom:')) {
      return deriveWebviewSseHint(data);
    }
    // Session-scoped families: resolve the owner from the payload's session id.
    const SESSION_PREFIXES = [
      'session:',
      'ralph:',
      'respawn:',
      'subagent:',
      'workflow:',
      'attachment:',
      'task:',
      'mux:',
      'transcript:',
      'plan:',
      'orchestrator:',
      'hook:',
      'approval:',
      'image:',
      'scheduled:',
      'team:',
      'case:',
      'remote:',
      'custom-model:',
    ];
    if (SESSION_PREFIXES.some((p) => event.startsWith(p))) {
      const d = (data ?? {}) as { sessionId?: string; id?: string; session?: { id?: string }; username?: string };
      const sessionId = d.sessionId ?? d.id ?? d.session?.id;
      const owner = sessionId ? this.sessions.get(sessionId)?.owner : undefined;
      // `remote:hostWaking` / `remote:hostWakeFailed` for a create/attach wake have no
      // session yet (nothing exists until the host is up), so the registry names the
      // requesting user instead; the payload carries `hostId`/`label`, which non-admins
      // are not shown elsewhere. No session and no requester: admins only (fail closed).
      if (!sessionId && event.startsWith('remote:') && d.username) {
        return { username: d.username, sessionScoped: true };
      }
      return { owner, sessionScoped: true };
    }
    // #20/#38: clipboard:write writes into the receiver's OS clipboard — route it to
    // the POSTING user's own tabs only (never other users). The route stamps the
    // trusted caller identity as `callerUsername`. sessionScoped:true fails closed
    // (withhold from non-admins) if the caller identity is somehow unresolved, rather
    // than falling through to global delivery.
    if (event.startsWith('clipboard:')) {
      return { username: (data as { callerUsername?: string }).callerUsername, sessionScoped: true };
    }
    // Unrecognized / genuinely global events (connection status, needsRefresh): all.
    return undefined;
  }

  private batchTerminalData(sessionId: string, data: string): void {
    this.sse.batchTerminalData(sessionId, data);
  }

  private batchTaskUpdate(sessionId: string, task: BackgroundTask): void {
    this.sse.batchTaskUpdate(sessionId, task);
  }

  private broadcastSessionStateDebounced(sessionId: string): void {
    this.sse.broadcastSessionStateDebounced(sessionId);
  }

  /**
   * Fold the latest pane readings into the sessions they belong to
   * (Ark0N/Codeman#446). A reading that changes a session's answer persists the
   * record and pushes a `session:updated`, which is how the tab learns; a read
   * that repeats what the last one said costs nothing.
   *
   * The answer is pulled per session from the mux rather than taken off a
   * broadcast payload. The mux reports the RAW pane reading, which for a remote
   * or docker session is the death of an ssh client or a `docker exec` rather
   * than of the agent, so it must not travel to a browser at all;
   * `Session.setPaneExit()` is where that scoping is applied.
   *
   * Nothing here touches `status` or `pid`. `status: 'error'` belongs to the
   * PTY-exit breaker and makes the browser offer a restart, and a null `pid` is
   * what makes the browser re-attach and launch a fresh CLI.
   *
   * Once the records are current, {@link closeCleanlyExitedSessions} closes the
   * sessions whose agent the user ended.
   */
  private applyPaneExits(): void {
    const getPaneExit = this.mux.getPaneExit?.bind(this.mux);
    if (!getPaneExit) return;
    for (const session of this.sessions.values()) {
      const muxName = session.muxName;
      // No pane, so nothing to report — and `setPaneExit()` would force UNKNOWN
      // for such a session anyway.
      if (!muxName) continue;
      if (!session.setPaneExit(getPaneExit(muxName))) continue;
      this.persistSessionState(session);
      this.broadcastSessionStateDebounced(session.id);
    }
    this.closeCleanlyExitedSessions();
    void this.workerViewerReconnect?.tick().catch(() => undefined);
    this.reconcileProviderHolds();
  }

  /**
   * The first restore of the laptop terminals, started without waiting for it. Each employee whose turn is over has
   * its held input read and its chat deliveries from before the restart recovered, as the whole office had before it
   * started delivery. A restore that fails as a whole is tried again, after 10 s and then up to every five minutes.
   */
  private restoreBoxedViews(runtime: DockerEmployeeRuntime, attempt = 0): void {
    const settled = (sessionId: string) => {
      this.reconcileProviderHolds();
      void this.chatroomService.resumeDelivery(sessionId).catch((error: unknown) =>
        console.error('[chatroom] delivery recovery after a terminal restore failed:', getErrorMessage(error))
      );
    };
    runtime.restoreExistingViews({ settled }).then(
      () => this.reconcileProviderHolds(),
      (error: unknown) => {
        if (this.cleanup.isStopped || !runtime.current()) return;
        const delay = Math.min(300_000, 10_000 * 2 ** attempt);
        console.error(
          `[docker-employee-continuation] restoring the laptop terminals failed; trying again in ${delay / 1000} s:`,
          getErrorMessage(error)
        );
        this.cleanup.setTimeout(() => this.restoreBoxedViews(runtime, attempt + 1), delay, {
          description: 'Laptop terminal restore',
        });
      }
    );
  }

  /** When each still-held session's terminal was last re-read. */
  private providerHoldChecks = new Map<string, number>();

  /**
   * Re-read the terminal of every session whose input a launch denial still holds, so the hold releases itself
   * once the pane shows the running agent (provider-hold-reconcile.ts). Runs after restore and on the pane-exit
   * tick, at most once per {@link PROVIDER_HOLD_RECHECK_MS} per session. It only reads: nothing is typed, replayed,
   * launched or retired, and a session the office cannot read stays held for the owner to settle.
   */
  private reconcileProviderHolds(): void {
    const now = Date.now();
    for (const id of this.providerHoldChecks.keys()) if (!this.sessions.has(id)) this.providerHoldChecks.delete(id);
    for (const session of this.sessions.values()) {
      if (!session.providerInputHeld) {
        this.providerHoldChecks.delete(session.id);
        continue;
      }
      const last = this.providerHoldChecks.get(session.id);
      if (last !== undefined && now - last < PROVIDER_HOLD_RECHECK_MS) continue;
      this.providerHoldChecks.set(session.id, now);
      void session
        .reconcileProviderHold()
        .then((result) => {
          if (this.sessions.get(session.id) !== session) return;
          const held = session.providerInputHeld;
          if (!held)
            console.log(
              `[provider-hold] session ${session.id.slice(0, 8)} terminal check: ${result.outcome}; input admitted, launch fence unchanged`
            );
          // A release always, and the first reading of a hold that stands (a restore, or a confirmation that
          // lapsed with its pane): nothing else announces either.
          if (!held || last === undefined) this.broadcastSessionStateDebounced(session.id);
        })
        .catch(() => undefined);
    }
  }

  /**
   * Close every session whose agent exited cleanly, through the same
   * `cleanupSession()` the X button uses (Ark0N/Codeman#446). A pinned session
   * is demoted to `status: 'stopped'` there rather than removed, and either way
   * the reboot restore stops offering it back. The conversation stays
   * resumable, since the Resume list reads the lifecycle log and the transcript
   * files, and the pane owns neither.
   *
   * `shouldCloseCleanlyExitedSession()` (`pane-exit-sweep.ts`) holds the rule:
   * an explicit status of 0, confirmed by more than one pane read, with no
   * start or attach in flight and not within seconds of one (a startup error). A crashed agent keeps its row with the exit
   * code on it. `session.paneExit` is already scoped to local mux-backed
   * sessions by `setPaneExit()`, so a remote, docker or direct-PTY session is
   * never closed here.
   *
   * The close runs in the background. `cleanupSession()` ignores a second call
   * for a session it is already closing, and the `closing` check below keeps
   * the next tick from queueing one.
   *
   * Each exit is attempted ONCE, keyed by session id and the exit's `at`
   * stamp. A close that fails leaves the session on the board with its exit
   * badge, which is where a crashed agent's row would be too, rather than
   * retrying and logging every two seconds. A new exit in the same pane has a
   * new `at` and gets its own attempt.
   */
  /** Exits the clean-exit sweep has already tried to close, as `<sessionId>:<exit.at>`. */
  private cleanExitCloseAttempts: Set<string> = new Set();

  private closeCleanlyExitedSessions(): void {
    const readCount = this.mux.getPaneExitReadCount?.bind(this.mux);
    if (!readCount) return;
    // Forget attempts for sessions that are gone, so the set stays bounded.
    for (const key of this.cleanExitCloseAttempts) {
      if (!this.sessions.has(key.slice(0, key.lastIndexOf(':')))) this.cleanExitCloseAttempts.delete(key);
    }
    for (const session of [...this.sessions.values()]) {
      // A worker's outer pane proves transport loss, never a clean provider exit.
      if (session.runtimeHealthScope === 'terminal') continue;
      const muxName = session.muxName;
      if (!muxName) continue;
      const close = shouldCloseCleanlyExitedSession({
        paneExit: session.paneExit,
        confirmingReads: readCount(muxName),
        paneLifecycleInFlight: session.paneLifecycleInFlight,
        closing: this.cleaningUp.has(session.id),
        paneStartedAt: session.paneStartedAt,
      });
      if (!close) continue;
      const attempt = `${session.id}:${session.paneExit?.at ?? 0}`;
      if (this.cleanExitCloseAttempts.has(attempt)) continue;
      this.cleanExitCloseAttempts.add(attempt);
      console.log(`[Server] Closing session ${session.id} (${session.name}): ${CLEAN_EXIT_CLOSE_REASON}`);
      void this.cleanupSession(session.id, true, CLEAN_EXIT_CLOSE_REASON).catch((err) => {
        console.error(`[Server] Failed to close cleanly exited session ${session.id}:`, err);
      });
    }
  }

  // ========== Web Push ==========

  /** Map SSE event names to push notification payloads */
  private static readonly PUSH_EVENT_MAP: Record<
    string,
    { title: string; urgency: string; actions?: Array<{ action: string; title: string }> }
  > = {
    // No Approve/Deny buttons: a push is only a hint to open the app (sw.js shows no buttons either).
    [SseEvent.HookPermissionPrompt]: { title: 'Permission Required', urgency: 'critical' },
    [SseEvent.HookElicitationDialog]: { title: 'Question Asked', urgency: 'critical' },
    [SseEvent.HookIdlePrompt]: { title: 'Waiting for Input', urgency: 'warning' },
    [SseEvent.HookStop]: { title: 'Response Complete', urgency: 'info' },
    [SseEvent.SessionError]: { title: 'Session Error', urgency: 'critical' },
    [SseEvent.RespawnBlocked]: { title: 'Respawn Blocked', urgency: 'critical' },
    [SseEvent.SessionRespawnBreakerTripped]: { title: 'Session crash loop stopped', urgency: 'critical' },
    [SseEvent.SessionRalphCompletionDetected]: { title: 'Task Complete', urgency: 'warning' },
  };

  /**
   * Send push notifications for a given event to all subscribed devices.
   * Only events in PUSH_EVENT_MAP trigger push. Per-subscription preferences are checked.
   * Expired subscriptions (410/404) are auto-removed.
   */
  // Async only for the Approvals Inbox settings read below; every call site is
  // fire-and-forget (the EventPort signature stays `void`).
  private async sendPushNotifications(event: string, data: Record<string, unknown>): Promise<void> {
    const template = WebServer.PUSH_EVENT_MAP[event];
    if (!template) return;

    const sessionName = (data.sessionName as string) || '';
    const sessionId = (data.sessionId as string) || '';
    const body = WebServer.pushBodyText(event, data, sessionName);

    const subscriptions = this.pushStore.getAll();
    if (subscriptions.length === 0) return;

    // Approvals Inbox gating: the approvalId (which opens the app on that card) ships only when the
    // OPT-IN `approvalsInboxEnabled` setting is on (default OFF). Cheap: the settings read is cached
    // (~2s TTL) and only taken for events that carry an approvalId.
    let approvalsEnabled = false;
    if (typeof data.approvalId === 'string') {
      const settings = await this.readSettings();
      approvalsEnabled = settings.approvalsInboxEnabled === true;
    }

    const vapidKeys = this.pushStore.getVapidKeys();
    webpush.setVapidDetails('mailto:reverie@localhost', vapidKeys.publicKey, vapidKeys.privateKey);

    // Multi-user: a session-scoped push (all PUSH_EVENT_MAP events carry a sessionId)
    // must reach only the owner's devices (+ admins) — the body embeds the session
    // name + activity, so cross-user delivery would leak it. Resolved once here; the
    // per-subscription gate below is a no-op in single-user (send to all).
    const multiUserPush = isMultiUserMode();
    const pushSessionOwner = sessionId ? this.sessions.get(sessionId)?.owner : undefined;

    const payload = JSON.stringify({
      title: template.title,
      // Hostname-aware prefix so OS-level notifications from multiple Reverie
      // instances (laptop / dev box / NAS) are unambiguous in the system tray.
      // Mirrors the in-page Notification format in notification-manager.js.
      hostTitle: this.windowTitle,
      body,
      tag: `reverie-${event}-${sessionId}`,
      sessionId,
      // Approvals Inbox item id: a click opens the app on that card (it never answers from the
      // notification). Gated on the opt-in setting. Supervised-hook CLIs (DeepSeek) omit it upstream.
      approvalId: approvalsEnabled && typeof data.approvalId === 'string' ? data.approvalId : undefined,
      urgency: template.urgency,
    });

    for (const sub of subscriptions) {
      // Check per-subscription preferences
      if (sub.pushPreferences[event] === false) continue;

      // Multi-user recipient scoping: admins receive all; a session-scoped event
      // reaches only subscriptions owned by the session owner (fail closed if the
      // owner is unresolved — legacy subs with no stamped username are excluded);
      // a genuinely session-less event reaches everyone.
      if (multiUserPush && sub.role !== 'admin') {
        if (sessionId) {
          if (sub.username === undefined || sub.username !== pushSessionOwner) continue;
        }
      }

      // Re-validate the stored endpoint before fetching it server-side (SSRF, M7).
      // Defense-in-depth: subscribe-time validation already rejects unsafe URLs.
      if (!isSafePushEndpoint(sub.endpoint)) {
        console.warn('[push] skipping notification to unsafe endpoint:', sub.endpoint);
        this.pushStore.removeByEndpoint(sub.endpoint);
        continue;
      }

      const pushSub = {
        endpoint: sub.endpoint,
        keys: sub.keys,
      };

      webpush.sendNotification(pushSub, payload).catch((err: { statusCode?: number }) => {
        // Auto-remove expired/invalid subscriptions
        if (err.statusCode === 410 || err.statusCode === 404) {
          this.pushStore.removeByEndpoint(sub.endpoint);
        }
      });
    }
  }

  /** The notification body for a Web Push event. */
  private static pushBodyText(event: string, data: Record<string, unknown>, sessionName: string): string {
    let body = sessionName ? `[${sessionName}]` : '';
    if (event === SseEvent.SessionError && data.error) {
      body += body ? ' ' : '';
      body += String(data.error).slice(0, 200);
    } else if (event === SseEvent.RespawnBlocked && data.reason) {
      body += body ? ' ' : '';
      body += String(data.reason);
    } else if (event === SseEvent.SessionRalphCompletionDetected && data.phrase) {
      body += body ? ' ' : '';
      body += String(data.phrase);
    } else if (event === SseEvent.SessionRespawnBreakerTripped && data.count) {
      body += body ? ' ' : '';
      body += `Stopped after ${Number(data.count)} rapid crashes — restart the session to retry`;
    } else if (event === SseEvent.HookPermissionPrompt && data.tool_name) {
      body += body ? ' ' : '';
      body += `Tool: ${String(data.tool_name)}`;
    }
    return body;
  }

  private cleanupDeadSSEClients(): void {
    this.sse.cleanupDeadClients();
  }

  /**
   * Records token usage for long-running sessions periodically.
   * Called every 5 minutes to capture usage in daily stats without waiting for session deletion.
   */
  private recordPeriodicTokenUsage(): void {
    for (const [sessionId, session] of this.sessions) {
      const last = this.lastRecordedTokens.get(sessionId) || { input: 0, output: 0 };
      const deltaInput = session.inputTokens - last.input;
      const deltaOutput = session.outputTokens - last.output;

      if (deltaInput > 0 || deltaOutput > 0) {
        this.store.recordDailyUsage(deltaInput, deltaOutput, sessionId);
        this.lastRecordedTokens.set(sessionId, {
          input: session.inputTokens,
          output: session.outputTokens,
        });
      }
    }
  }

  private async refreshSubscriptionPlanUsage(): Promise<void> {
    if (this.subscriptionRefreshInFlight) return;
    this.subscriptionRefreshInFlight = true;
    try {
      // One usage sample per account every refresh, so the Plans burn rate has history even when nobody has the page
      // open; taken even when a reading fails or never returns (plan-usage-refresh.ts).
      await refreshPlanUsage({
        profiles: readSubscriptionProfiles,
        read: (profile) => this.subscriptionUsageReader.read(profile),
        keep: setLatestAccountPlanUsage,
        sample: async () => this.planService?.rows(),
        log: (line) => console.warn(line),
      });
      this.cachedLightState = null;
      this.broadcast(SseEvent.SessionStatusTelemetry, getLatestPlanUsage());
    } catch {
      /* A malformed profile file must not take down unrelated sessions. */
    } finally {
      this.subscriptionRefreshInFlight = false;
    }
  }

  private async refreshCodexPlanUsage(): Promise<void> {
    if (this.codexUsageRefreshInFlight) return;
    this.codexUsageRefreshInFlight = true;
    try {
      const binaryPath = resolveCodexBinaryPath();
      const usage = binaryPath ? await readCodexPlanUsage(binaryPath, APP_VERSION) : null;
      const signature = usage ? telemetrySignature(usage) : '';
      if (signature === this.lastCodexUsageSignature) return;
      this.lastCodexUsageSignature = signature;
      const snapshot = setLatestCodexPlanUsage(usage);
      this.cachedLightState = null;
      this.broadcast(SseEvent.SessionStatusTelemetry, snapshot);
    } finally {
      this.codexUsageRefreshInFlight = false;
    }
  }

  async start(): Promise<void> {
    // Multi-user first boot: create the initial admin from REVERIE_USERNAME/PASSWORD
    // if there are no users yet, else refuse to start (there would be no way in).
    if (isMultiUserMode() && !this.testMode) {
      const boot = await bootstrapInitialAdmin();
      if (boot.status === 'missing-env') {
        throw new Error(
          'Multi-user mode is enabled but users.json has no users. Create the first admin with ' +
            '`reverie users add <name> --admin` (or set REVERIE_USERNAME/REVERIE_PASSWORD for one-time bootstrap).'
        );
      }
      if (boot.status === 'created') {
        console.log(
          `✓ Multi-user: bootstrapped initial admin "${boot.username}" from REVERIE_USERNAME/REVERIE_PASSWORD`
        );
      }
      console.log('✓ Multi-user mode active (per-user accounts in users.json; REVERIE_PASSWORD is ignored for login)');
    }

    await this.setupRoutes();

    const backupWarning = versionBackupWarning(versionBackupFailure());
    if (backupWarning) console.warn(backupWarning);

    const lifecycleLog = getLifecycleLog();
    lifecycleLog.log({ event: 'server_started', sessionId: '*' });
    await lifecycleLog.trimIfNeeded();

    // If a self-update restarted us into this process, finalize its status file
    // (flip the persisted "restarting" marker → completed/failed based on the
    // version we actually booted). No-op on a normal boot. See web/self-update.ts.
    if (!this.testMode) {
      reconcileUpdateOnBoot();
    }

    // Restore mux sessions BEFORE accepting connections
    // This prevents race conditions where clients connect before state is ready
    // CRITICAL: Skip in test mode to prevent tests from picking up user sessions
    if (!this.testMode) {
      const restored = await this.restoreMuxSessions();
      // Owner stops the previous process left unsettled: input to those agents is already refused (owner-stop-journal).
      // Settle each one so the input can be given back.
      if (process.env.REVERIE_WORKER_SOCKET) resumeOwnerStops(laptopAgentStop);
      if (restored && process.env.REVERIE_WORKER_SOCKET) {
        try {
          const result = await reattachLaptops({
            inventory: () => laptopPower('status'),
            employees: () => this.companyService.registeredEmployees(),
            saved: (id) => this.store.getSession(id),
            live: (id) => this.sessions.has(id),
            restore: async (entry, allowed) => {
              const result = await spendRebootRestore(this.createRouteContext(), [entry], new Set(), allowed, {
                attachOnly: true,
              });
              const attached = result.restored.some((item) => item.id === entry.sessionId);
              if (attached)
                rebootRestoreRegistry.take((owner) => owner === entry.owner, [entry.sessionId], entry.owner);
              return attached;
            },
          });
          console.log(
            `[Server] Reconnected ${result.connected.length} running laptop(s); ${result.failed.length} need attention`
          );
        } catch {
          console.error('[Server] Laptop reconnection unavailable; existing laptops have been left running');
        }
      }
      await this.finalizeRestoredState(restored);
      this.companyWakeReady = restored;
      this.hostResumeStream = new HostWorkerResumeStream(process.env.REVERIE_WORKER_SOCKET,
        new HostResumeHandler({
          company: () => ({ employees: this.companyService.registeredEmployees() }),
          saved: id => this.store.getSession(id),
          live: id => { const session=this.sessions.get(id);
            return !!session && session.pid!==null && !session.paneExit && session.status!=='stopped'; },
          wake: (id,stillCurrent) => this.companyWake.wakeOne(id,{stillCurrent}),
        }));
      this.hostResumeStream.start();
      await this.autoRestorePinnedAfterRestart();

      // Instance-scoped reaper: after restore, `docker rm -f` managed containers of
      // THIS instance whose case is gone from docker-cases.json (best-effort, never
      // touches another instance's containers). Runs after restore so containers
      // still referenced by a restored session are preserved.
      if (restored) {
        void import('../docker-hosts.js')
          .then(({ reapOrphanedDockerContainers }) => reapOrphanedDockerContainers(getDataDir(), REVERIE_INSTANCE))
          .then((reaped) => {
            if (reaped.length > 0)
              console.log(`[Docker] reaped ${reaped.length} orphaned container(s): ${reaped.join(', ')}`);
          })
          .catch(() => {
            /* best-effort — daemon may be absent */
          });
      }
    }

    // Sweep agent preamble caches whose sessions are gone (see
    // pruneAgentSessionPreambles). Once per boot, after restore, so every session this
    // instance owns is in the keep set. Best-effort and off the startup critical path.
    if (!this.testMode) {
      void pruneAgentSessionPreambles(this.sessions.keys())
        .then((removed) => {
          if (removed > 0) console.log(`[agent-skill] pruned ${removed} stale preamble cache file(s)`);
        })
        .catch(() => {
          /* best-effort */
        });
    }

    // Bound disk use under heavy paste-image traffic: delete `paste-*` files
    // older than 7 days from each live session's upload dirs hourly.
    if (!this.testMode) {
      this._pasteImageGcStop = startPasteImageGc({ sessions: this.sessions });
      // Surface event-loop stalls (e.g. a slow synchronous tmux/ps call) so the
      // intermittent ":3000 briefly unreachable, process never restarts" class of
      // incident leaves a quantified log line instead of vanishing silently.
      this._eventLoopMonitor = startEventLoopMonitor();
    }

    // A `port: 0` bind gets its number from the OS. Everything below and every later
    // reader (the banner, REVERIE_API_URL, the docker bridge listener, the
    // unauthenticated-bind warnings, the route context's getter) must see that number,
    // not the 0 that was asked for.
    if (this.front) {
      // The front binds first, so connections wait in the kernel backlog until every route is ready.
      this.port = await this.front.bind('main', { host: this.host, port: this.port, tls: this.https });
      await this.app.ready();
      this.front.accepting('main', this.app.server);
    } else {
      await this.app.listen({ port: this.port, host: this.host });
      const address = this.app.server.address();
      if (address !== null && typeof address === 'object') this.port = address.port;
    }
    this.statePublicationUnsubscribe ??= this.store.onStatePublicationHold(status => {
      this.broadcast(SseEvent.StatePublicationHeld, status);
    });
    if (this.mux instanceof TmuxManager) this.muxMetadataUnsubscribe ??= this.mux.onMuxMetadataPublicationStatus(status => {
      this.broadcast(SseEvent.MuxMetadataPublication, status);
    });
    // An existing boxed provider survives the control container. Restore its
    // freshly proved viewer after HTTP/origin readiness, in the background: chat
    // delivery and every loop start at once, and each waits only for the employees
    // whose terminal is still being restored (DockerEmployeeRuntime.viewRestoring).
    // Auto-wake may be disabled: this branch cannot start a provider.
    if (this.dockerEmployeeRuntime) {
      getHookSecret();
      this.restoreBoxedViews(this.dockerEmployeeRuntime);
    }
    // A restored session whose saved launch intent holds its input is read once now, before chat replay.
    this.reconcileProviderHolds();
    // Registry restoration and HTTP readiness must precede replay: prompted members can call the API immediately.
    try {
      await this.chatroomService.startDelivery();
    } catch (error) {
      // The service has closed chat writes and raised its alert. Keep HTTP/history reads available.
      console.error('[chatroom] delivery recovery unavailable; continuing with read-only chat', error);
    }
    const protocol = this.https ? 'https' : 'http';
    const displayHost = this.host === '0.0.0.0' ? 'localhost' : this.host;
    // The only startup banner: `reverie web` used to print its own copy of this
    // line, but the daemon and service launch paths never go through the CLI.
    console.log(
      palette.ok(
        `${GLYPH.ok} Reverie web interface running at ${protocol}://${displayHost}:${this.port}${this.basePath}${this.basePath ? '/' : ''}`
      )
    );
    if (this.basePath) {
      console.log(
        palette.muted(
          `  Mounted under base path ${this.basePath} (front it with a reverse proxy that forwards ${this.basePath}/ unchanged).`
        )
      );
    }

    // Opt-in: also serve the HOOK endpoints on the docker bridge gateway so
    // in-container hooks (permission/idle/stop callbacks) can reach a loopback-bound
    // server. Hooks-only + secret-gated, and the bridge is host-internal (not the LAN).
    if (!this.testMode) {
      await this._startDockerBridgeHooksListener().catch((err) =>
        console.error(`[Docker] bridge-hooks listener error: ${err?.message || err}`)
      );
    }

    // Anti-DNS-rebinding Host allowlist is always on. Localhost, any bare IP, the
    // bind host, *.ts.net / *.trycloudflare.com / *.cfargotunnel.com, and the active
    // managed tunnel are accepted automatically; add any other domain you front this
    // with (e.g. a custom reverse-proxy host) via REVERIE_ALLOWED_HOSTS=host1,.suffix.
    const extraAllowed = (process.env.REVERIE_ALLOWED_HOSTS || '').trim();
    if (extraAllowed) {
      console.log(`   Host allowlist also accepts: ${extraAllowed}`);
    }

    // Reverie binds loopback (127.0.0.1) by default, which is safe out of the box.
    // If the user opts into a non-loopback bind (e.g. --host 0.0.0.0) WITHOUT a
    // password we no longer refuse to start — that surprised people whose setups
    // "just worked" before. Instead we start and warn loudly, pointing at the ways
    // to secure it. --allow-unauthenticated-network just acknowledges the risk (a
    // terser note). See docs/security-architecture.md.
    // Multi-user mode with >= 1 enabled user satisfies the auth requirement even
    // without REVERIE_PASSWORD (every person has their own credential).
    const authActive = !!process.env.REVERIE_PASSWORD || (isMultiUserMode() && (await hasUsers()));
    if (!isLoopbackBindHost(this.host) && !authActive) {
      // Painted like the CLI's copy of the same warning. chalk degrades to plain
      // text off a TTY, so journald and web.log stay free of escape codes.
      if (this.allowUnauthenticatedNetwork) {
        console.warn(
          palette.warn(
            `\n${GLYPH.warn}  Reverie is reachable WITHOUT a password on ${displayHost}:${this.port} ` +
              '(explicitly allowed). Anyone who can reach it can control your Claude sessions.\n'
          )
        );
      } else {
        console.warn(
          palette.err(
            `\n${GLYPH.warn}  WARNING: Reverie is bound to a non-loopback host (${this.host}) with NO password.`
          )
        );
        console.warn(
          palette.err(`   Anyone who can reach ${displayHost}:${this.port} can control your Claude sessions.`)
        );
        console.warn(palette.warn('   Secure it with ONE of:'));
        console.warn(palette.warn('     • set REVERIE_PASSWORD=<password>   (HTTP Basic auth), or'));
        console.warn(palette.warn('     • bind loopback only: --host 127.0.0.1, then front it with an'));
        console.warn(palette.warn('       authenticated tunnel (cloudflared) or `tailscale serve`, or'));
        console.warn(palette.warn('     • keep this bind and accept the risk: --allow-unauthenticated-network'));
        console.warn(palette.muted('   See docs/security-architecture.md for details.\n'));
      }
    }

    // The boxed runtime retains its selected worker URL under configuration
    // custody. Publishing the listener's loopback URL would revoke it.
    // Other child processes keep the legacy bound-listener URL.
    const apiHost =
      this.host === '0.0.0.0' || this.host === 'localhost' || this.host === '::1' ? '127.0.0.1' : this.host;
    if (!this.dockerEmployeeRuntime) {
      process.env.REVERIE_API_URL = `${protocol}://${apiHost}:${this.port}`;
    }

    // Ensure the COD-54 hook secret exists on disk before any session exports
    // $REVERIE_HOOK_SECRET_FILE — hook curls cat that path at execution time.
    getHookSecret();

    // Main Codex subscription limits come from the signed-in local CLI. Keep
    // this read-only and host-scoped; multi-user SSE routing makes it admin-only.
    if (!this.testMode) {
      this.embassyLoopsStarted = true;
      this.embassyGuestClient.start();
      if (!this.embassyPairingHold?.status) this.embassyPairing.start();
      if (this.dockerEmployeeRuntime || process.env.REVERIE_WORKER_SOCKET) {
        void this.workerProviderHealth?.refresh();
        this.cleanup.setInterval(() => void this.workerProviderHealth?.refresh(), this.dockerEmployeeRuntime ? 10_000 : 5_000, { description: 'Read-only native command health' });
      }
      const tickCompany = () =>
        this.companyService
          .tick()
          .catch((err: unknown) => console.error('[company] research tick failed:', getErrorMessage(err)));
      const tickWake = () =>
        this.companyWake
          .tick()
          .then((report) => {
            for (const item of report.skipped)
              if (item.reason === 'kickoff-failed' || item.reason === 'wake-failed' || item.reason === 'start-unconfirmed')
                console.error('[company] crash recovery needs owner attention:', item.employeeId, item.reason);
              else if (item.reason === 'wake-deadline')
                console.error('[company] crash wake pass passed its deadline; the next pass does not wait for it:', item.employeeId);
          })
          .catch((error: unknown) => console.error('[company] crash wake failed:', getErrorMessage(error)));
      // Each on its own half-minute timer (office-recovery-loops.ts): a wake that hangs holds up no repair.
      // None of the passes rejects: each logs its own failure.
      startOfficeRecoveryLoops(
        {
          wake: tickWake,
          supervise: [() => this.officeSelfRestart?.tick(), () => this.employeeSupervisor?.tick()],
          escalate: () => this.supervisorEscalations?.tick(),
        },
        (description, run) => this.cleanup.setInterval(run, 30_000, { description })
      );
      // Loads the office model server for whoever needs it and unloads it once nobody has for five minutes.
      if (this.localModel) {
        this.localModel.nudge();
        this.cleanup.setInterval(() => this.localModel?.nudge(), LOCAL_MODEL_TICK_MS, { description: 'Local model demand' });
      }
      // Asked often, reads once a minute; every few seconds only around the renewal of a shared sign-in.
      this.cleanup.setInterval(() => void this.planSignIn?.tick(), 5_000, { description: 'Plan sign-in copies' });
      // Asked often, looks once a minute (plan-fallback.ts).
      this.cleanup.setInterval(() => void this.planFallback?.tick(), 15_000, { description: 'Plan fallback' });
      void tickCompany();
      this.cleanup.setInterval(() => void tickCompany(), 30_000, { description: 'Company research schedule' });
      void this.refreshCodexPlanUsage();
      void this.refreshSubscriptionPlanUsage();
      this.cleanup.setInterval(() => void this.refreshSubscriptionPlanUsage(), 300_000, {
        description: 'Account plan-usage refresh',
      });
      this.cleanup.setInterval(() => void this.refreshCodexPlanUsage(), CODEX_USAGE_POLL_INTERVAL_MS, {
        description: 'Codex plan-usage refresh',
      });
    }

    // Custom Model Endpoint Profiles (docs/custom-model-endpoints-plan.md): keeps
    // each saved endpoint's discovered model list current with no manual
    // "Discover" click, so a model added on the server side (or one that drops
    // off) shows up in the Run-menu picker within one cycle. Best-effort per
    // endpoint (refreshAllCustomModelHosts skips one that's unreachable rather
    // than failing the sweep) and off in tests for the same reason the Codex
    // poll above is — no real network to hit, no server instance to keep alive.
    if (!this.testMode) {
      this.cleanup.setInterval(
        () => {
          // Reads the setting fresh on every tick, same reasoning as
          // readPlanUsageTelemetryEnabled() beside it: a live toggle takes effect
          // on the very next cycle, not just at server boot, and turning the
          // feature off actually stops the polling instead of only hiding the UI.
          void readCustomModelEndpointsEnabled()
            .then((enabled) => {
              if (!enabled) return;
              return refreshAllCustomModelHosts(this.modelAsleep);
            })
            .catch((err) => {
              console.error('[custom-model] periodic re-discovery failed:', getErrorMessage(err));
            });
        },
        CUSTOM_MODEL_REDISCOVER_INTERVAL_MS,
        { description: 'custom model endpoint re-discovery' }
      );
    }

    // Custom Model Endpoint Profiles: the swap-conflict check on the apply/create routes
    // only ever runs at THAT session's own launch/apply moment — it cannot catch a LATER
    // eviction triggered by a different session's normal use, since llama-swap has no push
    // notification of its own and only swaps in response to a real inference request
    // (confirmed live: a session created while nothing else conflicted at that instant can
    // still get silently displaced afterward). This periodic sweep is what catches that
    // case after the fact and tells the displaced session's user, rather than leaving them
    // to discover it only when their next prompt behaves unexpectedly.
    if (!this.testMode) {
      this.cleanup.setInterval(
        () => {
          detectCustomModelSwapDisplacements(this.sessions.values(), this._customModelDisplacedNotified, this.modelAsleep)
            .then((displacements) => {
              for (const displacement of displacements) {
                this.broadcast(SseEvent.CustomModelSwappedOut, displacement);
              }
            })
            .catch((err) => {
              console.error('[custom-model] swap-displacement check failed:', getErrorMessage(err));
            });
          // Same cadence, unrelated concern: close any /api/events tail (see
          // getLatestLlamaSwapLogLine) nothing has polled in a while, so a loading banner
          // that finished (or was abandoned) doesn't leave a connection open forever.
          pruneIdleLlamaSwapLogTails();
        },
        CUSTOM_MODEL_SWAP_CHECK_INTERVAL_MS,
        { description: 'custom model swap-displacement check' }
      );
    }

    // Start scheduled runs cleanup timer
    this.cleanup.setInterval(
      () => {
        this.cleanupScheduledRuns();
      },
      SCHEDULED_CLEANUP_INTERVAL,
      { description: 'scheduled runs cleanup' }
    );

    // Start the cron loop (fires due CronJobs).
    this.cleanup.setInterval(
      () => {
        this.cronService.tickDueJobs().catch((err) => {
          console.error('[cron] tick failed:', getErrorMessage(err));
        });
      },
      CRON_TICK_INTERVAL,
      { description: 'scheduled jobs due-checker' }
    );

    // Start SSE client health check timer (prevents memory leaks from dead connections)
    this.cleanup.setInterval(
      () => {
        this.cleanupDeadSSEClients();
      },
      SSE_HEARTBEAT_INTERVAL,
      { description: 'SSE heartbeat + dead client cleanup' }
    );

    // Start token recording timer (every 5 minutes for long-running sessions)
    this.cleanup.setInterval(
      () => {
        this.recordPeriodicTokenUsage();
      },
      INACTIVITY_TIMEOUT_MS,
      { description: 'periodic token recording' }
    );

    // Start subagent watcher for Claude Code background agent visibility (if enabled)
    if (await this.isSubagentTrackingEnabled()) {
      subagentWatcher.start();
      console.log('Subagent watcher started - monitoring ~/.claude/projects for background agent activity');
    } else {
      console.log('Subagent watcher disabled by user settings');
    }

    // Start workflow run watcher for ultracode / Workflow run visualization (if enabled)
    if (await this.isWorkflowAgentTrackingEnabled()) {
      workflowRunWatcher.start();
      console.log('Workflow run watcher started - monitoring ~/.claude/projects for ultracode run activity');
    } else {
      console.log('Workflow run watcher disabled by user settings (showUltracodeAgents off)');
    }

    // Start image watcher for auto-popup of screenshots (if enabled)
    if (await this.isImageWatcherEnabled()) {
      imageWatcher.start();
      console.log('Image watcher started - monitoring session directories for new images');
    } else {
      console.log('Image watcher disabled by user settings');
    }

    // Tunnel only starts when user clicks the toggle in the UI — never on boot.
    // Reset persisted tunnelEnabled so the UI toggle reflects actual state.
    if (await this.isTunnelEnabled()) {
      try {
        await patchOfficeSettings({ tunnelEnabled: false });
        console.log('Cloudflare tunnel setting reset (tunnel only starts on explicit UI toggle)');
      } catch {
        console.warn('Could not reset the saved tunnel setting. The tunnel remains stopped.');
      }
    }

    // Start team watcher for agent team awareness (always on — lightweight polling)
    this.teamWatcher.start();
    console.log('Team watcher started - monitoring ~/.claude/teams/ for agent team activity');
    this.front?.serviceReady();
  }

  /**
   * Check if subagent tracking is enabled in settings (default: true)
   */
  private async isSubagentTrackingEnabled(): Promise<boolean> {
    const settingsPath = dataPath('settings.json');
    try {
      const content = await fs.readFile(settingsPath, 'utf-8');
      const settings = JSON.parse(content);
      // Default to true if not explicitly set
      return settings.subagentTrackingEnabled ?? true;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'ENOENT') {
        console.error('Failed to read subagent tracking setting:', err);
      }
    }
    return true; // Default enabled
  }

  /**
   * Check if ultracode/workflow run tracking is enabled in settings (default: FALSE — opt-in).
   * The watcher feeds BOTH the docked Ultracode Agents panel (`showUltracodeAgents`) and the
   * floating run windows (`ultracodeFloatingWindows`), so either toggle starts it.
   */
  private async isWorkflowAgentTrackingEnabled(): Promise<boolean> {
    const settingsPath = dataPath('settings.json');
    try {
      const content = await fs.readFile(settingsPath, 'utf-8');
      const settings = JSON.parse(content);
      return (settings.showUltracodeAgents ?? false) || (settings.ultracodeFloatingWindows ?? false);
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'ENOENT') {
        console.error('Failed to read showUltracodeAgents setting:', err);
      }
    }
    return false; // Default disabled (opt-in)
  }

  /**
   * Check if image watcher is enabled in settings (default: false)
   */
  private async isImageWatcherEnabled(): Promise<boolean> {
    const settingsPath = dataPath('settings.json');
    try {
      const content = await fs.readFile(settingsPath, 'utf-8');
      const settings = JSON.parse(content);
      // Default to false if not explicitly set (matches UI default)
      return settings.imageWatcherEnabled ?? false;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'ENOENT') {
        console.error('Failed to read image watcher setting:', err);
      }
    }
    return false; // Default disabled (matches UI default)
  }

  /**
   * Check if Cloudflare tunnel is enabled in settings (default: false)
   */
  private async isTunnelEnabled(): Promise<boolean> {
    const settingsPath = dataPath('settings.json');
    try {
      const content = await fs.readFile(settingsPath, 'utf-8');
      const settings = JSON.parse(content);
      return settings.tunnelEnabled ?? false;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'ENOENT') {
        console.error('Failed to read tunnel setting:', err);
      }
    }
    return false;
  }

  /**
   * Work out what a host reboot destroyed, and leave it on offer for the board.
   *
   * Runs inside `restoreMuxSessions()`, in the window after `reconcileSessions()`
   * has reported the dead sessions and before `finalizeRestoredState()` prunes
   * their records, so `state.json` is still the full picture here. That window is
   * the only place the plan can be built, which is why the boot pass builds it
   * even though nothing is rebuilt until a user clicks.
   *
   * Nothing is created here. The plan goes to `rebootRestoreRegistry`, the board
   * offers it as a banner, and `web/routes/reboot-restore-routes` rebuilds what
   * the user asks for. A wrong reboot guess therefore costs a line of text the
   * user dismisses, not N CLI processes nobody asked for.
   *
   * @returns how many sessions are on offer.
   */
  /**
   * Rebuild pinned sessions from the reboot-restore plan without a click, when the owner
   * enabled `rebootRestoreAutoPinned`. Their records survived pruning because they are
   * pinned, and they come back under their saved ids, so room and company bindings keyed
   * on those ids still match. Best-effort: a failure leaves the entries on offer.
   */
  private async autoRestorePinnedAfterRestart(): Promise<void> {
    try {
      const startedAt = Date.now();
      const result = await autoRestorePinnedIfEnabled(
        await this.readSettings(true),
        this.createRouteContext(),
        id => this.companyService.allowsPersonalSessionRestore(id)
      );
      if (!result) return;
      const { restored, skipped } = result;
      // Restores run before listen (that is the ordering guarantee), so log what it cost.
      console.log(
        `[Server] Auto-restored ${restored.length} pinned session(s) in ${Date.now() - startedAt} ms` +
          (skipped.length
            ? `; left ${skipped.length}: ${skipped.map((s) => `${s.sessionId} (${s.reason})`).join(', ')}`
            : '')
      );
    } catch (err) {
      console.error('[Server] Auto-restoring pinned sessions failed; they stay on offer:', err);
    }
  }

  private async planRebootRestoreOffer(dead: string[], livePaneCount: number): Promise<number> {
    if (dead.length === 0) return 0;

    const personal = dead.filter(id => this.companyService.allowsPersonalSessionRestore(id));
    const initial = this.store.getSessions();
    const codexRecords = personal.map(id => initial[id]).filter(saved => saved &&
      getCli(saved.mode ?? 'claude')?.capabilities.transcript === 'codex-rollout' &&
      legacyThreadBinding(saved.mode)?.kind === 'nested-resume').map(saved => structuredClone(saved));
    if (codexRecords.length) {
      const profiles = await readSubscriptionProfiles();
      const bindings = new Map<string | undefined, Map<string, string>>();
      for (const saved of codexRecords) {
        const profile = saved.subscriptionProfile?.id;
        if (!bindings.has(profile)) {
          const account = profiles.find((p) => p.id === profile && p.provider === 'openai');
          if (profile && !account) continue;
          // Only the selected account's own rollout directory; never infer a thread from cwd.
          bindings.set(
            profile,
            codexThreadBySessionId(
              await scanCodexSessionsHistory(account ? join(account.configDir, 'sessions') : undefined)
            )
          );
        }
        const thread = bindings.get(profile)?.get(saved.id);
        if (thread && this.companyService.allowsPersonalSessionRestore(saved.id) &&
            isDeepStrictEqual(this.store.getSessions()[saved.id], saved)) {
          const next = { ...saved, codexConfig: { ...saved.codexConfig, resumeSessionId: thread } };
          this.store.setSession(saved.id, next);
        }
      }
    }
    const persisted = this.store.getSessions();
    if (
      !looksLikeHostReboot({
        livePaneCount,
        deadSessionCount: dead.length,
        uptimeSeconds: osUptime(),
        // PID 1's own start: a container restart is invisible to host uptime.
        initStartedAt: readInitStartedAt(),
        newestPersistedActivityAt: newestPersistedActivity(persisted),
        now: Date.now(),
      })
    ) {
      return 0;
    }

    // Company recovery owns these sessions even if a later move releases the old ID.
    const stillPersonal = personal.filter(id => this.companyService.allowsPersonalSessionRestore(id));
    const { restore, skipped } = planRebootRestore(stillPersonal, persisted, (workingDir) => existsSync(workingDir));
    if (skipped.length > 0) {
      console.log(`[Server] Reboot restore is passing over ${skipped.length} dead session(s):`);
      for (const rejection of skipped) {
        console.log(`[Server]   ${rejection.sessionId}: ${rejection.reason}`);
      }
    }
    rebootRestoreRegistry.set(restore);
    if (restore.length > 0) {
      console.log(`[Server] Host reboot detected; offering ${restore.length} session(s) for restore`);
    }
    return restore.length;
  }

  /**
   * Re-apply the persisted state that a `Session` constructor does not take.
   *
   * The reboot-restore route builds a session from a record rather than
   * attaching to a surviving pane, so everything the constructor has no
   * parameter for starts at its default. Persisting such a session writes
   * `toState()` wholesale, which would REPLACE the record with the reduced
   * version — and for a pinned session that is worse than losing a setting,
   * because `cleanupSessionsByIds()` keeps a record only while it is pinned, so
   * dropping the pin hands the record to the next stale sweep.
   *
   * Split in two phases because the two halves have opposite timing needs:
   *
   * - `before-spawn` shapes the pane itself, so it has to land before the CLI
   *   process starts, and before `setupSessionListeners()`, which reads the
   *   image-watcher flag. The custom-model selection is an environment injection
   *   and the nice priority is applied to the spawn.
   * - `after-spawn` is the session's own accumulated history. It must NOT land
   *   on a session whose pane failed to start: the totals would then belong to a
   *   session that never ran, and any later cleanup would add them to the
   *   lifetime figures a second time.
   *
   * Respawn and Ralph are deliberately NOT re-armed: a machine that just came up
   * is the worst moment to turn an autonomous run loose, and the user re-arms
   * what they want. Ralph's loop CONFIGURATION does not survive either, because
   * `toState()` reads `ralphEnabled` and the completion phrase off a live
   * tracker, and there is no way to hold them without arming the loop.
   */
  async reapplyPersistedSessionState(
    session: Session,
    saved: SessionState,
    phase: 'before-spawn' | 'after-spawn',
    options?: { rearmAutoResumeSchedule?: boolean }
  ): Promise<void> {
    if (phase === 'before-spawn') {
      // The custom-model env has to be rebuilt from the endpoint store: the persist
      // deliberately keeps the injected VALUES out of state.json, so only the
      // bookkeeping survives a restart and the values are re-derived here.
      const savedCustomModel = (saved as { __customModel?: CustomModelBookkeeping }).__customModel;
      if (savedCustomModel) {
        session.setCustomModel(savedCustomModel, await this._rebuildCustomModelEnv(session, savedCustomModel));
      }
      if (saved.niceEnabled !== undefined || saved.niceValue !== undefined) {
        session.setNice({ enabled: saved.niceEnabled, niceValue: saved.niceValue });
      }
      // `setupSessionListeners()` READS this flag to decide whether to start the
      // watcher, so setting it later would leave the session reporting the feature
      // as on with nothing watching.
      if (saved.imageWatcherEnabled !== undefined) session.imageWatcherEnabled = saved.imageWatcherEnabled;
      return;
    }

    if (saved.pinned) session.restorePin(true, saved.pinnedAt);
    if (saved.autoCompactEnabled !== undefined || saved.autoCompactThreshold !== undefined) {
      session.setAutoCompact(saved.autoCompactEnabled ?? false, saved.autoCompactThreshold, saved.autoCompactPrompt);
    }
    if (saved.autoClearEnabled !== undefined || saved.autoClearThreshold !== undefined) {
      session.setAutoClear(saved.autoClearEnabled ?? false, saved.autoClearThreshold);
    }
    if (saved.autoResumeEnabled) {
      // The stamp is re-armed by default, because a Reverie restart leaves the
      // limit footer un-reprinted and dropping it there would strand the pause.
      // A reboot restore opts out: that stamp predates the reboot, the pane is
      // new, and honouring it means every session the user restored types
      // `continue` into itself about a minute later, unattended. The setting
      // itself stays on either way, so it re-arms on the next limit message.
      const rearm = options?.rearmAutoResumeSchedule !== false;
      session.restoreAutoResume(true, rearm ? saved.autoResumeAt : undefined);
    }
    if (saved.inputTokens !== undefined || saved.outputTokens !== undefined || saved.totalCost !== undefined) {
      session.restoreTokens(saved.inputTokens ?? 0, saved.outputTokens ?? 0, saved.totalCost ?? 0);
      // Seed the daily-usage baseline, or the restored totals are counted again as new usage.
      this.lastRecordedTokens.set(session.id, {
        input: saved.inputTokens ?? 0,
        output: saved.outputTokens ?? 0,
      });
    }
    if (saved.color) session.setColor(saved.color);
    if (saved.flickerFilterEnabled !== undefined) session.flickerFilterEnabled = saved.flickerFilterEnabled;
  }

  /**
   * Undo a session that was registered but never got a working pane.
   *
   * Deliberately NOT `cleanupSession()`, which is the user-initiated delete: that
   * path adds the session's token totals to the lifetime figures, demotes a
   * pinned record to `stopped` (the durable marker of an intentional kill, which
   * would make the session permanently ineligible for a reboot restore), drops
   * the persisted Ralph state, and recursively removes the upload dirs from the
   * WORKING DIRECTORY, which belongs to the workspace rather than to this session
   * and may hold another live session's pasted images.
   *
   * Everything else `_doCleanupSession()` does, this has to do as well. It is the
   * inverse of `registerSessionWithLayout()` plus `setupSessionListeners()`, and
   * every registration those two make has to come back out — above all
   * `sessionListenerRefs`, whose presence makes `setupSessionListeners()` return
   * early. Leaving that entry behind is worse than the leak this function exists
   * to prevent: the retry reuses the same session id, wires no listeners at all,
   * and the user gets a tab that never shows output.
   *
   * The persisted record, the lifetime totals, the stored Ralph state and the
   * workspace's own files are left exactly as they were, so the session stays
   * restorable on the next attempt.
   */
  async discardPartiallyBuiltSession(sessionId: string): Promise<void> {
    const session = this.sessions.get(sessionId);
    if (!session) return;
    const owner = session.owner;
    const current = () => this.sessions.get(sessionId) === session && session.owner === owner;
    const requireCurrent = () => {
      if (!current()) throw new Error('Partial cleanup required: original session changed');
    };
    if (this.cleaningUp.has(sessionId)) throw new Error('Partial cleanup required: cleanup is already in progress');
    // A wrapper or cached health report supplies no native stop authority.
    // Capture the genuine original local transport before changing observers.
    const originalStop = session.captureCleanupStop(current);
    this.cleaningUp.add(sessionId);
    this.killingSessions.add(sessionId);
    session.markClosing(true);
    try {
      await this.tabLayouts.runFailedSessionRollback(
        { id: sessionId, owner },
        async () => {
          originalStop.require();
          await originalStop.stop();
          requireCurrent();
          this.discardPartialSessionObservers(session);
          this.sessions.delete(sessionId);
        },
        () => {
          if (this.sessions.has(sessionId))
            throw new Error('Partial cleanup required: a successor appeared before layout publication');
        }
      );
      if (this.sessions.has(sessionId))
        throw new Error('Partial cleanup required: a successor appeared before notification');
      this.broadcast(SseEvent.SessionDeleted, { id: sessionId });
    } finally {
      this.cleaningUp.delete(sessionId);
      this.killingSessions.delete(sessionId);
      if (current()) session.markClosing(false);
    }
  }

  /**
   * Forget the office-side viewer of a boxed laptop that no longer exists.
   *
   * {@link discardPartiallyBuiltSession} cannot do this: its guarded stop refuses
   * a boxed viewer (a wrapper proves nothing about the native job behind it) and
   * needs a live pane, while a laptop that is gone leaves a dead one. Here the
   * caller's Engine listing is the authority: only when it positively reports no
   * container under the exact ID this viewer was attached to is the ordinary
   * local stop used, which ends this office's terminal client and its local
   * pane and nothing else. The observers and the map entry are removed exactly
   * as the partial discard removes them, and the persisted record is kept.
   */
  async discardAbsentLaptopView(
    sessionId: string,
    containerAbsent: (containerId: string) => Promise<boolean>
  ): Promise<void> {
    const session = this.sessions.get(sessionId);
    if (!session) return;
    const owner = session.owner,
      docker = session.docker;
    const current = () =>
      this.sessions.get(sessionId) === session && session.owner === owner && session.docker === docker;
    const refusal = () => absentLaptopViewRefusal(session, sessionId, this.cleaningUp.has(sessionId));
    const reason = refusal();
    if (reason) throw new Error('Laptop viewer discard refused: ' + reason);
    if (!(await containerAbsent(docker!.containerName)))
      throw new Error('Laptop viewer discard refused: its laptop container still exists');
    const changed = !current() ? 'the session changed' : refusal();
    if (changed) throw new Error('Laptop viewer discard refused: ' + changed);
    this.cleaningUp.add(sessionId);
    this.killingSessions.add(sessionId);
    session.markClosing(true);
    try {
      await this.tabLayouts.runFailedSessionRollback(
        { id: sessionId, owner },
        async () => {
          if (!current()) throw new Error('Laptop viewer discard refused: the session changed');
          await session.stop(true);
          if (!current()) throw new Error('Laptop viewer discard unconfirmed: the session changed');
          // From here to the map entry's removal nothing awaits, and the launch
          // this viewer owned is released first: the state "viewer forgotten,
          // its launch still live" cannot exist, and a repeat finds no live launch.
          this.store.releaseAbsentLaptopViewLaunch(session);
          this.discardPartialSessionObservers(session);
          this.sessions.delete(sessionId);
        },
        () => {
          if (this.sessions.has(sessionId))
            throw new Error('Laptop viewer discard unconfirmed: a successor appeared before layout publication');
        }
      );
      if (this.sessions.has(sessionId))
        throw new Error('Laptop viewer discard unconfirmed: a successor appeared before notification');
      this.broadcast(SseEvent.SessionDeleted, { id: sessionId });
    } finally {
      this.cleaningUp.delete(sessionId);
      this.killingSessions.delete(sessionId);
      if (current()) session.markClosing(false);
    }
  }

  /** Synchronous inverse of original observer registration, after its stop is confirmed. */
  private discardPartialSessionObservers(session: Session, preserveHistoricalRuntime = false): void {
    const sessionId = session.id;
    // --- the inverse of setupSessionListeners(), in reverse order ---
    // Listeners first: while they are attached, one of them can still reach a
    // tracker this is about to stop.
    const listeners = this.sessionListenerRefs.get(sessionId);
    if (listeners) {
      detachSessionListeners(session, listeners);
      this.sessionListenerRefs.delete(sessionId);
    }
    // An FSWatcher on the workspace that nothing else closes.
    imageWatcher.unwatchSession(sessionId);
    // An fs.watch on the workspace (or on @fix_plan.md), likewise.
    session.ralphTracker.stopWatchingFixPlan();
    const summaryTracker = this.runSummaryTrackers.get(sessionId);
    if (summaryTracker) {
      // Closes the run's own record before the tracker goes, the way
      // `_doCleanupSession()` does. Cosmetic rather than load-bearing, but a
      // run left open reads as still going in the away digest.
      summaryTracker.recordSessionStopped();
      summaryTracker.stop();
      this.runSummaryTrackers.delete(sessionId);
    }
    // Also mirrors `_doCleanupSession()`. The PERSISTED Ralph state is left
    // alone on purpose (that is one of the things separating this from
    // cleanupSession); this only clears the in-memory tracker the failed
    // construction built, which the retry reuses the id of.
    if (!preserveHistoricalRuntime) session.ralphTracker.fullReset();

    // --- what anything else may have attached to this id in the meantime ---
    // A rebuild can fail AFTER startInteractive() resolved, and a restored
    // workspace still carries Reverie's hooks, so the CLI can post a hook event
    // within milliseconds. Each of these outlives the listeners and would
    // otherwise meet the retry, which reuses the same session id by design.
    this.stopTranscriptWatcher(sessionId);
    attachmentRegistry.clearSession(sessionId);
    folderGrants.clearSession(sessionId);
    sessionWaits.notifySignal(sessionId, 'exit');
    sessionWaits.cancelAll(sessionId);
    approvalInbox.resolveForSession(sessionId, 'session_ended');

    // --- the inverse of the construction itself ---
    this.sse.cleanupSessionBatches(sessionId);
    this.persistDeb.cancelKey(sessionId);
    fileStreamManager.closeSessionStreams(sessionId);
    // `lastRecordedTokens` is deliberately NOT deleted: the `after-spawn` phase
    // seeds it as the daily-usage baseline for these restored totals, and the
    // retry reuses the id, so dropping it would count them as new usage.
    // The per-session custom-model config dir carries the endpoint's API key, and
    // `before-spawn` may already have written it. Nothing else would ever remove
    // it: the stale sweep only touches state.json. A retry rewrites it.
    if (!preserveHistoricalRuntime) removeConfigDir(customModelConfigDir(sessionId));
    session.removeAllListeners();
  }

  /** Retire only a proven stopped source's exited local view. The native target
   * is already published; no worker, mux, shared key or stored history is stopped. */
  private async retireDockerPlanSource(proof: unknown): Promise<void> {
    const subject = dockerPlanSourceRetirementSubject(proof);
    const original = this.sessions.get(subject.oldSession);
    const scope = requireDockerPlanSourceRetirement(proof, original);
    if (this.cleaningUp.has(scope.oldSession)) throw Error('Previous terminal cleanup is already in progress');
    let removed = original === undefined;
    const current = () => {
      requireDockerPlanSourceRetirement(proof, original);
      if (removed ? this.sessions.has(scope.oldSession) : this.sessions.get(scope.oldSession) !== original)
        throw Error('The original source viewer slot changed');
    };
    current();
    this.cleaningUp.add(scope.oldSession);
    try {
      if (original) {
        await original.detachDockerPlanSourceClient(proof);
        current();
        const deadline = performance.now() + 2000;
        while (!original.canRetireDockerPlanSourceView(proof)) {
          current();
          if (performance.now() >= deadline)
            throw Error('The previous terminal has not exited; the employee remains running');
          await new Promise((resolve) => setTimeout(resolve, 25));
        }
        current();
        original.retireDockerPlanSourceView(proof);
        original.markClosing(true);
      }
      await this.store.commitDockerPlanSourceRetirement(proof, original, false, current);
      current();
      await this.tabLayouts.runFailedSessionRollback(
        { id: scope.oldSession, owner: scope.owner },
        async () => {
          current();
          if (original) {
            this.buildSessionListenerDeps().cleanupRespawnOnExit(scope.oldSession);
            const pending = this.pendingRespawnStarts.get(scope.oldSession);
            if (pending) clearTimeout(pending);
            this.pendingRespawnStarts.delete(scope.oldSession);
            this.discardPartialSessionObservers(original, true);
            current();
            this.sessions.delete(scope.oldSession);
            removed = true;
          }
        },
        current
      );
      current();
      await this.store.commitDockerPlanSourceRetirement(proof, original, true, current);
      current();
      this.broadcast(SseEvent.SessionDeleted, { id: scope.oldSession });
    } finally {
      this.cleaningUp.delete(scope.oldSession);
    }
  }

  private async restoreMuxSessions(): Promise<boolean> {
    try {
      // Reconcile mux sessions to find which ones are still alive (also discovers unknown ones)
      const { alive, dead, discovered } = await this.mux.reconcileSessions();

      if (discovered.length > 0) {
        console.log(`[Server] Discovered ${discovered.length} unknown mux session(s)`);
      }

      // Build the reboot-restore offer HERE: `dead` is only known after
      // reconciliation, and the records it reads are pruned by
      // `cleanupStaleSessions()` as soon as `finalizeRestoredState()` runs.
      //
      // Guarded on its own, because this runs inside the try that decides whether
      // RECOVERY succeeded. A throw here would otherwise be caught below, report
      // restoration as failed, and block the stale cleanup and layout
      // reconciliation that follow — turning an optional convenience into a
      // failure of the thing it is supposed to help. An offer nobody gets is the
      // correct way for this to fail.
      try {
        await this.planRebootRestoreOffer(dead, alive.length);
      } catch (err) {
        console.error('[Server] Building the reboot-restore offer failed; continuing recovery:', err);
      }

      if (alive.length > 0 || discovered.length > 0) {
        console.log(`[Server] Found ${alive.length + discovered.length} alive mux session(s) from previous run`);

        // For each alive mux session, create a Session object if it doesn't exist
        const muxSessions = this.mux.getSessions();
        // Host-level config lives in remote-hosts.json, not in the persisted session
        // snapshot, so refresh the fields that only exist there (see the helper).
        const remoteHostsById = new Map((await readRemoteHosts(getDataDir())).map((host) => [host.id, host]));
        for (const muxSession of muxSessions) {
          if (!this.sessions.has(muxSession.sessionId)) {
            // Restore session settings from state.json (single source of truth)
            const savedState = this.store.getSession(muxSession.sessionId);
            // A remain-on-exit pane can survive a completed plan move. Its
            // acknowledged retired view remains history, never a live session.
            if (dockerPlanSourceViewRetired(savedState)) continue;

            // Determine the correct session name (priority: savedState > muxSession > muxName)
            // This ensures renamed sessions keep their name after server restart
            const sessionName = savedState?.name || muxSession.name || muxSession.muxName;

            // Create a session object for this mux session
            // Owner round-trips like remote/docker: mux-sessions.json carries
            // MuxSession.owner, state.json carries SessionState.owner. Recovery must
            // re-resolve the permission mode with the RECOVERED owner or a reboot
            // would silently un-downgrade a non-granted user's restored session.
            const recoveredOwner = muxSession.owner ?? savedState?.owner;
            const recoveryClaudeModeConfig = await this.getClaudeModeConfig();
            const recoveryClaudeMode = {
              claudeMode: await resolveClaudeModeForUsername(recoveryClaudeModeConfig.claudeMode, recoveredOwner),
              allowedTools: recoveryClaudeModeConfig.allowedTools,
            };
            // Recover envOverrides from the internal __envOverrides field written by
            // session-manager (see updateSessionState). Cast to read the non-public field.
            // Note: a legacy CLAUDE_CODE_EFFORT_LEVEL entry is auto-migrated to `effort`
            // by the Session constructor (env var would hard-lock /effort switching).
            const savedEnvOverrides = (savedState as { __envOverrides?: Record<string, string> })?.__envOverrides;
            const savedCustomModel = (savedState as { __customModel?: CustomModelBookkeeping })?.__customModel;
            // Prefer the private (externalPath-bearing) history; fall back to the
            // sanitized public copy for sessions persisted before that split.
            const savedAttachmentHistory =
              (savedState as { __attachmentHistory?: SessionAttachmentHistoryItem[] })?.__attachmentHistory ??
              savedState?.attachmentHistory;
            const session = new Session({
              id: muxSession.sessionId, // Preserve the original session ID
              workingDir: muxSession.workingDir,
              mode: muxSession.mode,
              name: sessionName,
              nameSource: savedState?.nameSource,
              // When the session FIRST started, not when this server booted.
              // Without it every recovered session was restamped `Date.now()` on
              // each restart, so a week-old pane read as "created 2m ago" on the
              // home screens (and sorted as the newest thing in the unified list).
              // mux-sessions.json carries the tmux session's own birth time.
              createdAt: muxSession.createdAt || savedState?.createdAt,
              mux: this.mux,
              useMux: true,
              muxSession: muxSession, // Pass the existing session so startInteractive() can attach to it
              claudeMode: recoveryClaudeMode.claudeMode,
              allowedTools: recoveryClaudeMode.allowedTools,
              // Kept whatever the mode: a session switched off OpenCode (POST /api/sessions/:id/mode) still owns its thread,
              // and switching back must resume it. A CLI without a config-content var never reads it.
              openCodeConfig: savedState?.openCodeConfig,
              codexConfig: legacyThreadBinding(muxSession.mode)?.kind === 'nested-resume' ? savedState?.codexConfig : undefined,
              geminiConfig: muxSession.mode === 'gemini' ? savedState?.geminiConfig : undefined,
              antigravityConfig: muxSession.mode === 'antigravity' ? savedState?.antigravityConfig : undefined,
              piConfig: muxSession.mode === 'pi' ? savedState?.piConfig : undefined,
              grokConfig: muxSession.mode === 'grok' ? savedState?.grokConfig : undefined,
              deepSeekConfig: muxSession.mode === 'deepseek' ? savedState?.deepSeekConfig : undefined,
              ompConfig: muxSession.mode === 'omp' ? savedState?.ompConfig : undefined,
              envOverrides: savedEnvOverrides,
              subscriptionProfile: savedState?.subscriptionProfile,
              runtimeThreads: savedState?.runtimeThreads,
              effort: savedState?.effort,
              model: savedState?.model,
              advisorModel: savedState?.advisorModel,
              attachmentHistory: savedAttachmentHistory,
              // The pane's last Enter. Without it the response viewer would show
              // the launch conversation until the user types again, even though
              // the re-attached CLI is on a post-`/clear` one.
              lastSubmitAt: savedState?.lastSubmitAt,
              // Conversations this pane provably owned, oldest first. Its tail is
              // the conversation the CLI was on when the server stopped, which is
              // what a re-attach must point the viewer at instead of the launch id.
              claudeSessionChain: savedState?.claudeSessionChain,
              claudeSessionIdPending: savedState?.claudeSessionIdPending,
              // What the previous run last observed of this pane's agent. Carried
              // over so the first persist after boot does not blank a record that
              // says the agent exited; the attach below drops it, and the
              // pane-exit watcher's own tick replaces it with a first-hand
              // reading (not the stats collector — see `startPaneExitWatcher`).
              paneExit: savedState?.paneExit,
              // A saved input fence survives reattachment; transport proof does not.
              viewerInputHeld: savedState?.viewerInputHeld,
              providerDispatchHeld: savedState?.providerDispatchHeld,
              terminalInputHeld: savedState?.terminalInputHeld,
              // The model the CLI last reported (statusline or its own footer), so a
              // tile header keeps naming it until the next report; an idle claude
              // session re-renders its statusline only on its next turn.
              displayModel: savedState?.displayModel,
              // The last prompt-cache report, restored for the same reason: an idle claude
              // session re-renders its statusline only on its next turn, so without this the
              // Session Options readout would read "not reported yet" after every restart. The
              // readout is time-aware, so a value past its expiry shows as cold, not stale-warm.
              promptCache: savedState?.promptCache,
              // A record rebuilt from the socket has no provenance, so its
              // apparent locality is a guess (see `MuxSession.discovered`).
              discoveredMuxSession: muxSession.discovered,
              // The pane's last output, previous run's value. Without it every
              // restart restamped all sessions "now" (constructor + the attach
              // repaint within the same second), flattening the home screens'
              // most-recently-quiet ordering to tab order after each deploy.
              lastActivityAt: savedState?.lastActivityAt,
              // Remote SSH metadata must round-trip on recovery: without it the
              // attach cwd falls back to the (nonexistent-locally) remote path and
              // respawn rebuilds a LOCAL command, breaking the pane and silently
              // erasing `remote` from state.json on the next persist. mux-sessions.json
              // round-trips MuxSession.remote; state.json carries SessionState.remote.
              // Host-level fields are refreshed from remote-hosts.json on top, or a
              // field added to the host config after launch would never arrive.
              remote: rehydrateRemoteHostFields(muxSession.remote ?? savedState?.remote, remoteHostsById),
              // Docker metadata round-trips the same way (mux-sessions.json carries
              // MuxSession.docker; state.json carries SessionState.docker), so recovery
              // rebuilds the `docker exec` launch instead of a broken local command.
              docker: muxSession.docker ?? savedState?.docker,
              owner: recoveredOwner,
              // Tab lineage survives a restart. It is only decoration, so a parent
              // that did NOT come back is harmless: the frontend draws an edge only
              // when both tabs are on screen.
              parentSessionId: savedState?.parentSessionId,
            });

            // Custom-model selection survives the restart. The tmux session still carries
            // the injected `setenv`s (that is what kept the pane on the endpoint across the
            // restart), but `_envOverrides` is rebuilt from a persist that deliberately
            // excludes them, so re-derive the values from the endpoint store and re-write
            // the isolated config dir; an endpoint that has since been deleted still gets
            // the bookkeeping restored, which is what a later clear needs to unset.
            if (savedCustomModel) {
              session.setCustomModel(savedCustomModel, await this._rebuildCustomModelEnv(session, savedCustomModel));
            }

            // Update session name if it was a "Restored:" placeholder or doesn't match saved name
            if (savedState?.name && muxSession.name !== savedState.name) {
              this.mux.updateSessionName(muxSession.sessionId, savedState.name);
            }
            if (savedState) {
              // Auto-compact
              if (savedState.autoCompactEnabled !== undefined || savedState.autoCompactThreshold !== undefined) {
                session.setAutoCompact(
                  savedState.autoCompactEnabled ?? false,
                  savedState.autoCompactThreshold,
                  savedState.autoCompactPrompt
                );
              }
              // Auto-clear
              if (savedState.autoClearEnabled !== undefined || savedState.autoClearThreshold !== undefined) {
                session.setAutoClear(savedState.autoClearEnabled ?? false, savedState.autoClearThreshold);
              }
              // Auto-resume on usage limit (re-arms a pending schedule; an
              // overdue one fires shortly after boot — the limit footer won't
              // reprint on its own, so the pause would otherwise stall)
              if (savedState.autoResumeEnabled) {
                session.restoreAutoResume(true, savedState.autoResumeAt);
              }
              // Token tracking
              if (
                savedState.inputTokens !== undefined ||
                savedState.outputTokens !== undefined ||
                savedState.totalCost !== undefined
              ) {
                session.restoreTokens(
                  savedState.inputTokens ?? 0,
                  savedState.outputTokens ?? 0,
                  savedState.totalCost ?? 0
                );
                // Initialize lastRecordedTokens to prevent re-counting restored tokens as new daily usage
                this.lastRecordedTokens.set(session.id, {
                  input: savedState.inputTokens ?? 0,
                  output: savedState.outputTokens ?? 0,
                });
                const totalTokens = (savedState.inputTokens ?? 0) + (savedState.outputTokens ?? 0);
                if (totalTokens > 0) {
                  console.log(
                    `[Server] Restored tokens for session ${session.id}: ${totalTokens} tokens, $${(savedState.totalCost ?? 0).toFixed(4)}`
                  );
                }
              }
              // Ralph / Todo tracker (not supported for external-CLI sessions)
              if (!isExternalCliMode(session.mode)) {
                if (savedState.ralphAutoEnableDisabled) {
                  session.ralphTracker.disableAutoEnable();
                  console.log(`[Server] Restored Ralph auto-enable disabled for session ${session.id}`);
                } else if (savedState.ralphEnabled) {
                  // If Ralph was enabled and not explicitly disabled, allow re-enabling on restart
                  session.ralphTracker.enableAutoEnable();
                }
                if (savedState.ralphEnabled) {
                  session.ralphTracker.enable();
                  if (savedState.ralphCompletionPhrase) {
                    session.ralphTracker.startLoop(savedState.ralphCompletionPhrase);
                  }
                  console.log(
                    `[Server] Restored Ralph tracker for session ${session.id} (phrase: ${savedState.ralphCompletionPhrase || 'none'})`
                  );
                }
              }
              // Nice priority config
              if (savedState.niceEnabled !== undefined) {
                session.setNice({
                  enabled: savedState.niceEnabled,
                  niceValue: savedState.niceValue,
                });
              }
              // Flicker filter (frontend-applied but persisted)
              if (savedState.flickerFilterEnabled !== undefined) {
                session.flickerFilterEnabled = savedState.flickerFilterEnabled;
              }
              // Tab colour, pin and the image watcher are user-set and persisted like the settings
              // above, but this path never read them back: after a restart every surviving pane came
              // back uncoloured and unpinned with its image watcher off, and the next persist
              // overwrote the saved values. `reapplyPersistedSessionState()` (the reboot-restore
              // path) already restores all three. The watcher flag has to be set before
              // `setupSessionListeners()` below, which reads it to decide whether to start one.
              if (savedState.color) session.setColor(savedState.color);
              if (savedState.pinned) session.restorePin(true, savedState.pinnedAt);
              if (savedState.imageWatcherEnabled !== undefined) {
                session.imageWatcherEnabled = savedState.imageWatcherEnabled;
              }
              // Respawn controller (not supported for external-CLI sessions)
              if (!isExternalCliMode(session.mode) && savedState.respawnEnabled && savedState.respawnConfig) {
                try {
                  this.restoreRespawnController(session, savedState.respawnConfig, 'state.json');
                } catch (err) {
                  console.error(`[Server] Failed to restore respawn for session ${session.id}:`, err);
                }
              }
            }

            // Fallback: restore respawn from mux-sessions.json if state.json didn't have it (not supported for external CLIs)
            if (
              !isExternalCliMode(session.mode) &&
              !this.respawnControllers.has(session.id) &&
              muxSession.respawnConfig?.enabled
            ) {
              try {
                this.restoreRespawnController(session, muxSession.respawnConfig, 'mux-sessions.json');
              } catch (err) {
                console.error(
                  `[Server] Failed to restore respawn from mux-sessions.json for session ${session.id}:`,
                  err
                );
              }
            }

            // Fallback: restore Ralph state from state-inner.json if not already set and not explicitly disabled
            // Ralph tracker is not supported for external-CLI sessions
            if (
              !isExternalCliMode(session.mode) &&
              !session.ralphTracker.enabled &&
              !session.ralphTracker.autoEnableDisabled
            ) {
              const ralphState = this.store.getRalphState(muxSession.sessionId);
              if (ralphState?.loop?.enabled) {
                session.ralphTracker.restoreState(ralphState.loop, ralphState.todos);
                console.log(`[Server] Restored Ralph state from inner store for session ${session.id}`);
              }
            }

            // Fallback: auto-detect completion phrase from CLAUDE.md (not supported for external CLIs)
            if (
              !isExternalCliMode(session.mode) &&
              session.ralphTracker.enabled &&
              !session.ralphTracker.loopState.completionPhrase
            ) {
              const claudeMdPath = join(session.workingDir, 'CLAUDE.md');
              const completionPhrase = extractCompletionPhrase(claudeMdPath);
              if (completionPhrase) {
                session.ralphTracker.startLoop(completionPhrase);
                console.log(`[Server] Auto-detected completion phrase for session ${session.id}: ${completionPhrase}`);
              }
            }

            this.sessions.set(session.id, session);
            await this.setupSessionListeners(session);

            // Auto-attach PTY to the surviving tmux session immediately.
            // This ensures ALL sessions resume capturing output right away,
            // not just the one the client happens to select first.
            try {
              await session.startInteractive();
              getLifecycleLog().log({
                event: 'recovered',
                sessionId: session.id,
                name: session.name,
              });
              console.log(`[Server] Restored and attached session ${session.id} from mux ${muxSession.muxName}`);
            } catch (attachErr) {
              console.error(`[Server] Failed to attach session ${session.id}, keeping as detached:`, attachErr);
              getLifecycleLog().log({
                event: 'recovered',
                sessionId: session.id,
                name: session.name,
              });
            }

            this.persistSessionState(session);
          }
        }

        // Sessions recovered from a previous run predate the create-path hook
        // install, and these are long-lived: by the time a server restart comes
        // round a session may be days old and has been running hook-blind the
        // whole time. Claude Code re-reads settings.local.json, so writing the
        // block now arms the RUNNING CLI, no session restart needed.
        await this.ensureHooksForRecoveredWorkspaces();

        // Start stats collection for mux sessions
        this.mux.startStatsCollection(STATS_COLLECTION_INTERVAL_MS);
      }

      // Start mouse mode sync (tmux only) — toggles mouse on/off based on pane count.
      // Mouse off = native xterm.js selection; mouse on = tmux pane clicking (split layouts).
      // Always start, even with no sessions — new sessions may be created later.
      if ('startMouseModeSync' in this.mux) {
        (this.mux as { startMouseModeSync: (ms?: number) => void }).startMouseModeSync();
      }

      // Ark0N/Codeman#446 — poll every pane for an exited agent. Always start,
      // even with no sessions, for the same reason as the two watchers around
      // it: sessions arrive later. Deliberately NOT folded into the stats
      // collector above, which the browser arms and disarms with the Monitor
      // panel and which boot skips entirely when nothing was recovered.
      if ('startPaneExitWatcher' in this.mux) {
        (this.mux as { startPaneExitWatcher: (ms?: number) => void }).startPaneExitWatcher();
      }

      // COD-108 — start the remote-session auto-reconnect watcher (tmux only).
      // Always-on (D3) with a `remoteAutoReconnect` kill-switch the watcher reads
      // each tick. Start even with no sessions — remote sessions may arrive later.
      if ('startRemoteReconnectWatcher' in this.mux) {
        (this.mux as { startRemoteReconnectWatcher: (ms?: number) => void }).startRemoteReconnectWatcher();
      }

      if (dead.length > 0) {
        console.log(`[Server] Cleaned up ${dead.length} dead mux session(s)`);
      }
      return true;
    } catch (err) {
      console.error('[Server] Failed to restore mux sessions:', err);
      return false;
    }
  }

  /** Unlock destructive reconciliation only after mux restoration fully succeeds. */
  private async finalizeRestoredState(restored: boolean): Promise<void> {
    if (!restored) {
      this.tabLayouts.markRestorationFailed();
      return;
    }
    this.tabLayouts.markRestorationComplete();
    await this.cleanupStaleSessions();
    await this.tabLayouts.reconcileAfterRestoration();
  }

  /**
   * Install Reverie's hooks into the workspaces of the sessions just recovered.
   *
   * Deduped by workspace, because sessions in one repo share a single
   * `.claude/settings.local.json` and the write is otherwise repeated per tab.
   * Claude mode only (nothing else reads `.claude` hooks), never for remote
   * sessions (their `workingDir` is a path on ANOTHER host, so writing it here
   * would scaffold a stray directory locally), and never for a docker case that
   * opted out of hooks.
   *
   * Failures are swallowed per workspace: `ensureReverieHooks` already refuses
   * unsafe targets with a warning, and a workspace we cannot write to must not
   * stop the rest of recovery.
   *
   * Skipped entirely when `workspaceHooksEnabled` is OFF: that setting exists so a
   * user can keep Reverie out of their repos, and a boot-time sweep is the last
   * place that should ignore it.
   *
   * A workspace that no longer EXISTS is skipped by applyWorkspaceHooks: a tmux
   * session can outlive its deleted repo, and `ensureReverieHooks` mkdir -p's, so
   * the sweep used to resurrect the directory as an empty tree holding only
   * `.claude/settings.local.json`.
   */
  private async ensureHooksForRecoveredWorkspaces(): Promise<void> {
    if (!(await this.getWorkspaceHooksEnabled())) return;
    const workspaces = new Set<string>();
    for (const session of this.sessions.values()) {
      if (session.mode !== 'claude' || session.remote) continue;
      if (session.docker && !session.docker.hooksEnabled) continue;
      if (session.workingDir) workspaces.add(session.workingDir);
    }
    for (const workspace of workspaces) {
      // install=true: the setting was already resolved ON above for the whole batch
      // (OFF skips the sweep wholesale, keeping its documented semantics).
      await applyWorkspaceHooks(workspace, true);
    }
  }

  /**
   * COD-108 — handle a `remoteSessionDropped` emit from the watcher: reattach
   * the dropped remote session and report the outcome back to the watcher so it
   * can reset/advance its backoff. Re-running the idempotent remote command
   * REATTACHES the durable remote tmux session (does NOT recreate it).
   */
  private async handleRemoteSessionDropped(sessionId: string): Promise<void> {
    const session = this.sessions.get(sessionId);
    // No live Session object (e.g. detached/restored-but-not-attached) — nothing
    // to drive the reattach; report failure so the watcher backs off and retries.
    if (!session) {
      this.noteRemoteReconnect(sessionId, false);
      return;
    }
    let ok = false;
    try {
      ok = await session.reattachRemote();
    } catch (err) {
      console.error(`[Server] Remote reattach failed for ${sessionId}:`, err);
      ok = false;
    }
    this.noteRemoteReconnect(sessionId, ok);
    if (ok) {
      this.persistSessionState(session);
      this.broadcast(SseEvent.RemoteSessionReconnected, { sessionId });
    }
  }

  /** Forward a reattach outcome to the TmuxManager watcher (resets/clears backoff). */
  private noteRemoteReconnect(sessionId: string, success: boolean): void {
    if ('noteRemoteReconnect' in this.mux) {
      (this.mux as { noteRemoteReconnect: (id: string, ok: boolean) => void }).noteRemoteReconnect(sessionId, success);
    }
  }

  private initOrchestratorLoop(): import('../orchestrator-loop.js').OrchestratorLoop {
    if (this._orchestratorLoop) return this._orchestratorLoop;

    this._orchestratorLoop = new OrchestratorLoop(this.mux, process.cwd());
    return this._orchestratorLoop;
  }

  /**
   * Opt-in (REVERIE_DOCKER_BRIDGE_HOOKS=1): start a SECOND listener on the docker
   * bridge gateway IP that serves ONLY the hook endpoints and delegates them into
   * the main Fastify pipeline. This lets in-container hooks reach a loopback-bound
   * server (they call back via host.docker.internal = the bridge gateway) without
   * exposing the full API or the LAN. Bind IP is auto-detected (default bridge
   * gateway) or set via REVERIE_DOCKER_BRIDGE_HOST.
   */
  private async _startDockerBridgeHooksListener(): Promise<void> {
    if (!isExplicitlyEnabled(process.env.REVERIE_DOCKER_BRIDGE_HOOKS)) return;
    const { detectDockerBridgeGateway } = await import('../docker-hosts.js');
    const bridgeHost = (process.env.REVERIE_DOCKER_BRIDGE_HOST || '').trim() || (await detectDockerBridgeGateway());
    if (!bridgeHost) {
      console.log('[Docker] REVERIE_DOCKER_BRIDGE_HOOKS set but no docker bridge gateway found — skipping');
      return;
    }
    // Only the hook endpoints are served on the bridge — never the full API.
    const HOOK_PATHS = new Set([
      '/api/hook-event',
      '/api/status-telemetry',
      '/api/v1/hook-event',
      '/api/v1/status-telemetry',
    ]);
    const handler = (req: import('node:http').IncomingMessage, res: import('node:http').ServerResponse): void => {
      const path = (req.url || '').split('?')[0];
      if (!HOOK_PATHS.has(path)) {
        res.statusCode = 403;
        res.end('forbidden: the docker bridge listener serves hook endpoints only');
        return;
      }
      // Delegate into Fastify (host-guard, Origin/CSRF, and hook-secret gate all apply).
      (this.app as unknown as { routing: (r: unknown, s: unknown) => void }).routing(req, res);
    };
    let server: import('node:http').Server | import('node:https').Server;
    if (this.front) {
      // The front binds the bridge too and terminates its TLS; this server never listens.
      const http = await import('node:http');
      server = http.createServer(handler);
      await this.front.bind('bridge', { host: bridgeHost, port: this.port, tls: this.https });
      this.front.accepting('bridge', server);
      this._dockerBridgeServer = server;
      console.log(
        `[Docker] in-container hooks reachable at ${this.https ? 'https' : 'http'}://${bridgeHost}:${this.port} (hook endpoints only)`
      );
      return;
    }
    if (this.https) {
      const https = await import('node:https');
      const { key, cert } = getOrCreateSelfSignedCert();
      server = https.createServer({ key, cert }, handler);
    } else {
      const http = await import('node:http');
      server = http.createServer(handler);
    }
    await new Promise<void>((resolve, reject) => {
      server.once('error', reject);
      server.listen(this.port, bridgeHost, () => resolve());
    });
    this._dockerBridgeServer = server;
    console.log(
      `[Docker] in-container hooks reachable at ${this.https ? 'https' : 'http'}://${bridgeHost}:${this.port} (hook endpoints only)`
    );
  }

  async stop(): Promise<void> {
    for (const hold of this.storeHolds) hold.stop();
    const unsubscribe = this.statePublicationUnsubscribe;
    this.statePublicationUnsubscribe = undefined;
    unsubscribe?.();
    const muxUnsubscribe = this.muxMetadataUnsubscribe;
    this.muxMetadataUnsubscribe = undefined;
    muxUnsubscribe?.();
    this.muxMetadataService?.close();
    this.muxMetadataPublisher?.close();
    this.companyWakeReady = false;
    this.employeeSupervisor?.close();
    this.planSignIn?.close();
    this.planFallback?.close();
    this.workerProviderHealth?.close();
    this.hostResumeStream?.close();
    if (this.goalPorts && 'kind' in this.goalPorts) this.goalPorts.close?.();
    getLifecycleLog().log({ event: 'server_stopped', sessionId: '*' });
    await this.accountLogins?.stopAll().catch(() => {});
    // Set stopping flag to prevent new timer creation during shutdown
    this.sse.setStopping();

    if (this._pasteImageGcStop) {
      this._pasteImageGcStop();
      this._pasteImageGcStop = null;
    }

    if (this.decisionAlertTimer) {
      clearInterval(this.decisionAlertTimer);
      this.decisionAlertTimer = null;
    }

    if (this._eventLoopMonitor) {
      this._eventLoopMonitor.stop();
      this._eventLoopMonitor = null;
    }

    if (this._dockerBridgeServer) {
      this.front?.unbind('bridge');
      this._dockerBridgeServer.close();
      this._dockerBridgeServer = null;
    }

    // The background `dsh web` is detached so its whole plugin tree can be
    // signalled at once, which also means it would OUTLIVE Reverie and hold its
    // port against the next start — the exact EADDRINUSE this feature already
    // got wrong once.
    void stopDeepSeekWeb();

    // Same teardown rule: the per-endpoint llama-swap log tails are otherwise closed
    // only by the periodic idle sweep, whose interval is disposed just below.
    closeAllLlamaSwapLogTails();

    // Flush pending chatroom writes and stop pane delivery.
    await this.chatBackup?.stop();
    await this.embassyPairing?.stop();
    await this.embassyGuestClient?.stop();
    await this.chatroomService?.stop();

    // Dispose all managed timers (intervals + resettable timeouts)
    this.cleanup.dispose();

    // Gracefully close all SSE connections and clear batching state
    this.sse.stop();

    // Release every pending long-poll waiter. Their timers are deliberately not
    // unref'd (an unref'd timer can let the process exit mid-wait and strand the
    // response), so without this a 10-minute wait holds shutdown open.
    sessionWaits.cancelEverything();
    approvalInbox.stop();
    // Same reason as `cancelEverything` above: an in-flight wake is awaited by a request,
    // and `app.close()` (the last line of this method) does not abort in-flight requests —
    // so without this a restart during a wake waits out the readiness poll.
    this.remoteWake?.stop();

    this.lastRecordedTokens.clear();

    // Stop multiplexer and flush pending saves
    this.mux.destroy();

    // Flush any pending persist-debounce timers and persist dirty sessions
    this.persistDeb.flushAll((sessionId) => {
      const session = this.sessions.get(sessionId);
      if (session) {
        this._persistSessionStateNow(session);
      }
    });

    // Clear cached state
    this.cachedLightState = null;
    this.cachedSessionsList = null;

    // Clear all pending respawn start timers (from restoration grace period)
    for (const timer of this.pendingRespawnStarts.values()) {
      clearTimeout(timer);
    }
    this.pendingRespawnStarts.clear();

    // Stop all respawn controllers and remove listeners
    for (const controller of this.respawnControllers.values()) {
      controller.stop();
      controller.removeAllListeners();
    }
    this.respawnControllers.clear();

    // Stop orchestrator loop if running
    if (this._orchestratorLoop) {
      await this._orchestratorLoop.stop();
      this._orchestratorLoop.destroy();
      this._orchestratorLoop = null;
    }

    // Stop all scheduled runs first (they have their own session cleanup)
    await Promise.allSettled(Array.from(this.scheduledRuns.keys()).map((id) => this.stopScheduledRun(id)));

    // On server shutdown, DO NOT call cleanupSession — it tears down session state,
    // removes listeners, kills PTY processes, and broadcasts session:deleted.
    // Instead, just persist current state and let the PTY die naturally when process exits.
    // The tmux sessions survive independently, and restoreMuxSessions() will find them on restart.
    for (const [sessionId, session] of this.sessions) {
      // Persist final state so recovery has up-to-date tokens, ralph state, etc.
      this._persistSessionStateNow(session);
      // Remove listeners to avoid spurious events during teardown
      const listeners = this.sessionListenerRefs.get(sessionId);
      if (listeners) {
        detachSessionListeners(session, listeners);
        this.sessionListenerRefs.delete(sessionId);
      }
      session.removeAllListeners();
      // Close file streams and image watchers (these are server-side resources)
      fileStreamManager.closeSessionStreams(sessionId);
      imageWatcher.unwatchSession(sessionId);
    }
    // Don't delete sessions from the map or state.json — recovery needs them

    // Flush state store to prevent data loss from debounced saves
    this.store.flushAll();

    // Clean up watcher listeners to prevent memory leaks
    this.cleanupSubagentWatcherListeners();
    this.cleanupWorkflowRunWatcherListeners();
    this.cleanupImageWatcherListeners();
    this.cleanupTeamWatcherListeners();

    // Stop subagent watcher
    subagentWatcher.stop();

    // Stop workflow run watcher
    workflowRunWatcher.stop();

    // Stop image watcher
    imageWatcher.stop();

    // Stop team watcher
    this.teamWatcher.stop();

    // Stop tunnel
    this.tunnelManager.stop();
    this.tunnelManager.removeAllListeners();

    // Destroy file stream manager (clears cleanup timer and kills remaining tail processes)
    fileStreamManager.destroy();

    // Stop all remaining tracked resources before clearing their Maps
    for (const tracker of this.runSummaryTrackers.values()) {
      tracker.stop();
    }
    for (const watcher of this.transcriptWatchers.values()) {
      watcher.removeAllListeners();
      watcher.stop();
    }
    for (const orchestrator of this.activePlanOrchestrators.values()) {
      orchestrator.cancel();
    }

    // Clear remaining Maps that accumulate session references
    for (const { timer } of this.respawnTimers.values()) {
      clearTimeout(timer);
    }
    this.respawnTimers.clear();
    this.runSummaryTrackers.clear();
    this.transcriptWatchers.clear();
    this.sessionListenerRefs.clear();
    this.scheduledRuns.clear();
    // Dispose StaleExpirationMaps (stops internal cleanup timers)
    if (this.authSessions) {
      this.authSessions.dispose();
      this.authSessions = null;
    }
    if (this.authFailures) {
      this.authFailures.dispose();
      this.authFailures = null;
    }
    if (this.qrAuthFailures) {
      this.qrAuthFailures.dispose();
      this.qrAuthFailures = null;
    }
    if (this.hookSecretFailures) {
      this.hookSecretFailures.dispose();
      this.hookSecretFailures = null;
    }
    if (this.userFailures) {
      this.userFailures.dispose();
      this.userFailures = null;
    }
    this.activePlanOrchestrators.clear();
    this.cleaningUp.clear();
    this.killingSessions.clear();

    // Dispose push store (flush pending saves)
    this.pushStore.dispose();

    await this.app.close();
    // A clean stop includes delivering all final frames, including unbind.
    if (this.front) await this.front.finish(FRONT_FINISH_MS);
  }
}

export async function startWebServer(
  port: number = 3000,
  https: boolean = false,
  testMode: boolean = false,
  host: string = '127.0.0.1',
  titleHostname?: string,
  allowUnauthenticatedNetwork: boolean = false,
  basePath: string = '',
  goalPorts?: GoalServerInput,
  serviceAuthConfig?: string,
  resourceReplacementEnabled: boolean = false
): Promise<WebServer> {
  const resourceArgs: [] | [boolean] = resourceReplacementEnabled === true ? [true] : [];
  const front = frontFromEnvironment();
  if (front) {
    // The front relays its own SIGTERM/SIGINT as a shutdown frame; run the process's usual shutdown for it.
    front.on('shutdown', (signal) => process.emit(signal));
    // A channel fault ends this generation; exit without closing, as the front expects (no response substitution).
    front.on('fault', (fault) => {
      console.error(`Native front channel fault: ${fault.code}`);
      process.exit(70);
    });
    const fronted = new WebServer(
      port,
      https,
      testMode,
      host,
      titleHostname,
      allowUnauthenticatedNetwork,
      basePath,
      goalPorts,
      serviceAuthConfig,
      resourceReplacementEnabled === true,
      front
    );
    await fronted.start();
    return fronted;
  }
  const server = new WebServer(
    port,
    https,
    testMode,
    host,
    titleHostname,
    allowUnauthenticatedNetwork,
    basePath,
    goalPorts,
    serviceAuthConfig,
    ...resourceArgs
  );
  await server.start();
  return server;
}
