import { bindInitialLaunchAdmission, captureLaunchProtocolAdmission } from '../../initial-launch-admission.js';
import { TerminalLaneFault } from '../../rust-front/terminal-lane-fault.js';
import type { Effected } from '../../rust-front/tmux-effects.js';
import { incompatibleLegacyThreadBinding, legacyThreadBinding } from '../../legacy-thread-binding.js';
import {TerminalInputUnconfirmedError, inputObjectIdentity} from '../../terminal-input-outcome.js';
import {WorkerViewerProviderLaunchError} from '../../worker-execution.js';
import { NO_OWNER, type OwnerVerifier } from '../../owner-auth/marks.js';
import { delegatedSessionStartAdmission, employeeReplacementAuthority } from '../../owner-auth/delegated-session-create.js';
import { sessionCreateAdmission } from '../../owner-auth/session-create-admission.js';
import { runtimeSwitches, type StartStatus } from '../../session-restart-policy.js';
import { runSelection, selectionBusy, selectionHeld } from '../../session-owner-restart.js';
import { SessionCapacityError } from '../../session-capacity.js';
import { clampExternalCliBypassForOwner } from '../../session-config-clamp.js';
/**
 * @fileoverview Session management routes.
 * Covers session CRUD, input/output, terminal buffer, quick-start, quick-run,
 * auto-clear, auto-compact, image watcher, flicker filter, and logout.
 */

import { guardShellKey } from '../../opencode-input.js';
import { cliInputProtocol } from '../../cli-input-protocol.js';
import { dockerLaunchConversationSeed } from '../../utils/docker-conversation-seed.js';
import { registerInputReceiptRoutes } from './input-receipt-routes.js';
import { browserInputNeedsReload, INPUT_PROTOCOL_HEADER, INPUT_RELOAD_MESSAGE } from '../browser-input-protocol.js';
import { prepareWorkspaceHooks, workspaceHookPolicy, type WorkspaceHookPreparation } from '../../workspace-hook-policy.js';
import { FastifyInstance, type FastifyReply, type FastifyRequest } from 'fastify';
import { z } from 'zod';
import { join, dirname, extname } from 'node:path';
import { homedir } from 'node:os';
import { existsSync, statSync, mkdirSync, writeFileSync } from 'node:fs';
import fs from 'node:fs/promises';
import { finished } from 'node:stream/promises';
import { randomBytes, randomUUID } from 'node:crypto';
import { performance } from 'node:perf_hooks';
import {
  ApiErrorCode,
  createErrorResponse,
  getErrorMessage,
  type ApiResponse,
  type SessionStatus,
  type SessionMode,
  type CodexConfig,
  type GeminiConfig,
  type AntigravityConfig,
  type PiConfig,
  type GrokConfig,
  type DeepSeekConfig,
  type OmpConfig,
} from '../../types.js';
import {
  Session,
  ProviderDispatchUnconfirmedError,
  cliTakesSessionModel,
  isExternalCliMode,
} from '../../session.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import type { DeletionEndpoint, NativeDeletionTicket } from '../../rust-front/live-session-map.js';
import { captureMuxPaneTransport, REMOTE_SSH_SESSIONS_RETIRED, type PaneCaptureOptions } from '../../mux-interface.js';
import { providerInputHeldBody } from '../../provider-hold-reconcile.js';
import { SseEvent } from '../sse-events.js';
import { claimEmployeeThread, type ThreadClaim, type ThreadRefusal } from '../session-launch-claims.js';
import { webviewCapabilities } from '../../webview-capabilities.js';
import { htmlViewCapabilities } from '../../html-view-capabilities.js';
import {
  CreateSessionSchema,
  RunPromptSchema,
  SessionInputWithLimitSchema,
  ResizeSchema,
  OpenCodeThreadSchema,
  QuickRunSchema,
  QuickStartSchema,
  SessionWaitQuerySchema,
  SessionWaitOutputQuerySchema,
  CustomModelSelectionSchema,
} from '../schemas.js';
import { readCustomModelHosts } from '../../custom-model-hosts.js';
import { prepareCustomModelInjection, removeConfigDir } from '../../custom-model-injection-apply.js';
import {
  getLlamaSwapStatus,
  triggerLlamaSwapLoad,
  exceedsSafeContextFloor,
  CLAUDE_MIN_SAFE_CONTEXT_TOKENS,
} from './custom-model-routes.js';
import { registerLegacySessionOrderRoute } from './tab-layout-routes.js';
import {
  sessionWaits,
  resolveWaitSignals,
  sessionHookOptions,
  signalForStatus,
  WaitCapacityError,
  type WaitSignal,
  type WaitPaneProbe,
  type SignalWaitResult,
  type OutputWaitResult,
} from '../session-wait-registry.js';
import { clampWaitMs, MAX_BUFFER_SCAN_BYTES } from '../../config/agent-wait.js';
import {
  canAccessOwned,
  CASES_DIR,
  findSessionOrFail,
  getAuthUser,
  isAdmin,
  isWorkingDirAllowed,
  ownerFor,
  parseBody,
  persistAndBroadcastSession,
  resolveAgentCaseOrigin,
  resolveCasesDir,
  resolveParentSessionId,
  auditActor,
  sessionCapacityMessage,
  sessionNotFoundError,
  sessionAccessOrFail,
  SETTINGS_PATH,
  validatePathWithinBase,
} from '../route-helpers.js';
import { sessionAttribution } from '../session-attribution.js';
import { buildAgentCaseMarker, writeAgentCaseMarker } from '../../agent-case-marker.js';
import { canUsernameRunPrivilegedCommands, resolveClaudeModeForUsername } from '../../user-store.js';
import { clampEnvOverridesForOwner } from '../../session-env-clamp.js';
import {
  checkClaudeResume,
  foreignResumes,
  resolveTakeoverPolicy,
  resumeRefusalForAgent,
  resumeTakeoverRoom,
  persistedTakeoverSession,
  type TakeoverRoom,
} from '../resume-guard.js';
import { subscriptionLaunch } from './subscription-profile-routes.js';
import { registerSessionSettingRoutes } from './session-setting-routes.js';
import { getCli } from '../../config/cli-registry/registry.js';
import type { AgentSkillDir } from '../../config/cli-registry/types.js';
import { resolveCliLaunchError } from '../../utils/cli-launcher.js';
import { applyLaunchDefaults } from '../launch-defaults.js';
import { legacyConfigForMode } from '../../session-cli-registry-bridge.js';
import { isMultiUserMode } from '../../config/multiuser.js';
import { PAIRED_SESSION_READ, sessionCaller, type SessionAccess, type SessionResponseRead } from '../../rust-front/session-reads.js';
import { AUTH_COOKIE_NAME } from '../middleware/auth.js';
import {
  updateCaseModel,
  stripCaseEnvKeys,
  agentSkillDir,
  agentSkillDirFor,
  applyAgentSkill,
  refreshUserAgentSkill,
  seedAgentSessionPreamble,
} from '../../hooks-config.js';
import { generateClaudeMd } from '../../templates/claude-md.js';
import { convertHeicToJpeg } from '../heic-jpeg-converter.js';
import { getLifecycleLog } from '../../session-lifecycle-log.js';
import {
  mergeUnifiedSessions,
  filterAndPaginate,
  type LiveSessionInput,
  type PersistedSessionInput,
  type LifecycleInput,
  type HistoryInput,
  type MuxStatInput,
  type UnifiedSessionItem,
} from '../../services/unified-session-service.js';
import {
  buildHistorySessionIndexItems,
  setHistoryIndexRefresher,
  setHistorySessionIndex,
} from '../session-history-index.js';
import type { SessionPort, EventPort, ConfigPort, InfraPort, AuthPort, TabLayoutPort } from '../ports/index.js';
import type { PublishedSession } from '../ports/session-port.js';

import { MAX_INPUT_LENGTH } from '../../config/terminal-limits.js';
import { MAX_PASTE_IMAGE_BYTES, MAX_PASTE_VIDEO_BYTES } from '../../config/buffer-limits.js';
import { VIDEO_ATTACHMENT_EXTENSIONS } from '../../attachment-registry.js';
import { dataPath, getDataDir } from '../../config/instance.js';
import { readRemoteCases } from '../../remote-hosts.js';
import {
  checkDockerAvailable,
  checkDockerConfigDrift,
  probeAdoptableContainer,
  checkDockerTmuxAvailable,
  ensureAgentBaseImage,
  DEFAULT_AGENT_IMAGE,
  persistDockerCaseClaudeSessionId,
  readDockerCases,
  readDockerHosts,
  toSessionDocker,
} from '../../docker-hosts.js';
import { describeUnknownPath, probePathKind } from '../../utils/index.js';
import { findLatestOmpSessionId } from '../../utils/omp-session-resolver.js';
import { scanOmpSessionsHistory } from '../../omp-transcript.js';
import { scanClaudeHistory } from '../../claude-history.js';
import { scanCodexSessionsHistory, codexThreadBySessionId } from '../../codex-transcript.js';
import {
  getLastTranscriptResponse,
  isExternalCliTranscriptMode,
  parseExternalCliTranscript,
} from '../response-viewer-transcript.js';
import { readDeepSeekLastResponse } from '../../deepseek-transcript.js';
import { uploadDirectoryNames } from '../paste-image-gc.js';
import { CompanyError, type CompanyService, type RuntimeRestartIntent } from '../../company-service.js';
import type { CompanyState } from '../../company-types.js';
import { normalizeIcon } from '../../chatroom-store.js';
import { sessionsWithStats } from '../../rust-front/terminals.js';

// Path to linked-cases registry (same file used by case-routes resolveCasePath)
const LINKED_CASES_FILE = dataPath('linked-cases.json');
const REVERIE_CONFIG_DIR = getDataDir();
// The paired relay bounds private replay metadata at 128 MiB. Each capture code
// unit may use up to six JSON bytes, so leave room for the enclosing metadata.
const FRONT_REPLAY_CAPTURE_UNITS = 20 * 1024 * 1024;

/**
 * Validate image bytes against a declared extension. Sniffs the first ~12 bytes
 * for a known magic-number signature. Defends against polyglots (e.g. HTML or
 * SVG disguised under a `Content-Type: image/png` header) and against simple
 * extension-only spoofing — both the multipart filename and the Content-Type
 * are attacker-controlled, the raw bytes are not.
 *
 * Signatures: https://en.wikipedia.org/wiki/List_of_file_signatures
 */
export function imageMagicMatchesExt(data: Buffer, ext: string): boolean {
  if (data.length < 12) return false;
  const u32be = (off: number): number => data.readUInt32BE(off);
  switch (ext) {
    case '.png':
      return u32be(0) === 0x89504e47 && u32be(4) === 0x0d0a1a0a;
    case '.jpg':
    case '.jpeg':
      return data[0] === 0xff && data[1] === 0xd8 && data[2] === 0xff;
    case '.gif':
      return (
        data[0] === 0x47 &&
        data[1] === 0x49 &&
        data[2] === 0x46 &&
        data[3] === 0x38 &&
        (data[4] === 0x37 || data[4] === 0x39) &&
        data[5] === 0x61
      );
    case '.webp':
      // RIFF....WEBP
      return u32be(0) === 0x52494646 && u32be(8) === 0x57454250;
    case '.bmp':
      return data[0] === 0x42 && data[1] === 0x4d;
    case '.heic':
    case '.heif': {
      // ISO Base Media File Format: size + "ftyp" + major brand. The brand
      // list matches heic-decode's own isHeic() — accepting more brands here
      // would only route bytes into a conversion that always throws.
      if (u32be(4) !== 0x66747970) return false;
      const brand = data.subarray(8, 12).toString('ascii');
      return ['heic', 'heix', 'hevc', 'hevx', 'mif1', 'msf1'].includes(brand);
    }
    case '.mp4':
    case '.m4v':
    case '.mov':
      // ISO Base Media File Format / QuickTime: size + a top-level atom type. Brands
      // vary too widely to enumerate (qt, isom, mp42, avc1, hev1, ...), and an older
      // QuickTime file can open on an atom other than ftyp.
      return ['ftyp', 'moov', 'mdat', 'wide', 'free', 'skip'].includes(data.subarray(4, 8).toString('ascii'));
    case '.webm':
      // EBML header (Matroska's WebM subset)
      return u32be(0) === 0x1a45dfa3;
    case '.ogv':
      // Ogg container ("OggS")
      return u32be(0) === 0x4f676753;
    default:
      return false;
  }
}

/**
 * Create or re-verify `{workingDir}/.reverie-uploads` for a prompt upload, or
 * null when something other than a regular directory sits there. An agent or
 * postinstall script could plant `.reverie-uploads -> ~/.ssh/` and redirect
 * future writes outside workingDir: lstat (not stat) sees the symlink itself,
 * and mkdir without `recursive` does not follow one for the leaf either;
 * O_EXCL|O_NOFOLLOW on the file open makes the write itself symlink-safe.
 * The folder ignores itself: a `.gitignore` of `*`, written once with O_EXCL,
 * so the user's repository never sees uploads, their own ignore file is never
 * touched, and a file already there is theirs and stays as it is.
 */
async function ensureUploadDir(workingDir: string): Promise<string | null> {
  // workingDir exists (live session) and the caller bounded-probed its mount, so
  // the lstat/mkdir below normally start on a reachable path; a mount that dies
  // after that probe is the same residual race POST /api/sessions accepts.
  const uploadDir = join(workingDir, uploadDirectoryNames()[0]);
  try {
    const dirStat = await fs.lstat(uploadDir);
    if (dirStat.isSymbolicLink() || !dirStat.isDirectory()) return null;
  } catch (err: unknown) {
    if ((err as NodeJS.ErrnoException).code !== 'ENOENT') throw err;
    try {
      await fs.mkdir(uploadDir);
    } catch (mkErr: unknown) {
      // Concurrent uploads (a batch of photos) race to create the dir — the
      // losers get EEXIST. Treat an already-present REAL directory as success,
      // but re-verify it isn't a symlink a racing actor planted.
      if ((mkErr as NodeJS.ErrnoException).code !== 'EEXIST') throw mkErr;
      const raceStat = await fs.lstat(uploadDir);
      if (raceStat.isSymbolicLink() || !raceStat.isDirectory()) return null;
    }
  }
  const ignoreFile = join(uploadDir, '.gitignore');
  try {
    // 'wx' = O_CREAT|O_EXCL, which also fails on a symlink at the path.
    await fs.writeFile(ignoreFile, '*\n', { flag: 'wx' });
  } catch (err: unknown) {
    if ((err as NodeJS.ErrnoException).code === 'EEXIST') return uploadDir;
    // The create can succeed before the write fails (ENOSPC): an empty ignore
    // file would read as the user's on the next upload, so take it back; its own
    // failure must not replace the cause.
    await fs.rm(ignoreFile, { force: true }).catch(() => {});
    throw err;
  }
  return uploadDir;
}

/** Open a fresh, uniquely named paste file for writing. */
async function openPasteFile(imageDir: string, ext: string) {
  // Date.now() collides on same-ms uploads from two tabs (last-write wins
  // silently). Append 8 hex chars so concurrent pastes get distinct names.
  const filename = `paste-${Date.now()}-${randomBytes(4).toString('hex')}${ext}`;
  const filepath = join(imageDir, filename);
  // O_EXCL: refuse to overwrite (collision is impossible with random suffix,
  // but defends against TOCTOU). O_NOFOLLOW: refuse if filepath is a symlink.
  const fh = await fs.open(
    filepath,
    fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_NOFOLLOW
  );
  return { filename, filepath, fh };
}

// Per-(IP, sessionId) token buckets for paste-image. Images: 30/min. Videos: 3/min,
// a much lower rate because one video can be up to MAX_PASTE_VIDEO_BYTES (1GB), so the
// 30/min cap would let a single authenticated client write 30GB of disk a minute; 3/min
// bounds that to 3GB. Bucket entries are pruned when they drift > 1h stale to bound
// memory against a flood of unique IP keys.
const PASTE_RATE_TOKENS = 30;
const VIDEO_RATE_TOKENS = 3;
const PASTE_BUCKET_TTL_MS = 60 * 60 * 1000;
const PASTE_BUCKET_GC_THRESHOLD = 1000;
const pasteRateBuckets = new Map<string, { tokens: number; lastRefill: number }>();
const videoRateBuckets = new Map<string, { tokens: number; lastRefill: number }>();

function takeToken(
  buckets: Map<string, { tokens: number; lastRefill: number }>,
  key: string,
  capacity: number,
  now: number
): boolean {
  if (buckets.size > PASTE_BUCKET_GC_THRESHOLD) {
    for (const [k, b] of buckets) {
      if (now - b.lastRefill > PASTE_BUCKET_TTL_MS) buckets.delete(k);
    }
  }
  let b = buckets.get(key);
  if (!b) {
    b = { tokens: capacity, lastRefill: now };
    buckets.set(key, b);
  }
  b.tokens = Math.min(capacity, b.tokens + (now - b.lastRefill) * (capacity / 60_000));
  b.lastRefill = now;
  if (b.tokens < 1) return false;
  b.tokens -= 1;
  return true;
}

export function consumePasteToken(key: string, now: number = Date.now()): boolean {
  return takeToken(pasteRateBuckets, key, PASTE_RATE_TOKENS, now);
}

// Videos stream to disk under a far larger per-file cap, so they draw on their own,
// much lower bucket (see the comment above the constants).
export function consumeVideoToken(key: string, now: number = Date.now()): boolean {
  return takeToken(videoRateBuckets, key, VIDEO_RATE_TOKENS, now);
}

// Test hook: reset between runs.
export function _resetPasteRateBuckets(): void {
  pasteRateBuckets.clear();
  videoRateBuckets.clear();
}

/**
 * Security (multi-user §6.3): the Claude-only permission-mode downgrade does not
 * cover the other CLIs' bypass switches. Codex `--dangerously-bypass-approvals-and-sandbox`,
 * Gemini `--approval-mode yolo`, and Antigravity `--dangerously-skip-permissions` disable
 * the safety classifier the non-granted-user downgrade is meant to keep on, so clamp them
 * for a non-granted owner. buildGeminiCommand defaults an ABSENT approvalMode to yolo, so
 * the gemini config must be MATERIALIZED (auto_edit) even when the request sent none.
 * Antigravity is like Codex: an ABSENT config already defaults safe (no bypass flag), so
 * only a sent config needs the flag forced off. No-op in single-user mode / for a granted
 * owner (canUsernameRunPrivilegedCommands returns true when !isMultiUserMode()).
 *
 * Pi has no permission prompts at all, so there is no bypass switch to clamp; its
 * privilege-shaped knob is `approveProjectTrust`, which makes pi LOAD AND EXECUTE
 * repo-local `.pi/extensions` TypeScript and npm-install missing project packages.
 * Pi joins the gemini-style MATERIALIZE branch, not the codex/antigravity
 * only-if-sent one: pi's absent-config default is an interactive trust prompt the
 * session user could simply answer "yes" to in the terminal, so merely omitting
 * `--approve` is not a clamp. Forcing `approveProjectTrust: false` makes
 * buildPiCommand emit `--no-approve`, and the prompt never appears.
 *
 * Grok is like Codex/Antigravity: the bypass switch is `alwaysApprove`
 * (`--always-approve`), and an ABSENT config already spawns in grok's own
 * ask-mode default, so only a sent config needs the flag forced off.
 *
 * DeepSeek joins the same only-if-sent branch, but its switch is not a flag: the
 * harness has no command-line permission option, and its sandbox/approval rows
 * read `DSH_PERMISSION_MODE`. Omitting that export leaves the harness on its own
 * `workspace-write` preset, which still asks, so an absent config is already
 * safe; a sent one is forced down to `workspace-write` rather than to
 * `read-only`, because the clamp exists to remove PRIVILEGE, not to break a
 * session's ability to edit its own workspace.
 */

/**
 * Test hook, and the positional shape the clamp has always been called with in tests.
 *
 * The clamp itself is now generic over the registry, which is what makes a CUSTOM CLI's
 * privileged flag clampable with no code here — previously the five config objects were
 * named individually, so `privilegedParams` on anything outside that list was declared but
 * unreachable.
 */
export async function _clampExternalCliBypassForOwner(
  owner: string | undefined,
  codexConfig?: CodexConfig,
  geminiConfig?: GeminiConfig,
  antigravityConfig?: AntigravityConfig,
  piConfig?: PiConfig,
  grokConfig?: GrokConfig,
  deepSeekConfig?: DeepSeekConfig
): Promise<{
  codexConfig: CodexConfig | undefined;
  geminiConfig: GeminiConfig | undefined;
  antigravityConfig: AntigravityConfig | undefined;
  piConfig: PiConfig | undefined;
  grokConfig: GrokConfig | undefined;
  deepSeekConfig: DeepSeekConfig | undefined;
}> {
  const out = await clampExternalCliBypassForOwner(owner, {
    codexConfig,
    geminiConfig,
    antigravityConfig,
    piConfig,
    grokConfig,
    deepSeekConfig,
  });
  return out as {
    codexConfig: CodexConfig | undefined;
    geminiConfig: GeminiConfig | undefined;
    antigravityConfig: AntigravityConfig | undefined;
    piConfig: PiConfig | undefined;
    grokConfig: GrokConfig | undefined;
    deepSeekConfig: DeepSeekConfig | undefined;
  };
}

/** Test hook: the env-var half of the same multi-user safety gate. */
export const _clampEnvOverridesForOwner = clampEnvOverridesForOwner;

/** Is `id` the session's own id, its native conversation, or one earlier in its conversation chain? */
export function agentOwnsConversation(
  session: { id: string; claudeSessionId?: string | null; claudeSessionChain?: readonly string[] } | undefined,
  id: string
): boolean {
  if (!session) return false;
  return id === session.id || id === session.claudeSessionId || !!session.claudeSessionChain?.includes(id);
}

// ═══════════════════════════════════════════════════════════════
// Agent wait helpers (shared by GET /wait, GET /wait-output, POST /input)
// ═══════════════════════════════════════════════════════════════

/**
 * Validate a wait query WITHOUT throwing away the Zod issue.
 *
 * `parseBody`'s message argument REPLACES the issue text, so `?timeout=30s` came
 * back as a bare "Invalid wait parameters": the caller could not tell which of
 * `until`, `timeout` or `fresh` it got wrong, and its only move was to retry with
 * a different guess. These endpoints are driven by an LLM with no documentation in
 * context — the error message IS the documentation, which is why the signal parser
 * one line later goes to the trouble of naming the bad token and listing the valid
 * ones. This keeps the endpoint label AND names the offending field.
 */
function parseWaitQuery<T>(schema: z.ZodType<T>, query: unknown, label: string): T {
  const result = schema.safeParse(query);
  if (result.success) return result.data;
  const issue = result.error.issues[0];
  const field = issue && issue.path.length > 0 ? issue.path.join('.') : '';
  const detail = issue?.message ?? 'validation failed';
  const message = field ? `Invalid ${label} parameter '${field}': ${detail}` : `Invalid ${label} parameters: ${detail}`;
  throw Object.assign(new Error(message), {
    statusCode: 400,
    body: createErrorResponse(ApiErrorCode.INVALID_INPUT, message),
  });
}

/**
 * Map a waiter-cap rejection to the code that tells the caller the truth.
 *
 * The two caps mean different things and warrant different recovery: `session` is
 * genuinely about THIS session, while `owner` and `total` are process-wide budgets
 * that say nothing about it. Reporting a global cap as `SESSION_BUSY` (409,
 * documented as "Session is busy") sent an agent off to a different session to hit
 * the identical error. `RATE_LIMITED` is the code whose whole meaning is "come back
 * later", and clients and proxies already treat 429 that way.
 */
function waitCapacityResponse(err: WaitCapacityError): ApiResponse<never> {
  const code = err.scope === 'session' ? ApiErrorCode.SESSION_BUSY : ApiErrorCode.RATE_LIMITED;
  // The registry's message already names the scope and the limit; passing it through
  // verbatim keeps the wording in one place.
  return createErrorResponse(code, err.message);
}

/**
 * The signal a session is ALREADY emitting, corrected for liveness.
 *
 * `signalForStatus` alone is not enough here, because `Session` parks a DEAD PTY at
 * `_status = 'idle'` (both `onExit` handlers do) and the object survives in the
 * session map until an explicit DELETE. Trusting the status therefore answers the
 * default wait with `{signal:"idle", immediate:true}` for a worker that has
 * crashed — HTTP 200, no error anywhere, and the agent types its next prompt into a
 * corpse — while `until=exit` blocks for the full timeout on an event that already
 * happened and can never happen again.
 *
 * `pid === null` means no process is behind this session: it exited, it was
 * detached, or it was created and never started. All three are `exit` from a
 * caller's point of view — nothing is running — and in all three the agent's
 * correct next move is to (re)start the worker rather than to type at it. The
 * response still carries the raw `status` alongside, so nothing is hidden.
 *
 * ⚠️ `pid` alone is NOT enough, and on the normal configuration it is never the
 * thing that fires — see `workerIsDead()`. `dead` carries the mux layer's answer.
 *
 * Fixing it HERE rather than in `signalForStatus` is deliberate: liveness is not
 * derivable from `SessionStatus`, and the registry holds no `Session` reference.
 */
function currentSignalFor(session: { pid: number | null; status: SessionStatus }, dead: boolean): WaitSignal | null {
  if (dead || session.pid === null || session.pid === undefined) return 'exit';
  return signalForStatus(session.status);
}

// A local attach client can survive its worker. Read the worker's pane before admitting a wait.
let waitPaneReads: InstanceType<ReturnType<typeof nativeOffice>['OfficeWaitPaneReads']> | undefined;

type LivenessSession = { id: string; usesMux?: boolean; muxName?: string | null };

function waitPaneProbe(ctx: Pick<SessionPort, 'sessions'> & Pick<InfraPort, 'mux'>, session: LivenessSession): WaitPaneProbe | undefined {
  const mux = ctx.mux;
  const name = session.usesMux === false ? null : session.muxName;
  if (!name || typeof mux?.isPaneDead !== 'function') return undefined;

  try {
    const pane = mux.getSession?.(session.id);
    if (pane && pane.muxName !== name) return undefined;
    const pid = pane?.pid ?? undefined;
    const registration = pane ? mux.inputRegistration?.(session.id, pane) : undefined;
    if (pane && mux.inputRegistration && !registration) return undefined;
    const current = pane ? mux.capturePaneRegistration?.(session.id, pane, registration) : undefined;
    if (pane && mux.capturePaneRegistration && !current) return undefined;
    const scope = {
      session: inputObjectIdentity(session),
      mux: inputObjectIdentity(mux),
      pane: pane ? inputObjectIdentity(pane) : undefined,
      registration,
      name,
      pid,
    };
    const bound = () => ctx.sessions.get(session.id) === session && session.usesMux !== false &&
      session.muxName === name && mux.getSession?.(session.id) === pane &&
      (pane?.pid ?? undefined) === pid && (current?.() ?? true);
    return {
      scope,
      observe() {
        try {
          if (!bound()) return 'retired';
          const dead = mux.waitPaneDead?.(session.id, name) ?? mux.isPaneDead(name);
          if (!bound()) return 'retired';
          return dead ? 'exited' : 'pending';
        } catch {
          return 'pending';
        }
      },
    };
  } catch {
    return undefined;
  }
}

function workerIsDead(ctx: Pick<SessionPort, 'sessions'> & Pick<InfraPort, 'mux'>, session: LivenessSession): boolean {
  const name = session.usesMux === false ? null : session.muxName;
  if (!name) return false;
  if (ctx.mux?.waitPaneDead) {
    try { return ctx.mux.waitPaneDead(session.id, name); }
    catch { return false; }
  }
  const probe = waitPaneProbe(ctx, session);
  if (!probe) return false;
  const reads = waitPaneReads ??= new (nativeOffice().OfficeWaitPaneReads)();
  const existing = reads.recent(probe.scope);
  if (existing != null) return existing;
  const observed = probe.observe();
  if (observed !== 'retired') reads.remember(probe.scope, observed === 'exited');
  return observed === 'exited';
}

/** Reset the local wait observations between route fixtures. */
export function _resetPaneLivenessState(): void {
  sessionWaits.clearPaneWatches();
  waitPaneReads = undefined;
}

export function _paneDeathWatcherCount(): number {
  return sessionWaits.paneWatcherCount;
}

/**
 * An `AbortController` that fires when the CLIENT goes away, and only then.
 *
 * Freeing an abandoned waiter matters because the documented pattern is a loop of
 * short waits: `curl --max-time 30 ".../wait?timeout=600000"` abandons a live waiter
 * every iteration until the cap is hit and an innocent session reports busy. Same for
 * any proxy that cuts the connection.
 *
 * ⚠️ **It must listen on the RESPONSE, not the request.** `req.raw` emits `'close'`
 * as soon as the request body has finished streaming, which on a POST is BEFORE the
 * handler ever blocks — measured at +1ms with `aborted: false`, indistinguishable
 * from a real hang-up at +0ms. Wiring the abort there cancels every send-and-wait
 * instantly and silently kills the feature (it survives on GET only because a GET has
 * no body to finish). `reply.raw` emits `'close'` both when the response completes
 * and when the socket dies, and `writableFinished` is what tells those apart: true
 * only if the response actually went out. The guard is load-bearing, not defensive.
 *
 * `app.inject()` never emits `'close'` at all, so this is only observable over real
 * HTTP — which is why the regression test for it binds a port.
 */
function abortOnClientHangUp(reply: FastifyReply): AbortController {
  const controller = new AbortController();
  reply.raw.on('close', () => {
    if (!reply.raw.writableFinished) controller.abort();
  });
  return controller;
}

/** Release only hook-dependent waits when their original provider start changes. */
function fenceHookWait(session: Session, until: readonly WaitSignal[], abort: AbortController) {
  let changed = false;
  const onChange = () => { changed = true; abort.abort(); };
  const enabled = until.includes('stop') || until.includes('blocked');
  if (enabled) session.on('workspaceHookGenerationChanged', onChange);
  return {changed: () => changed, release: () => {
    if (enabled) session.off('workspaceHookGenerationChanged', onChange);
  }};
}

type PairedWaitIntent =
  | { kind: 'output'; match: string; nocase: boolean; fromBuffer: boolean }
  | { kind: 'signal'; until: readonly WaitSignal[]; current: WaitSignal | null; fresh: boolean };

const INPUT_WAIT_HANDOFF = 'x-reverie-input-wait';
const SELECT_TERMINAL_WAIT = 'x-reverie-terminal-wait';
const waitPart = (text: string) => Buffer.from(text, 'utf16le').toString('base64');

function waitReservationId(value: unknown): number | undefined {
  if (typeof value !== 'string' || !/^[1-9]\d*$/.test(value)) return;
  const id = Number(value);
  return Number.isSafeInteger(id) ? id : undefined;
}

function waitSubject(req: FastifyRequest, session: Session, timeoutMs: number) {
  const owner = ownerFor(req);
  return {
    session: waitPart(session.id), owner: owner === undefined ? null : waitPart(owner), timeoutMs, aborted: false,
  };
}

/** Follow the admitted caller and the native runtime through asynchronous effects. */
function captureRuntimeAccess({ session, writable }: SessionAccess) {
  const selected = session.captureRuntimeSelection();
  return () => writable() && selected();
}

/** A cancelled wait can report its own end even after the pane name is reused. */
function directWaitStatus(id: string, access: SessionAccess) {
  const observe = () => ({ status: access.session.status, limitPaused: access.session.isLimitPaused });
  const initial = observe();
  if (!access.current()) throw sessionNotFoundError(id);

  return (result: SignalWaitResult | OutputWaitResult) => {
    if (access.current()) {
      const latest = observe();
      if (access.current()) return latest;
    }
    // Never return a new observation, signal or snippet from a different registration.
    const empty = 'signal' in result ? result.signal === null : !result.matched && result.snippet === null;
    if (result.ended && !result.timedOut && empty) return initial;
    throw sessionNotFoundError(id);
  };
}

function waitStatus(access: SessionAccess, paneDead: boolean) {
  const { session } = access;
  const { status, isLimitPaused: limitPaused, workspaceHookEpoch: hookEpoch } = session;
  const registration = access.waitRegistration();
  if (registration === undefined) throw sessionNotFoundError(session.id);
  return { registration, status, limitPaused, hookEpoch, paneDead };
}

function pairedInputWait(
  req: FastifyRequest, access: SessionAccess, timeoutMs: number, paneDead: boolean,
  intent: Extract<PairedWaitIntent, { kind: 'signal' }>,
) {
  if (!sessionWaits.frontOwnsWaits) return;
  const { session } = access;
  const id = waitReservationId(req.headers[INPUT_WAIT_HANDOFF]);
  const attachment = session.frontWaitAttachment();
  const recording = session.terminalWaitRecording();
  if (id === undefined || attachment === undefined || recording === undefined) return;
  const wait = waitSubject(req, session, timeoutMs);
  return { id, grant: { attachment, recording, wait, intent, ...waitStatus(access, paneDead) } };
}

/** The front supplies this header only on the private console connection. */
function sendPairedWaitGrant(
  req: FastifyRequest,
  reply: FastifyReply,
  access: SessionAccess,
  timeoutMs: number,
  paneDead: boolean,
  intent: PairedWaitIntent,
): FastifyReply | undefined {
  if (!sessionWaits.frontOwnsWaits) return;
  const { session } = access;
  const handoff = req.headers[SELECT_TERMINAL_WAIT];
  const id = waitReservationId(handoff);
  if (id === undefined && handoff !== 'renew') return;
  const attachment = session.frontWaitAttachment();
  const recording = session.terminalWaitRecording();
  if (recording === undefined) {
    if (handoff === 'renew') return reply.code(409).send(createErrorResponse(ApiErrorCode.CONFLICT, 'Terminal session was replaced'));
    return;
  }
  const grant = {
    attachment: attachment ?? null,
    recording,
    wait: waitSubject(req, session, timeoutMs),
    intent: intent.kind === 'signal' ? intent : {
      kind: 'output' as const,
      needle: waitPart(intent.match),
      nocase: intent.nocase,
      historyUnits: intent.fromBuffer ? MAX_BUFFER_SCAN_BYTES : 0,
    },
    ...waitStatus(access, paneDead),
  };
  if (id !== undefined) {
    try {
      sessionWaits.reserveFrontWait({ reserveReadWait: { id, grant } });
    } catch (error) {
      if (error instanceof WaitCapacityError) return reply.send(waitCapacityResponse(error));
      if (error instanceof TerminalLaneFault && error.statusCode === 409)
        return reply.code(409).send(createErrorResponse(ApiErrorCode.CONFLICT, error.message));
      throw error;
    }
  }
  return reply.header(SELECT_TERMINAL_WAIT, 'authorized')
    .type('application/json').send(Buffer.from(JSON.stringify(grant)));
}

/**
 * Inject the agent skill into a case on create, surfacing only the REFUSALS.
 *
 * `applyAgentSkill` declines two shapes rather than writing through them ('foreign':
 * an unmarked skills/reverie the user authored; 'symlink': the skill dir or its
 * parent is a link). Both were silent: the user flips `agentSkillEnabled` on, nothing
 * appears in the case, and there is nowhere to look for why. The ordinary outcomes
 * ('installed'/'refreshed'/'unchanged') stay unlogged since they would print on every
 * single session create.
 *
 * Injection is best-effort and stays that way: neither a refusal nor a thrown error
 * may fail the create.
 */
async function injectAgentSkill(casePath: string, dir: AgentSkillDir): Promise<void> {
  const skillDir = agentSkillDirFor(casePath, dir);
  try {
    // Claude Code loads a same-named USER-LEVEL skill (`~/.claude/skills/reverie`,
    // written once by `reverie skill install`) over the case copy injected below, so a
    // stale user copy silently replaces every fresh injection (observed 2026-08-14: an
    // old copy cost every spawned worker its lineage arc and the fast path). Keep it
    // current on the same trigger. Refresh-only + marker-guarded; quiet on refusal,
    // since a foreign user copy is the user's own authored skill, not a config error.
    await refreshUserAgentSkill();
    const result = await applyAgentSkill(casePath, true, dir);
    if (result === 'foreign') {
      console.warn(
        `[agent-skill] not injected: ${skillDir} exists but is not Reverie-managed (no marker), refusing to touch it. Remove that copy if you want the packaged skill there.`
      );
    } else if (result === 'symlink') {
      console.warn(
        `[agent-skill] not injected: ${skillDir} (or its parent) is a symlink, refusing to write through it. Replace it with a real directory to let Reverie install the skill.`
      );
    }
  } catch (err: unknown) {
    console.warn(`[agent-skill] injection failed for ${skillDir}: ${getErrorMessage(err)}`);
  }
}

// Registry workspace profiles choose authoring by creation phase. Their install
// policy delegates to hooks-config's shared setting/refresh core, also used by
// non-route creation paths. A runtime's lifecycle hook support grants no writes.

/**
 * A "Resume"/"continue" request for a NEW omp-mode session (the frontend's
 * resumeHistorySession(), or anyone hitting the API directly) carries
 * `continueSession: true` but no id — omp has none to give it, since Reverie
 * has never tracked its own conversation UUID. Left as `--continue`, that
 * picks whichever session file in the directory is newest, which silently
 * drifts to the WRONG conversation the moment a second omp session (this
 * one, a sibling worker, a stray manual run) has touched the same directory
 * more recently. Resolve the real id up front instead, same as the
 * dead-pane-respawn path in session.ts does, so even the FIRST relaunch of a
 * resumed conversation is pinned rather than guessed.
 */
export function resolveOmpConfigForCreate(
  mode: SessionMode,
  workingDir: string,
  ompConfig: OmpConfig | undefined
): OmpConfig | undefined {
  if (mode !== 'omp') return undefined;
  if (!ompConfig || ompConfig.resumeSessionId || !ompConfig.continueSession) {
    return ompConfig;
  }
  const resolvedId = findLatestOmpSessionId(workingDir);
  if (!resolvedId) {
    console.warn(
      `[Session] OMP: no session file found under ${workingDir} to pin --resume; falling back to ambiguous --continue`
    );
  }
  return resolvedId ? { ...ompConfig, resumeSessionId: resolvedId } : ompConfig;
}

/** Persist a launch seed only once that runtime's conversation is known. */
export async function persistDockerLaunchConversation(session: Session, configDir: string): Promise<void> {
  const seed = dockerLaunchConversationSeed(session);
  if (!seed) return;
  await persistDockerCaseClaudeSessionId(configDir, seed.containerName, seed.conversationId);
}

export function registerSessionRoutes(
  app: FastifyInstance,
  ctx: SessionPort & EventPort & ConfigPort & InfraPort & AuthPort & TabLayoutPort,
  options: {
    verifiedOwner?: OwnerVerifier;
    company?: CompanyService;
    /** Rooms and the audit log, for a coordinator continuing a gone agent's conversation (resume-guard.ts). */
    resumeTakeover?: { rooms: () => readonly TakeoverRoom[]; audit: (entry: Record<string, unknown>) => Promise<void> };
    /** Called when a replacement launch fails after the old session was stopped (log, audit and alert the owner). */
    onReplacementFailed?: (info: { employeeId?: string; replacedSessionIds: string[]; error: string }) => void;
    pairedFront?: boolean;
  } = {}
): void {
  const launchFlights = new (nativeOffice().OfficeLaunchFlights)();
  registerInputReceiptRoutes(app, ctx);
  const pairedFront = options.pairedFront === true;
  registerSessionSettingRoutes(app, ctx, pairedFront);
  /** Bug 11: an explicit restart by the VERIFIED OWNER records running intent through the same guarded transaction as the
   * runtime route (CompanyService.prepareRuntimeRestart): intent is claimed BEFORE the launch, an owner Stop or vacation
   * that lands mid-start cancels it and wins, a failed start rolls it back. Non-owner callers and every automatic path
   * (UI re-attach, respawn, cron, wake, observation) get no transaction and only fill missing intent. */
  const prepareSelectionIntent = (req: FastifyRequest, session: Session, original: () => boolean) => {
    const verified = () => (options.verifiedOwner ?? NO_OWNER)(req);
    return options.company && verified()
      ? options.company.prepareRuntimeRestart(session.id, ownerFor(req), () => verified() && original())
      : undefined;
  };
  /** Bug 17: the start routes the UI re-attach uses (/interactive, /shell) never start an employee the owner stopped
   * (desiredRunning false, which vacation also sets). The owner restarts it through POST /api/company/employees/:id/restart,
   * which records intent in the guarded transaction. Non-employee sessions and unknown intent are unaffected. */
  const ownerStopped = (sessionId: string): boolean =>
    !!options.company?.registeredEmployees().some((e) => e.sessionId === sessionId && e.desiredRunning === false);
  const stoppedByOwner = () =>
    createErrorResponse(ApiErrorCode.CONFLICT, 'This expert was stopped by the owner. Restart it from the Company page.');
  const replacementAdmission = (req: FastifyRequest, employeeId: string | undefined) => {
    if (!employeeId) return undefined;
    const owner = ownerFor(req),
      authorized = employeeReplacementAuthority(req, options.verifiedOwner ?? NO_OWNER);
    const assertAuthority = () => {
      if (!authorized() || ownerFor(req) !== owner)
        throw new CompanyError(
          'Employee replacement requires the verified owner or an approved plan operation; ask the owner or use the plan-move workflow',
          403
        );
    };
    assertAuthority();
    const original = options.company
      ?.registeredEmployees()
      .find((employee) => employee.id === employeeId && employee.owner === owner);
    const assert = (state?: CompanyState) => {
      assertAuthority();
      if (!original) return; // Ordinary identity validation still owns the unknown-employee response.
      const current = (state?.employees ?? options.company?.registeredEmployees() ?? []).find(
        (employee) => employee.id === employeeId && employee.owner === owner
      );
      if (
        !current ||
        current.sessionId !== original.sessionId ||
        current.sessionGeneration !== original.sessionGeneration ||
        current.bindingMigration
      )
        throw new CompanyError('The original employee binding changed before replacement', 409);
    };
    assert();
    return {
      assert,
      current: () => {
        try {
          assert();
          return true;
        } catch {
          return false;
        }
      },
    };
  };
  /** Bug 19: a VERIFIED OWNER replacing an employee's session (employeeId: POST /api/sessions, quick-start) is an
   * explicit start onto a NEW session id. It records running intent through the same guarded transaction as a CLI switch,
   * claimed AFTER the thread claim has stopped the old session (that stop records false) and BEFORE the launch. rebind()
   * keeps this one transaction; a Stop or vacation that lands mid-start still wins, a failed launch rolls back. The
   * employee's own session replacing itself, every agent caller and a vacationing employee record nothing. */
  const ownerReplacementIntent = (
    req: FastifyRequest,
    identity: { employeeId?: string; replacesSessionId?: string } | undefined
  ): RuntimeRestartIntent | undefined => {
    if (!options.company || !identity?.employeeId || !identity.replacesSessionId) return undefined;
    if (req.headers['x-reverie-parent-session'] !== undefined || !(options.verifiedOwner ?? NO_OWNER)(req)) return undefined;
    const employee = options.company
      .registeredEmployees()
      .find((e) => e.id === identity.employeeId && e.sessionId === identity.replacesSessionId);
    if (!employee || employee.onVacation) return undefined;
    return options.company.prepareRuntimeRestart(identity.replacesSessionId, ownerFor(req));
  };
  /** A launch failed after the claim stopped the session it replaces: the employee is left without a running session. Never silent. */
  const replacementFailed = (
    identity: { employeeId?: string } | undefined,
    claim: ThreadClaim,
    error: unknown
  ): void => {
    if (!claim.stopped.length || claim.released) return;
    const info = { employeeId: identity?.employeeId, replacedSessionIds: claim.stopped, error: getErrorMessage(error) };
    console.error('[replacement_failed]', JSON.stringify(info));
    options.onReplacementFailed?.(info);
  };
  class CandidateCleanupUnconfirmed extends Error {
    #session: Session; #owner: string | undefined;
    constructor(session: Session, owner: string | undefined, cause: unknown) {
      super('Candidate cleanup required: ' + getErrorMessage(cause), {cause});
      this.#session = session; this.#owner = owner;
    }
    static matches(error: unknown, session: Session, owner: string | undefined): error is CandidateCleanupUnconfirmed {
      return error instanceof CandidateCleanupUnconfirmed && #session in error
        && error.#session === session && error.#owner === owner;
    }
  }
  const retainUnconfirmedLaunch = (error: unknown, session: Session | undefined, claim: ThreadClaim, registered: () => boolean,
    identity?: {employeeId?: string; replacesSessionId?: string}, owner?: string) => {
    if (!session) return undefined;
    const binding = options.company?.replacementPublicationRecovery(error, session, identity, owner);
    const provider = error instanceof ProviderDispatchUnconfirmedError && session.providerDispatchHeld;
    const cleanup = CandidateCleanupUnconfirmed.matches(error, session, owner);
    if (!binding && !provider && !cleanup) return undefined;
    const replacementClaim = claim.retainUnconfirmed();
    const current = registered() && ctx.sessions.get(session.id) === session && session.owner === owner;
    let persistenceUnconfirmed = false;
    if (current) {
      try { ctx.persistSessionStateNow(session); } catch { persistenceUnconfirmed = true; }
    }
    return {...createErrorResponse(ApiErrorCode.CONFLICT, binding
      ? 'Employee binding publication is unconfirmed. Preserve this session and identity; do not replay the replacement.'
      : (error as Error).message),
      recoveryRequired: true, sessionId: binding?.sessionId ?? session.id, replacementClaim,
      ...(binding ? { reason: binding.reason, sourceGeneration: binding.sourceGeneration } : cleanup ? {reason: 'candidate-cleanup-unconfirmed'} : {}),
      ...(!current ? { retainedSession: 'ownership-lost' } : {}),
      ...(persistenceUnconfirmed ? { sessionPersistence: 'unconfirmed' } : {}),
      ...(identity?.employeeId ? {employeeId: identity.employeeId} : {}),
      ...(identity?.replacesSessionId ? {replacesSessionId: identity.replacesSessionId} : {}),
      reconciliation: (replacementClaim === 'held' ? 'The original replacement claim is held in this process. '
        : replacementClaim === 'ownership-lost' ? 'Original replacement claim ownership is no longer current; newer claims were not changed. '
        : 'This launch has no employee or conversation claim. ')
        + (cleanup ? 'Original candidate cleanup is not confirmed; preserve the original attempt and do not replay this replacement.'
          : binding ? 'Canonical binding reconciliation is not implemented; do not replay this replacement.'
          : 'Persisted launch reconciliation after restart is not implemented; do not replay this launch.')};
  };
  const requirePublishedSession = (registered: () => boolean) => {
    if (!registered()) throw new CompanyError('The original session registration changed', 409);
  };
  const cleanupOwnedCandidate = async (
    session: Session, owner: string | undefined, reason: string, registered: () => boolean
  ) => {
    // A known refusal cannot authorize stopping a successor that reused this SID.
    try {
      requirePublishedSession(registered);
      if (ctx.sessions.get(session.id) !== session || session.owner !== owner)
        throw new Error('original session identity changed');
      await ctx.cleanupSession(session.id, true, reason, {session, owner});
    } catch (cause) { throw new CandidateCleanupUnconfirmed(session, owner, cause); }
  };
  // A coordinator may continue a GONE agent's conversation in a room it coordinates (REVERIE_RESUME_TAKEOVER=owner turns
  // this off). Every conversation let through that way is written to the audit log before the session is created.
  // The coordinator role counts only when the caller's header and the resolved parent are the same session: a body
  // `parentSessionId` naming someone else cannot borrow their role.
  const takeoverFor = (callerId: string, header: unknown) =>
    options.resumeTakeover && header === callerId ? (id: string) => takeoverGrant(callerId, id) !== null : undefined;
  const takeoverGrant = (callerId: string, id: string) =>
    options.resumeTakeover
      ? resumeTakeoverRoom({
          policy: resolveTakeoverPolicy(),
          caller: callerId,
          id,
          sessions: [
            ...ctx.sessions.values(),
            // Rows the console did not load after a restart are gone agents too; the live row, if any, wins.
            ...Object.entries(ctx.store.getSessions() as unknown as Record<string, Record<string, unknown>>)
              .filter(([rowId]) => !ctx.sessions.has(rowId))
              .map(([rowId, row]) => persistedTakeoverSession(rowId, row)),
          ],
          rooms: options.resumeTakeover.rooms(),
        })
      : null;
  /** Audit each foreign conversation the body continues; false if the audit line could not be written (the caller then refuses). */
  const auditTakeovers = async (
    body: Parameters<typeof foreignResumes>[0],
    callerId: string,
    owns: (id: string) => boolean
  ): Promise<{ status: number; message: string } | null> => {
    const auditFailed = { status: 500, message: 'Could not write the audit line for this launch; nothing was started' };
    // An agent caller launching Codex without approvals is audited the same way (the agent runs unattended).
    if (
      options.resumeTakeover &&
      (body as { codexConfig?: { dangerouslyBypassApprovals?: boolean } }).codexConfig?.dangerouslyBypassApprovals ===
        true
    ) {
      try {
        await options.resumeTakeover.audit({ action: 'agent-bypass-approvals', by: callerId, mode: 'codex' });
      } catch {
        return auditFailed;
      }
    }
    for (const id of foreignResumes(body, owns)) {
      const grant = takeoverGrant(callerId, id);
      // The state moved between the check and now (the agent restarted, a membership changed): fail closed.
      if (!grant) return { status: 409, message: 'The takeover is no longer allowed; nothing was started' };
      try {
        await options.resumeTakeover!.audit({
          action: 'resume-takeover',
          by: callerId,
          conversation: id,
          member: grant.memberSessionId,
          roomId: grant.roomId,
          room: grant.roomName,
        });
      } catch {
        return auditFailed;
      }
    }
    return null;
  };

  // ═══════════════════════════════════════════════════════════════
  // Auth
  // ═══════════════════════════════════════════════════════════════

  // ========== Logout ==========

  app.post('/api/logout', async (req, reply) => {
    // Invalidate server-side session token (not just the browser cookie)
    const sessionToken = req.cookies[AUTH_COOKIE_NAME];
    if (sessionToken) {
      ctx.authSessions?.delete(sessionToken);
    }
    // The web-tab proxy authenticates on capabilities, not on this cookie, so a
    // logout has to retire them too or every dashboard URL opened during this
    // login keeps relaying without one (WebviewCapabilityStore.revokeOwner).
    webviewCapabilities.revokeOwner(ownerFor(req));
    htmlViewCapabilities.revokeOwner(ownerFor(req));
    reply.clearCookie(AUTH_COOKIE_NAME, { path: '/' });
    return {};
  });

  // ═══════════════════════════════════════════════════════════════
  // Session CRUD (list, create, rename, color, delete, detail)
  // ═══════════════════════════════════════════════════════════════

  // ========== Session Listing ==========

  app.get('/api/sessions', async (req, reply) => {
    const rows = ctx.sessionReads.list(getAuthUser(req));
    return reply.type('application/json; charset=utf-8').send(Buffer.from('{"success":true,"data":' + rows + '}'));
  });

  registerLegacySessionOrderRoute(app, ctx, pairedFront);

  // ========== Session Creation ==========

  app.post('/api/sessions', async (req, reply) => {
    const admitted = sessionCreateAdmission(req)?.current;
    const assertAdmission = () => {
      if (admitted && !admitted()) throw new Error('Session creation admission changed during preparation');
    };
    assertAdmission();
    const owner = ownerFor(req);
    // Global + per-user session cap.
    const capMsg = sessionCapacityMessage(ctx.sessions, owner);
    if (capMsg) return createErrorResponse(ApiErrorCode.OPERATION_FAILED, capMsg);

    const body = parseBody(CreateSessionSchema, req.body);
    if (body.attachRemoteSession)
      return retiredRemoteSession(reply);
    let replacement: ReturnType<typeof replacementAdmission>;
    try {
      replacement = replacementAdmission(req, body.employeeId);
    } catch (error) {
      return reply.code(error instanceof CompanyError ? error.status : 403)
        .send(createErrorResponse(spawnRefusalCode(error), getErrorMessage(error)));
    }
    const mode = body.mode || 'claude';
    const protocolAdmitted = captureLaunchProtocolAdmission(mode);
    const operationAdmitted = () => protocolAdmitted() && (!admitted || admitted()) && (!replacement || replacement.current());
    const assertLaunchAdmission = () => {
      replacement?.assert();
      if (!operationAdmitted()) throw new Error('Session launch protocol or admission changed during preparation');
    };
    assertLaunchAdmission();
    const parentSessionId = resolveParentSessionId(ctx, req, body.parentSessionId, owner);
    // An agent may only resume a conversation of its OWN (its row id, its native thread or an earlier one in its chain). A row created
    // "resuming" another agent's thread would pass for that agent's successor, so it is refused at the source.
    if (req.headers['x-reverie-parent-session'] !== undefined && parentSessionId) {
      const owns = (id: string) => agentOwnsConversation(ctx.sessions.get(parentSessionId), id);
      const refusal = resumeRefusalForAgent(
        body,
        owns,
        takeoverFor(parentSessionId, req.headers['x-reverie-parent-session'])
      );
      if (refusal) return reply.code(403).send(createErrorResponse(ApiErrorCode.FORBIDDEN, refusal));
      const auditRefusal = await auditTakeovers(body, parentSessionId, owns);
      if (auditRefusal) {
        return reply
          .code(auditRefusal.status)
          .send(createErrorResponse(ApiErrorCode.OPERATION_FAILED, auditRefusal.message));
      }
    }
    if (body.icon !== undefined && normalizeIcon(body.icon) === undefined) {
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Choose an icon with at most two characters');
    }
    let spawnIdentity: ReturnType<CompanyService['prepareSpawn']> | undefined;
    if (options.company && getCli(body.mode ?? 'claude')?.kind === 'agent') {
      try {
        spawnIdentity = options.company.prepareSpawn({
          owner,
          parentSessionId,
          agentCaller: req.headers['x-reverie-parent-session'] !== undefined,
          channelId: body.channelId ?? body.chatroomId,
          name: body.name,
          icon: body.icon,
          employeeId: body.employeeId,
        });
      } catch (error) {
        return createErrorResponse(spawnRefusalCode(error), getErrorMessage(error));
      }
    }
    // The top-level `model` is Claude's per-session `--model`. Every other CLI takes its model
    // in its own config object (`codexConfig.model` and so on), so a `model` here would be
    // dropped without a word; refuse it before anything is written for the session.
    if (body.model && !cliTakesSessionModel(body.mode ?? 'claude')) {
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        'model applies to claude sessions only; other CLIs take their model in their own config object, such as codexConfig.model'
      );
    }
    const workingDir = body.workingDir || process.cwd();

    // Multi-user: shell mode is arbitrary command execution as the host account,
    // gated behind the same grant as bypass (section 6.3). Resolve the owner's grant
    // from the store so a GRANTED regular user is not wrongly denied (AuthUser role alone can't tell).
    if (
      getCli(body.mode ?? 'claude')?.capabilities.privilegedCommandGate &&
      !(await canUsernameRunPrivilegedCommands(owner))
    ) {
      return createErrorResponse(ApiErrorCode.FORBIDDEN, 'Shell sessions require the can-bypass-permissions grant');
    }

    // Multi-user linchpin (section 6.2): a non-admin's workingDir must resolve
    // inside their own case space. Enforced BEFORE any disk-mutating call below so
    // a foreign path can never be written into.
    if (!isWorkingDirAllowed(getAuthUser(req), workingDir)) {
      return createErrorResponse(ApiErrorCode.FORBIDDEN, 'workingDir is outside your workspace');
    }

    // Validate workingDir exists and is a directory. Bounded: a workingDir on a
    // network mount that stopped answering must not freeze the event loop, and
    // "did not answer" is reported as such, never as "does not exist".
    if (body.workingDir) {
      const kind = await probePathKind(workingDir, { pastCap: true });
      if (kind === 'unknown') {
        return createErrorResponse(
          ApiErrorCode.OPERATION_FAILED,
          describeUnknownPath('workingDir', workingDir, { pastCap: true })
        );
      }
      if (kind === 'absent') {
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'workingDir does not exist');
      }
      if (kind !== 'directory') {
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'workingDir is not a directory');
      }
    }

    // envOverrides flow through Session → tmux setenv (ephemeral, per-session).
    //
    // For keys the caller is actively setting, strip any stale disk entry a prior
    // Reverie version may have written. Scope limited to:
    //   - Claude mode (OpenCode/Codex/Gemini/Antigravity don't read .claude/settings.local.json)
    //   - workingDir inside CASES_DIR / the per-user case space (Reverie's managed
    //     territory — we never mutate .claude/settings.local.json in arbitrary user
    //     repos that POST /api/sessions can target, as those may have hand-authored
    //     values).
    const managedCasesBase = resolveCasesDir(getAuthUser(req));
    // `!isExternalCliMode()` is byte-identical to the eight-mode `!==` chain it replaces
    // (claude and shell are the two non-external modes) and, unlike the chain, cannot fall
    // behind the next CLI added.
    const canStripDisk =
      !isExternalCliMode(body.mode ?? 'claude') &&
      body.envOverrides &&
      Object.keys(body.envOverrides).length > 0 &&
      (workingDir.startsWith(CASES_DIR + '/') || workingDir.startsWith(managedCasesBase + '/'));
    if (canStripDisk) {
      await stripCaseEnvKeys(workingDir, Object.keys(body.envOverrides!));
    }

    // Write model override to .claude/settings.local.json if provided
    if (body.modelOverride !== undefined) {
      await updateCaseModel(workingDir, body.modelOverride || null);
    }

    // Plan-usage telemetry (App Settings → header chip): no request-time field
    // here anymore, and NO disk write — a settings.local.json statusLine used
    // to take precedence over the user's own global/project statusLine for ANY
    // `claude` run in that directory, including entirely outside Reverie, with
    // no disclosure and no way to undo it (real bug, found 2026-08-31).
    // TmuxManager.createSession reads the persisted `showPlanUsageLimits`
    // setting FRESH at spawn (readPlanUsageTelemetryEnabled in hooks-config.ts)
    // and resolves it into an EPHEMERAL `claude --settings` CLI flag — never
    // written to disk, so a plain `claude` run outside Reverie is untouched —
    // and applies uniformly to every claude creation path (this route, cron,
    // quick-start), not just this one. That resolution
    // also self-heals: it strips any legacy disk-written exporter an older
    // Reverie build left behind.

    // Hooks for the workspace this session runs in (install vs refresh-only is the
    // `workspaceHooksEnabled` setting; see applyWorkspaceHooks). Never for a remote
    // attach (workingDir is a user@host:session pseudo-path — mkdir would create it
    // as a junk local dir), and only when the caller named a workingDir: the
    // process-cwd fallback is $HOME under installer-created services, and hooks
    // materializing in ~/.claude/settings.local.json was never asked for.
    let workspaceHookPreparation: WorkspaceHookPreparation | undefined;
    if (body.workingDir) {
      workspaceHookPreparation = await prepareWorkspaceHooks(workingDir, workspaceHookPolicy(body.mode ?? 'claude', 'sessionCreate'), {
        scaffold: false, enabled: () => ctx.getWorkspaceHooksEnabled(),
      });
    }

    // Refuse up front if the requested CLI cannot start, rather than spawning a pane that
    // dies on `command not found`. The message comes from the resolver, so it names where
    // resolution actually looked (server PATH, login shell, the entry's search dirs); a
    // LAUNCHER CLI answers with its own more specific reason instead — for dsh, whether the
    // binary is missing, no pane-capable profile exists, or the profile the caller NAMED
    // cannot drive a pane, which are three different things to go and fix.
    //
    // Scoped to EXTERNAL CLIs, matching what this route has always pre-flighted: claude and
    // shell deliberately fall through to tmux-manager's own not-found throw instead, and
    // pulling them forward here would change which error a missing claude produces.
    const requestedMode = body.mode ?? 'claude';
    if (getCli(requestedMode)?.capabilities.external) {
      const cliLaunchError = await resolveCliLaunchError(
        requestedMode,
        legacyConfigForMode(requestedMode, body as unknown as Record<string, unknown>)
      );
      if (cliLaunchError) {
        return createErrorResponse(ApiErrorCode.OPERATION_FAILED, cliLaunchError);
      }
    }

    // Agent skill (docs/agent-control-plan.md §2): ADD-ONLY on create, same shared-
    // workspace rationale as the statusLine above: a create must never remove the
    // skill from under other live sessions in the repo. Marker-guarded, so a user's
    // own copy is never touched. Every CLI that takes the skill gets it in the directory
    // that CLI scans (`capabilities.agentSkillDir`); the same remote and named-workingDir
    // conditions as the hooks above, and only once the launch pre-flight passed, so a
    // CLI that cannot start leaves nothing in the workspace.
    const createSkillDir = agentSkillDir(getCli(body.mode ?? 'claude')?.capabilities);
    if (body.workingDir && createSkillDir && (await ctx.getAgentSkillEnabled())) {
      await injectAgentSkill(workingDir, createSkillDir);
    }

    // A Claude resume must find its transcript in THIS session's config dir (its account), and must never fall back to a fresh
    // thread or to one of two copies that differ (a switch between accounts leaves a stale copy behind): refused with the copies
    // named, unless the caller asks to refresh from the newest (resume-guard.ts).
    const validatedResumeId = body.resumeSessionId;
    const resumeWarnings: string[] = [];
    if (validatedResumeId && getCli(body.mode ?? 'claude')?.capabilities.transcript === 'claude-jsonl') {
      const launchEnv = {
        ...(await clampEnvOverridesForOwner(owner, body.envOverrides)),
        ...subscriptionLaunch(req).env,
      };
      const home = join(process.env.HOME || '/tmp', '.claude');
      const targetDir = launchEnv.CLAUDE_CONFIG_DIR || process.env.CLAUDE_CONFIG_DIR || home;
      const accounts = join(getDataDir(), 'accounts');
      const known = [home, ...(process.env.CLAUDE_CONFIG_DIR ? [process.env.CLAUDE_CONFIG_DIR] : [])];
      try {
        for (const entry of await fs.readdir(accounts)) known.push(join(accounts, entry));
      } catch {
        // No subscription accounts.
      }
      const check = await checkClaudeResume(validatedResumeId, targetDir, known, body.refreshResumeFromNewest === true);
      if (!check.ok) {
        const code = { 404: ApiErrorCode.NOT_FOUND, 409: ApiErrorCode.CONFLICT, 422: ApiErrorCode.INVALID_INPUT }[
          check.status
        ];
        return reply.code(check.status).send(createErrorResponse(code, check.error));
      }
      if (check.refreshed)
        console.log(`[Session] Resume ${validatedResumeId}: refreshed ${check.refreshed} from the newest copy`);
      if (check.setAside) console.log(`[Session] Resume ${validatedResumeId}: set aside ${check.setAside.join(', ')}`);
      if (check.olderElsewhere) {
        console.log(
          `[Session] Resume ${validatedResumeId}: older differing copies left in other accounts: ${check.olderElsewhere.join('; ')}`
        );
        resumeWarnings.push(
          `Resumed the copy in ${targetDir}; older, different copies of this conversation are in other accounts and were not used: ${check.olderElsewhere.join('; ')}`
        );
      }
    }

    const globalNice = await ctx.getGlobalNiceConfig();
    const modelConfig = await ctx.getModelConfig();
    if (incompatibleLegacyThreadBinding(mode)) return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'The selected CLI has an incompatible legacy thread config codec');
    const launchBinding = legacyThreadBinding(mode);
    // Synced App Settings launch defaults (capabilities.launchDefaults, codex's model and
    // effort today) fill the CLI's own config object where the caller left it unset.
    const launchBody = await applyLaunchDefaults(mode, body);
    // Where a model override comes from is a capability, and the three answers are
    // genuinely different mechanisms:
    //   'flag'                 — the CLI takes --model, so read the value the caller sent
    //                            in that CLI's own config object.
    //   'claude-settings-file' — claude alone, whose persistent model is written to
    //                            <case>/.claude/settings.local.json (`modelOverride`). A
    //                            per-session `model` from the caller goes out as --model and
    //                            wins; without one, the app-wide default applies.
    //   'none'                 — shell has no model; deepseek's is a composition entry in
    //                            the profile's config tree, not a session field
    //                            (docs/deepseek-integration.md). Both get nothing.
    const modelSource = getCli(mode)?.capabilities.model;
    const model =
      modelSource?.source === 'flag'
        ? (legacyConfigForMode(mode, launchBody as unknown as Record<string, unknown>)?.[
            modelSource.param ?? 'model'
          ] as string | undefined)
        : modelSource?.source === 'claude-settings-file'
          ? body.model || modelConfig?.defaultModel || undefined
          : undefined;
    const claudeModeConfig = await ctx.getClaudeModeConfig();
    // Section 6.3: force non-granted users to a classifier-guarded mode.
    const effectiveClaudeMode = await resolveClaudeModeForUsername(claudeModeConfig.claudeMode, owner);
    // Section 6.3: clamp Codex/Gemini/Antigravity bypass switches for a non-granted owner (no-op single-user/granted).
    const {
      codexConfig: gatedCodexConfig,
      geminiConfig: gatedGeminiConfig,
      antigravityConfig: gatedAntigravityConfig,
      piConfig: gatedPiConfig,
      grokConfig: gatedGrokConfig,
      deepSeekConfig: gatedDeepSeekConfig,
    } = await _clampExternalCliBypassForOwner(
      owner,
      launchBody.codexConfig,
      launchBody.geminiConfig,
      launchBody.antigravityConfig,
      launchBody.piConfig,
      launchBody.grokConfig,
      launchBody.deepSeekConfig
    );
    const terminalHistoryConfig = await ctx.getTerminalHistoryConfig();
    // The thread is decided once, before anything is stopped: the stop removes the old record the employee's thread may come from.
    const launchThread =
      launchBinding?.kind === 'forkable-continue'
        ? typeof launchBody.openCodeConfig?.continueSession === 'string'
          ? launchBody.openCodeConfig.continueSession
          : employeeThread(ctx, spawnIdentity)
        : undefined;
    try {
      replacement?.assert();
    } catch (error) {
      return reply.code(error instanceof CompanyError ? error.status : 403)
        .send(createErrorResponse(spawnRefusalCode(error), getErrorMessage(error)));
    }
    const claim = await claimEmployeeThread(
      launchFlights,
      ctx,
      spawnIdentity,
      launchThread,
      req.headers['x-reverie-parent-session'] !== undefined,
      operationAdmitted
    );
    if ('refusal' in claim) return threadLaunchFailure(claim);
    let replacementIntent: RuntimeRestartIntent | undefined;
    let failedAt: 'intent' | 'publish' | undefined;
    let createdSession: Session | undefined;
    let publication: PublishedSession | undefined;
    const registered = () => publication?.current() === true && createdSession?.owner === owner;
    const requireCreated = () => {
      if (!createdSession || !publication || !registered()) {
        throw new CompanyError('The original session registration changed', 409);
      }
      return { session: createdSession, layout: publication.layout };
    };
    try {
      const completed = await claim.runSessionCreation(() => !publication || registered(), {
        'claim-intent': async () => {
          failedAt = 'intent';
          replacementIntent = ownerReplacementIntent(req, spawnIdentity);
          await replacementIntent?.claim();
          failedAt = undefined;
        },
        'register-session': async () => {
          // Resolve asynchronous options before the final construction check.
          const envOverrides = { ...(await clampEnvOverridesForOwner(owner, body.envOverrides)), ...subscriptionLaunch(req).env };
          assertLaunchAdmission();
          if (!claim.current()) throw new Error('The original launch reservation has expired');
          const session = new Session({
            workspaceHookPreparation,
            workingDir,
            mode,
            name: spawnIdentity?.name ?? body.name ?? '',
            mux: ctx.mux,
            useMux: true,
            niceConfig: globalNice,
            model,
            claudeMode: effectiveClaudeMode,
            allowedTools: claudeModeConfig.allowedTools,
            openCodeConfig: launchBinding?.kind === 'forkable-continue' ? withEmployeeThread(launchBody.openCodeConfig, launchThread) : undefined,
            codexConfig: launchBinding?.kind === 'nested-resume' ? gatedCodexConfig : undefined,
            geminiConfig: mode === 'gemini' ? gatedGeminiConfig : undefined,
            antigravityConfig: mode === 'antigravity' ? gatedAntigravityConfig : undefined,
            piConfig: mode === 'pi' ? gatedPiConfig : undefined,
            grokConfig: mode === 'grok' ? gatedGrokConfig : undefined,
            deepSeekConfig: mode === 'deepseek' ? gatedDeepSeekConfig : undefined,
            ompConfig: resolveOmpConfigForCreate(mode, workingDir, launchBody.ompConfig),
            resumeSessionId: validatedResumeId,
            envOverrides,
            subscriptionProfile: subscriptionLaunch(req).selection,
            effort: body.effort,
            advisorModel: body.advisorModel,
            tmuxHistoryLimit: terminalHistoryConfig.tmuxHistoryLimit,
            owner,
            parentSessionId,
          });
          bindInitialLaunchAdmission(session, protocolAdmitted);
          createdSession = session;
          try {
            const placement = body.tabGroupId ? { tabGroupId: body.tabGroupId } : undefined;
            publication = await ctx.addSession(session, placement, claim.current, undefined, 'owner');
          } catch (error) {
            // This candidate has never launched. Dispose only its own local trackers.
            if (ctx.sessions.get(session.id) !== session) await session.stop(false);
            throw error;
          }
          requirePublishedSession(registered);
          ctx.store.incrementSessionsCreated();
          ctx.persistSessionState(session);
        },
        'prepare-listeners': async () => {
          const { session } = requireCreated();
          assertLaunchAdmission();
          await ctx.setupSessionListeners(session);
          assertLaunchAdmission();
          requirePublishedSession(registered);
        },
        publish: async () => {
          const { session } = requireCreated();
          if (spawnIdentity) {
            failedAt = 'publish';
            await options.company!.completeSpawn(
              session.id,
              spawnIdentity,
              auditActor(ctx, req, owner),
              replacementIntent?.token,
              (state) => {
                requirePublishedSession(registered);
                replacement?.assert(state);
              }
            );
            failedAt = undefined;
          }
        },
      });
      if (!completed) {
        assertLaunchAdmission();
        if (publication) requirePublishedSession(registered);
        throw new Error('The original session launch reservation changed');
      }
      const { session, layout } = requireCreated();
      claim.release();
      // Pre-seed the agent skill's preamble cache so its §0 bootstrap is a two-line
      // loader (see seedAgentSessionPreamble). Local sessions of a CLI that takes the
      // skill; best-effort.
      if (agentSkillDir(getCli(mode)?.capabilities) && (await ctx.getAgentSkillEnabled())) {
        requirePublishedSession(registered);
        await seedAgentSessionPreamble(session.id);
      }
      requirePublishedSession(registered);
      getLifecycleLog().log({ event: 'created', sessionId: session.id, name: session.name });

      // Use light state for broadcast + response — buffers are fetched on-demand via /terminal.
      // Avoids serializing 2-3MB of terminal+text buffers per session creation.
      const lightState = ctx.getSessionStateWithRespawn(session);
      ctx.broadcast(SseEvent.SessionCreated, lightState);
      // A grouped creation also returns the layout that placed it, so the browser
      // draws the tab inside its group at once instead of after a re-read.
      return {
        session: lightState,
        ...(spawnIdentity ? { identity: spawnIdentity } : {}),
        ...(body.tabGroupId ? { tabLayout: layout } : {}),
        ...(resumeWarnings.length ? { warnings: resumeWarnings } : {}),
      };
    } catch (error) {
      if (failedAt === 'intent') {
        replacementIntent?.finish();
        replacementIntent = undefined;
        replacementFailed(spawnIdentity, claim, error);
        claim.release();
        return createErrorResponse(spawnRefusalCode(error), getErrorMessage(error));
      }
      const retained = retainUnconfirmedLaunch(error, createdSession, claim, registered, spawnIdentity, ownerFor(req));
      if (retained) return retained;
      if (failedAt === 'publish' && createdSession) {
        // A provider may have started. Clean up the original only, then settle its replacement intent.
        try { await cleanupOwnedCandidate(createdSession, ownerFor(req), 'spawn_failed', registered); }
        catch (cleanup) { return retainUnconfirmedLaunch(cleanup, createdSession, claim, registered, spawnIdentity, ownerFor(req)); }
      }
      await replacementIntent?.rollback().catch(() => {});
      replacementFailed(spawnIdentity, claim, error);
      claim.release();
      if (failedAt === 'publish')
        return createErrorResponse(spawnRefusalCode(error), getErrorMessage(error));
      if (error instanceof SessionCapacityError)
        return createErrorResponse(ApiErrorCode.OPERATION_FAILED, error.message);
      if (publication && !registered())
        return reply.code(409).send(createErrorResponse(ApiErrorCode.CONFLICT, 'The original session registration changed'));
      throw error;
    } finally {
      replacementIntent?.finish();
    }
  });

  // ========== Custom Model Endpoint Profiles (docs/custom-model-endpoints-plan.md) ==========
  //
  // Applies (or clears) a session's custom OpenAI-compatible endpoint selection and
  // RESTARTS the pane's CLI process — these harnesses read endpoint config at process
  // start, not per-turn, so a live hot-swap isn't possible (confirmed with the
  // maintainer). Endpoints come from the admin-configured custom-model-hosts store
  // (chunk 3's CRUD routes), never raw client-supplied env — that's what keeps this
  // route safe to let any session owner call for their own session, unlike the
  // generic envOverrides field the privilegedEnvKeys clamp exists to guard.
  //
  // ⚠️ Local sessions only for now. A remote session's `restartCli()` renders
  // `ssh ... tmux new-session -A`, which reattaches the durable remote tmux rather than
  // restarting the agent, and the env lands on the LOCAL pane running ssh, which
  // forwards nothing; docker is the same attach-or-create shape. Both used to answer
  // `restarted: true` and change nothing, so they are refused until those paths are
  // plumbed (the env would have to ride the remote/in-container launch command).
  app.post('/api/sessions/:id/custom-model', async (req, reply) => {
    const { id } = req.params as { id: string };
    const body = parseBody(CustomModelSelectionSchema, req.body, 'Invalid request body');
    const access = sessionAccessOrFail(ctx, id, req);
    const { session } = access;
    const original = captureRuntimeAccess(access);
    if (!session.remote && !session.docker) session.assertRestartCliPreflight();
    if (session.providerDispatchHeld) throw new ProviderDispatchUnconfirmedError();
    if (session.terminalInputHeld) throw new TerminalInputUnconfirmedError();

    if (session.remote || session.docker) {
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        'Custom model endpoints are not supported for remote (SSH) or Docker sessions yet'
      );
    }
    const busy = () => createErrorResponse(ApiErrorCode.SESSION_BUSY, 'Session is busy');
    if (selectionBusy(session)) return busy();
    const changedModel = () => reply.code(409).send(createErrorResponse(
      ApiErrorCode.CONFLICT, 'The session or its model changed. Check the current configuration before another switch.'
    ));

    // Endpoint reads can take seconds. Only serialize the actual configuration edit
    // and restart, and reject an old read even if the same model was reselected.
    const configure = async (apply: () => string | undefined, modelSwapInProgress?: boolean, warm?: () => void) => {
      const flight = runtimeSwitches.claimSelection(id, 'model');
      if (!flight) return changedModel();
      try {
        let runtime = original;
        let previous: string | undefined;
        const current = () => flight.current() && runtime();
        const result = await runSelection(flight.driver, ctx, session, {
          'configure-model': () => {
            if (!current() || selectionHeld(session)) return 'stale';
            session.assertRestartCliPreflight();
            if (selectionBusy(session)) return 'busy';
            if (!current()) return 'stale';
            previous = apply();
            runtime = captureRuntimeAccess(access);
            return true;
          },
          'retire-config': () => {
            if (!current()) return 'stale';
            if (previous) removeConfigDir(id, previous);
            return true;
          },
          'warm-model': () => {
            if (!current()) return 'stale';
            if (!selectionBusy(session) && !selectionHeld(session) && current()) warm?.();
            return true;
          },
        }, {
          selected: current,
          beforeLaunch: current,
          prepareIntent: () => prepareSelectionIntent(req, session, current),
        });
        if (result === 'busy') return busy();
        if (result !== 'started' && result !== 'configured') return changedModel();
        const customModel = session.customModel;
        return current() ? { customModel, restarted: result === 'started', modelSwapInProgress } : changedModel();
      } finally {
        flight.release();
      }
    };

    if ('clear' in body) {
      return configure(() => session.setCustomModel(undefined).previousConfigDir);
    }

    const entry = getCli(session.mode);
    if (!entry) {
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, `No CLI registry entry for mode ${session.mode}`);
    }
    if (entry.capabilities.customModelInjection.kind === 'unsupported') {
      return createErrorResponse(ApiErrorCode.OPERATION_FAILED, `${session.mode} has no known custom-model mechanism`);
    }

    const hosts = await readCustomModelHosts(getDataDir());
    if (!original()) return changedModel();
    const endpoint = hosts.find((h) => h.id === body.endpointId);
    if (!endpoint) {
      return createErrorResponse(ApiErrorCode.NOT_FOUND, 'Model endpoint not found');
    }
    const contextLength = endpoint.modelContextLengths?.[body.modelId];

    // Some CLIs (today: only claude) carry enough of their own fixed system-prompt/tool-
    // schema overhead that a small enough real context guarantees a first-message failure
    // no matter what CLAUDE_CODE_MAX_CONTEXT_TOKENS says — confirmed live at ~36.4K tokens
    // against a model configured with a real 16384-token context. Warn before committing
    // to a restart that's certain to fail, rather than letting the user discover it via a
    // cryptic 400 from the CLI itself. Answered by `confirmedContext` (or the legacy
    // `confirmed`, which still means both) — NOT by `confirmedSwap`: this warning is
    // about the caller's own session, and the swap warning below is about someone
    // else's, so an answer to one is not authorization to the other.
    if (!(body.confirmed || body.confirmedContext) && exceedsSafeContextFloor(entry, contextLength)) {
      return {
        requiresContextWarning: true,
        modelId: body.modelId,
        contextLength,
        minSafeContextTokens: CLAUDE_MIN_SAFE_CONTEXT_TOKENS,
      };
    }

    // llama.cpp runs exactly one model at a time; llama-swap unloads and reloads it on
    // demand, which can take anywhere from a few seconds to over a minute — long enough
    // that a session mid-swap looks indistinguishable from one that never left the native
    // backend. Feature-detected via llama-swap's own `GET /running` (a plain llama.cpp
    // server has no such endpoint and reads as `isLlamaSwap: false` — nothing to check).
    const swapStatus = await getLlamaSwapStatus(endpoint);
    if (!original()) return changedModel();
    if (selectionBusy(session)) return busy();
    const currentlyLoaded = swapStatus.running.find((r) => r.state === 'ready')?.model ?? swapStatus.running[0]?.model;
    // Distinct from targetReady below: this is ONLY about whether proceeding would evict a
    // model another session is actively using — true even if nothing is loaded at all yet
    // would be wrong here (nothing to evict), so this stays narrowly "a DIFFERENT model is
    // currently ready".
    const swapNeeded = swapStatus.isLlamaSwap && !!currentlyLoaded && currentlyLoaded !== body.modelId;
    // Whether the TARGET model itself is already the one loaded and ready — false whether
    // nothing is loaded yet, a different model is loaded, or this one is loaded but still
    // mid-load. Drives both the actual load trigger below and modelSwapInProgress in the
    // response; deliberately broader than swapNeeded, which only gates the confirmation ask.
    const targetReady = swapStatus.running.some((r) => r.model === body.modelId && r.state === 'ready');

    // Only ask when switching would actually take the model away from another session
    // that is currently using it — never just because a swap is needed at all. Answered
    // by `confirmedSwap` (or the legacy `confirmed`). ⚠ It must NOT read
    // `confirmedContext`: this check runs second, and while the two shared one flag a
    // user who clicked past a too-small-context warning had already, silently, agreed to
    // evict another session's model.
    if (swapNeeded && !(body.confirmed || body.confirmedSwap)) {
      const conflicting = [...ctx.sessions.values()].filter(
        (s) =>
          s.id !== session.id && s.customModel?.endpointId === endpoint.id && s.customModel?.modelId === currentlyLoaded
      );
      if (conflicting.length > 0) {
        // Applying a custom model is ungated for any session owner, so in multi-user
        // mode a non-admin pointing their own session at a shared endpoint must not
        // learn another user's session names in the confirm dialog — with
        // autoNameSessions on, those names are that user's own prompts. The swap is
        // still blocked pending confirmation regardless of ownership (a foreign
        // session is just as real a disruption); only which ones get NAMED is scoped.
        const requestUser = getAuthUser(req);
        const affectedSessions = conflicting
          .filter((s) => canAccessOwned(requestUser, s.owner))
          .map((s) => ({ id: s.id, name: s.name }));
        return { requiresConfirmation: true, currentlyLoadedModel: currentlyLoaded, affectedSessions };
      }
    }

    const plan = prepareCustomModelInjection(entry, endpoint, body.modelId, contextLength);
    if (plan.kind === 'unsupported') {
      return createErrorResponse(ApiErrorCode.OPERATION_FAILED, `${session.mode} has no known custom-model mechanism`);
    }
    if (plan.kind === 'invalid-model') {
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        `Model id ${JSON.stringify(body.modelId)} cannot be passed to ${session.mode} on its command line`
      );
    }
    const load = swapStatus.isLlamaSwap && !targetReady;
    return configure(() => {
      const applied = plan.apply(session.id, session.workingDir);
      const { previousConfigDir } = session.setCustomModel(
        {
          endpointId: endpoint.id,
          modelId: body.modelId,
          label: endpoint.label,
          envKeys: applied.envKeys,
          configDir: applied.configDir,
          launchModel: applied.launchModel,
        },
        applied.envOverrides
      );
      return previousConfigDir !== applied.configDir ? previousConfigDir : undefined;
    }, load, load ? () => triggerLlamaSwapLoad(endpoint, body.modelId) : undefined);
  });

  // ========== Delete Sessions ==========

  const capture = (ticket: NativeDeletionTicket) => {
    const session = ctx.sessions.get(ticket.id);
    return session ? ctx.captureSessionDeletion(session, ticket) : async () => false;
  };
  const changed = () => createErrorResponse(ApiErrorCode.CONFLICT, 'The original session changed or is already closing');
  const remove = async (req: FastifyRequest, endpoint: DeletionEndpoint) => {
    const user = getAuthUser(req);
    const decision = ctx.reviewSessionDeletion(endpoint, {
      ...sessionCaller(user),
      query: JSON.stringify(req.query), body: JSON.stringify(req.body),
    });
    switch (decision.kind) {
      case 'invalid':
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Invalid session deletion request');
      case 'absent':
        throw sessionNotFoundError((req.params as { id: string }).id);
      case 'busy':
        return changed();
      case 'detached': {
        const { id } = decision.ticket;
        const retired = ctx.retireDetachedSession(decision.ticket);
        if (retired === 'absent') throw sessionNotFoundError(id);
        if (retired === 'held' || retired === 'changed')
          return createErrorResponse(ApiErrorCode.CONFLICT, 'The saved session is being restored or has changed');
        ctx.broadcast(SseEvent.SessionDeleted, { id });
        return {};
      }
      case 'live':
        return await capture(decision.ticket)() ? {} : changed();
      case 'bulk': {
        const candidates = decision.tickets.map(capture);
        const killed = await nativeOffice().officeDeleteSelected(candidates.length, index => candidates[index]!());
        return { success: true, data: { killed } };
      }
    }
  };

  app.delete('/api/sessions/:id', req => remove(req, { kind: 'single', id: (req.params as { id: string }).id }));
  app.delete('/api/sessions', req => remove(req, { kind: 'bulk' }));

  // ========== Get Session Detail ==========

  app.get('/api/sessions/:id', async (req, reply) => {
    const { id } = req.params as { id: string };
    const paired = pairedFront && req.headers[PAIRED_SESSION_READ] === '1';
    const row = ctx.sessionReads.detail(id, getAuthUser(req), paired);
    if (row === undefined) throw sessionNotFoundError(id);
    if (paired) reply.header(PAIRED_SESSION_READ, '1');
    return row;
  });

  // ═══════════════════════════════════════════════════════════════
  // Session Data (output, run summary, active tools)
  // ═══════════════════════════════════════════════════════════════

  // ========== Get Session Output ==========

  app.get('/api/sessions/:id/output', async (req, reply) => {
    const { id } = req.params as { id: string };
    const session = findSessionOrFail(ctx, id, req);
    const snapshot = session.snapshotTextOutput?.();
    if (snapshot !== undefined) reply.header('x-reverie-recorded-output', snapshot);

    return {
      success: true,
      data: {
        textOutput: snapshot === undefined ? session.textOutput : '',
        messages: session.messages,
        errorBuffer: session.errorBuffer,
      },
    };
  });

  // ========== Get Run Summary ==========

  app.get('/api/sessions/:id/run-summary', async (req) => {
    const { id } = req.params as { id: string };
    const session = findSessionOrFail(ctx, id, req);

    const tracker = ctx.runSummaryTrackers.open(id, session.name);
    tracker.setSessionName(session.name);

    return { summary: tracker.getSummary() };
  });

  // ========== Get Active Tools ==========

  app.get('/api/sessions/:id/active-tools', async (req) => {
    const { id } = req.params as { id: string };
    const session = findSessionOrFail(ctx, id, req);

    return {
      success: true,
      data: {
        tools: session.activeTools,
      },
    };
  });

  // ═══════════════════════════════════════════════════════════════
  // Session Execution (run prompt, interactive mode, shell mode)
  // ═══════════════════════════════════════════════════════════════

  const registrationChanged = () => createErrorResponse(ApiErrorCode.CONFLICT, 'The original session registration changed');

  // ========== Run Prompt ==========

  app.post('/api/sessions/:id/run', async (req, reply) => {
    const { id } = req.params as { id: string };
    const { prompt } = parseBody(RunPromptSchema, req.body);
    const access = sessionAccessOrFail(ctx, id, req);
    const { session } = access;
    const registered = captureRuntimeAccess(access);
    const admitted = () => registered() && !ownerStopped(id);
    if (session.remote) return retiredRemoteSession(reply);
    if (ownerStopped(id)) return stoppedByOwner();
    if (session.providerDispatchHeld) return createErrorResponse(ApiErrorCode.CONFLICT, new ProviderDispatchUnconfirmedError().message);
    if (session.terminalInputHeld) return createErrorResponse(ApiErrorCode.CONFLICT, new TerminalInputUnconfirmedError().message);

    const busy = () => session.isBusy() || runtimeSwitches.has(id);
    if (busy()) {
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'Session is busy');
    }

    try { session.assertProviderLaunchAdmission(); }
    catch (error) {
      if (error instanceof WorkerViewerProviderLaunchError) return createErrorResponse(ApiErrorCode.CONFLICT, error.message);
      // Preserve the unexpected cause internally; the public body must not dump it.
      throw Object.assign(new Error('Provider launch admission could not be confirmed', {cause:error}), {
        statusCode:500,
        body:createErrorResponse(ApiErrorCode.OPERATION_FAILED,'Provider launch admission could not be confirmed; no provider launch was requested.'),
      });
    }

    if (!registered()) return registrationChanged();
    if (ownerStopped(id)) return stoppedByOwner();
    if (busy()) return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'Session is busy');
    // Run async, don't wait
    session.runPrompt(prompt, { admitted }).catch((err) => {
      if (admitted()) ctx.broadcast(SseEvent.SessionError, { id, error: err.message });
    });

    // A synchronous launch callback can replace the registration. Keep the accepted
    // response without announcing the old prompt to a new owner or inviting a retry.
    if (admitted()) ctx.broadcast(SseEvent.SessionRunning, { id, prompt });
    return {};
  });

  const startRefusal = (status: StartStatus, dispatched: boolean) => {
    if (status === 'stopped') return stoppedByOwner();
    if (status === 'busy') return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'Session is busy');
    if (status === 'forbidden') return createErrorResponse(
      ApiErrorCode.FORBIDDEN,
      dispatched ? 'The delegated start outcome requires inspection' : 'The delegated start authorization changed'
    );
    if (dispatched) return createErrorResponse(
      ApiErrorCode.CONFLICT, 'The session changed after launch. Inspect the terminal before starting it again.'
    );
    return registrationChanged();
  };

  const startAttached = async (
    req: FastifyRequest, reply: FastifyReply, kind: 'interactive' | 'shell', clearBreaker: boolean
  ) => {
    const { id } = req.params as { id: string };
    const access = sessionAccessOrFail(ctx, id, req);
    const { session } = access;
    const registered = captureRuntimeAccess(access);
    if (session.remote) return retiredRemoteSession(reply);
    const mode = session.mode;
    const delegatedStart = kind === 'interactive' ? delegatedSessionStartAdmission(req) : undefined;
    const start = runtimeSwitches.claimStart(id, () => ({
      stopped: ownerStopped(id),
      authorized: !delegatedStart || delegatedStart(),
      busy: session.isBusy(),
      registered: registered(),
    }));
    if (!start.run) return startRefusal(start.refusal, false);
    try {
      const completed = await start.run({
        // A prior PTY exit may have detached the listener wiring.
        'prepare-listeners': () => ctx.setupSessionListeners(session),
        launch: async () => {
          if (clearBreaker) session.resetRespawnBreaker();
          const admitted = () => start.current() === 'ready';
          if (kind === 'interactive') await session.startInteractive(admitted);
          else await session.startShell(admitted);
        },
        record: () => {
          getLifecycleLog().log({ event: 'started', sessionId: id, name: session.name, mode: kind === 'shell' ? 'shell' : mode });
        },
        // The new process retracts the saved pane exit before the next watcher observation.
        persist: () => ctx.persistSessionState(session),
        announce: () => ctx.broadcast(SseEvent.SessionInteractive, kind === 'shell' ? { id, mode: 'shell' } : { id }),
        publish: () => {
          const state = ctx.getSessionStateWithRespawn(session);
          if (start.current() === 'ready') ctx.broadcast(SseEvent.SessionUpdated, { session: state });
        },
      });
      const outcome = start.outcome();
      if (!completed || outcome?.status !== 'ready') {
        return startRefusal(outcome?.status ?? 'changed', outcome?.dispatched ?? false);
      }
      return {};
    } catch (err) {
      if (err instanceof ProviderDispatchUnconfirmedError && registered()) ctx.persistSessionStateNow(session);
      return createErrorResponse(ApiErrorCode.OPERATION_FAILED, getErrorMessage(err));
    } finally {
      start.release();
    }
  };

  app.post('/api/sessions/:id/interactive', async (req, reply) => {
    const clearBreaker = nativeOffice().officeDecodeInteractiveStart(JSON.stringify(req.body || {}));
    if (clearBreaker == null) return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Invalid request body');
    return startAttached(req, reply, 'interactive', clearBreaker);
  });
  app.post('/api/sessions/:id/shell', (req, reply) => startAttached(req, reply, 'shell', false));

  // ═══════════════════════════════════════════════════════════════
  // Terminal I/O (input, resize, buffer)
  // ═══════════════════════════════════════════════════════════════

  // ========== Send Input ==========

  app.post('/api/sessions/:id/input', async (req, reply) => {
    const { id } = req.params as { id: string };
    const { input, useMux, seq, clientId, wait, waitTimeout, ifIdle } = parseBody(SessionInputWithLimitSchema, req.body);
    const access = sessionAccessOrFail(ctx, id, req);
    const { session, writable: currentSession } = access;
    if (session.remote) return retiredRemoteSession(reply);
    if (browserInputNeedsReload(req, req.headers[INPUT_PROTOCOL_HEADER]))
      return reply.code(409).send({
        ...createErrorResponse(ApiErrorCode.CONFLICT, INPUT_RELOAD_MESSAGE),
        reloadRequired: true,
        recoveryRequired: true,
      });
    let currentInput = currentSession;
    const providerInputHeld = () => session.providerInputHeld !== false;
    if (providerInputHeld()) {
      // The hold releases itself once the session's own terminal shows the running agent (provider-hold-reconcile.ts).
      // Only THIS request is judged by the fresh reading: input refused earlier was never kept, so nothing is replayed.
      // The same Session can acquire a new provider during the screen read.
      // Capture its original terminal before awaiting, then require that subject
      // through dispatch, including after the update notification below.
      currentInput = session.captureInputAdmission(currentSession);
      const reconciled = await session.reconcileProviderHold();
      if (!currentSession() || (!providerInputHeld() && !currentInput()))
        return reply.code(409).send(createErrorResponse(ApiErrorCode.CONFLICT, 'The session changed while its terminal was being checked; nothing was typed'));
      if (providerInputHeld()) return providerInputHeldBody(id, reconciled);
      console.log(`[provider-hold] session ${id.slice(0, 8)} terminal check on input: ${reconciled.outcome}; input admitted, launch fence unchanged`);
      ctx.broadcast(SseEvent.SessionUpdated, { session: ctx.getSessionStateWithRespawn(session) });
    }
    if (session.terminalInputHeld) return {...createErrorResponse(ApiErrorCode.CONFLICT, new TerminalInputUnconfirmedError().message), recoveryRequired: true};
    const agentCaller =
      typeof req.headers['x-reverie-parent-session'] === 'string' && req.headers['x-reverie-parent-session'] !== '';

    const inputStr = String(input);
    if (inputStr.length > MAX_INPUT_LENGTH) {
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        `Input exceeds maximum length (${MAX_INPUT_LENGTH} bytes)`
      );
    }

    // Send-and-wait (agent orchestration). This has to be ONE endpoint rather than a
    // POST followed by GET .../wait: between the write and the session flipping to
    // `working` there is a window in which a separate wait sees the session still
    // idle and returns instantly, reporting the PREVIOUS turn as this turn's answer.
    // Registering the waiter before the write closes that window.
    const wantsWait =
      wait === true || (typeof wait === 'string' && wait.trim().length > 0) || (Array.isArray(wait) && wait.length > 0);
    let until: readonly WaitSignal[] = [];
    if (wantsWait) {
      const resolved = resolveWaitSignals(wait === true ? undefined : wait, {
        mode: session.mode,
        ...sessionHookOptions(session),
      });
      if (resolved.error) return createErrorResponse(ApiErrorCode.INVALID_INPUT, resolved.error);
      until = resolved.until;
    }

    // Reliable delivery (POST fallback when the WebSocket is down): a 2xx IS the
    // client's ACK, so a proven tagged duplicate returns 200 without a write.
    // An uncertain terminal attempt cannot be ACKed as applied or replayed.
    // Untagged requests (curl/legacy) always apply.
    const terminalScope = session.runtimeHealthScope === 'terminal';
    let inputPersistenceUnconfirmed = false;
    const unconfirmedInput = () => ({...createErrorResponse(
      ApiErrorCode.OPERATION_FAILED,
      'Input delivery is unconfirmed; it will not be replayed. Check the session before sending anything again.'
    ), recoveryRequired: true, ...(inputPersistenceUnconfirmed ? {sessionPersistence: 'unconfirmed'} : {})});
    const typedUnsentInput = () => ({
      ...createErrorResponse(ApiErrorCode.SESSION_BUSY,
        'Input text remains unsent in the composer; Enter was withheld. Do not resend the text.'),
      data: { delivered: false, typedUnsent: true },
    });
    const idleRefusal = () => createErrorResponse(ApiErrorCode.SESSION_BUSY,
      'Session is busy or has a draft in its composer; nothing was typed.');
    const rawInput = agentCaller && cliInputProtocol(session.mode).shellKeyGuard ? guardShellKey(inputStr) : inputStr;
    const admission = ctx.terminalInput.begin(session, {input: inputStr, rawInput, clientId, seq, useMux, ifIdle: ifIdle ?? undefined, agentInput: agentCaller},
      currentInput);
    if (admission.state === 'held') return unconfirmedInput();
    if (admission.state === 'pending') return {pending: true};
    if (admission.state === 'typed-unsent') return typedUnsentInput();
    if (admission.state === 'capacity') return createErrorResponse(ApiErrorCode.CONFLICT,
      'Input receipt capacity is held by unresolved operations; no new input was issued.');
    const duplicate = admission.state === 'duplicate';
    const receipt = admission.state === 'admitted' ? admission.operation : undefined;
    const inputAdmission = receipt?.admitted ?? (() => false);
    if (duplicate && !wantsWait) return {};
    if (!duplicate && ifIdle && session.isWorking) {
      receipt?.refuse();
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'Session is working; nothing was typed');
    }
    if (!duplicate && agentCaller && session.composerHeldByMove) {
      receipt?.refuse();
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'A plan move owns this session\'s composer; nothing was typed');
    }

    // Only a waiting request pays for the tmux probe: the browser's plain input path
    // (thousands of calls per session) must stay exec-free.
    // For an isolated/remote runtime, this pane is only its disposable viewer.
    // Refuse before any byte and leave a fresh seq retryable. Plain browser input
    // uses recorded facts only, retaining its exec-free path.
    if (!duplicate && terminalScope && (
      session.viewerInputHeld || session.pid == null || session.paneExit || (wantsWait && workerIsDead(ctx, session))
    )) {
      receipt?.refuse();

      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'Terminal viewer unavailable; reconnect it. Nothing was typed.');
    }
    const workerDead = wantsWait && !terminalScope && workerIsDead(ctx, session);

    const timeoutMs = clampWaitMs(waitTimeout ?? undefined);
    const intent = {
      kind: 'signal' as const, until, fresh: !duplicate,
      current: duplicate ? currentSignalFor(session, workerDead) : null,
    };
    let paired: ReturnType<typeof pairedInputWait>;
    try {
      if (wantsWait) paired = pairedInputWait(req, access, timeoutMs, workerDead, intent);
    } catch (error) {
      receipt?.refuse();
      throw error;
    }
    // Same slot leak as the GET routes: a client that gives up mid-wait would
    // otherwise hold a waiter for the full timeout. Response-side, always — see
    // abortOnClientHangUp: on THIS route a request-side listener fires the moment the
    // JSON body finishes streaming and aborts every send-and-wait before it starts.
    const abort = abortOnClientHangUp(reply);
    const hookFence = fenceHookWait(session, paired ? [] : until, abort);
    let waitPromise: Promise<SignalWaitResult> | null = null;
    if (wantsWait) {
      try {
        if (paired) {
          const { registration, attachment, recording, wait } = paired.grant;
          sessionWaits.reserveFrontWait({ reserveInputWait: { id: paired.id, scope: {
            registration, attachment, recording, wait, until, current: intent.current, fresh: intent.fresh,
          } } });
        } else waitPromise = sessionWaits.waitForSignal(id, {
          until,
          timeoutMs,
          owner: ownerFor(req),
          abortSignal: abort.signal,
          // A FRESH delivery must not be satisfied by the state the session is already
          // in: it is idle right now, which is precisely why we are typing at it.
          // A DUPLICATE has no new turn coming, so it answers from the current state
          // instead of blocking for a transition that already happened.
          requireTransition: intent.fresh,
          currentSignal: intent.current,
          pane: waitPaneProbe(ctx, session),
        });
      } catch (err) {
        // Admission failed before any terminal dispatch, so this input can be retried.
        if (!duplicate) receipt?.refuse();
        hookFence.release();
        if (err instanceof WaitCapacityError) {
          return waitCapacityResponse(err);
        }
        throw err;
      }
    }
    try {

    // Write input to PTY. Direct write is synchronous; writeViaMux
    // (tmux send-keys) is fire-and-forget to avoid blocking the HTTP response.
    // Every write here is `fromUser`: this route carries a person's prompt, or an
    // agent's on their behalf, so it may name the tab (cron and
    // approvals write through the session directly and never say so).
    //
    // Local PTY failures retain their historical rollback. A failed terminal
    // transport may already have typed text, so its seq stays spent and its
    // receipt stays unconfirmed. A move gate that typed nothing is retryable.
    let terminalWriteUnconfirmed = false;
    const reportUnconfirmed = (cause: unknown) => {
      if (terminalWriteUnconfirmed) return;
      terminalWriteUnconfirmed = true;
      inputPersistenceUnconfirmed = receipt?.unconfirmed(cause, ctx).persistenceUnconfirmed === true;
    };
    const undoOnFailure = () => {
      // The original native receipt decides whether there is unsent text.
      if (terminalWriteUnconfirmed || receipt?.notIssued || receipt?.held || receipt?.typedUnsent) return;
      if (terminalScope && !heldByMove && !heldByDecision && !idleRefused) {
        reportUnconfirmed(new TerminalInputUnconfirmedError());
        return;
      }
      receipt?.refuse();
    };

    // Whether the bytes actually reached a write path. Only meaningful on the wait
    // path (the fire-and-forget branches return before the response is built), and
    // reported there instead of the old `!duplicate`: a PTY that has exited fails
    // BOTH writes, and telling the caller "delivered, but it timed out" points it at
    // the wrong recovery — wait longer, when the truth is "restart the worker".
    let delivered = false;
    let idleRefused = false;
    // An agent's write refused before any byte because a plan move took the composer after the early check above while the write was being prepared: busy, with the seq handed back for a retry once the move is done.
    let heldByMove = false;
    let heldByDecision = false;
    const decisionRefusal = () => createErrorResponse(ApiErrorCode.SESSION_BUSY,
      'The provider is waiting at a decision screen. Automated input is held.');
    const muxFailure = (cause: unknown): false => {
      if (cause instanceof TerminalInputUnconfirmedError || session.terminalInputHeld) {
        reportUnconfirmed(cause);
      }
      return false;
    };

    const writeRaw = async (): Promise<boolean> => {
      try {return await receipt?.writeRaw(rawOptions) ?? false;} catch (cause) {return muxFailure(cause);}
    };

    // A plain prompt (`<text>\r`) goes through the mux even when the caller did not
    // ask for it: written straight into the pane it arrives as one burst, and Claude
    // Code takes a long burst as a paste whose `\r` becomes a newline, so the prompt
    // sat unsent (see isPlainPromptInput). The mux path types the text, presses Enter
    // separately and arms the SubmitVerifier. An explicit `useMux: false` keeps the
    // raw write for a caller that really wants it.
    const autoMux = useMux === undefined && receipt?.useMux === true;
    // An agent's `send` (the request names its calling session) must not trip OpenCode's "!" shell-mode key;
    // a person's own typing, which names no session, is left exactly as typed.
    // An agent's write also answers to a plan move's hold at the write itself (agentInput); a person's typing does not.
    const agentHold = agentCaller ? {
      agentInput: true,
      onMoveHeld: () => { heldByMove = true; },
      onDecisionHeld: () => { heldByDecision = true; },
    } : {};
    const muxOptions = agentCaller
      ? { fromUser: true, admitted: inputAdmission, opencodeGuard: true, ...agentHold }
      : { fromUser: true, admitted: inputAdmission };
    // The direct PTY writes (a mux failure's fallback, an explicit raw write) carry the same text: an agent's goes in without "!".
    const rawOptions = { fromUser: true, admitted: inputAdmission, ...agentHold };
    // A terminal failure may have typed text: never replay through another write path.
    // Local fallback still respects the existing typed-unsent and move gates.
    const mayFallBack = () => !terminalWriteUnconfirmed && !terminalScope && !receipt?.typedUnsent && !heldByMove && !heldByDecision &&
      !receipt?.notIssued && !receipt?.held;

    if (workerDead && !duplicate) {
      // An observed direct-provider dead pane is refused before any effect.
      // Never write first and then refund a confirmed original receipt.
      receipt?.refuse();
    } else if (duplicate) {
      // Redelivery of an already-applied input: skip the write, but still honor the
      // wait, since the caller's question ("tell me when this settles") is unanswered.
    } else if (ifIdle) {
      // Idle-only (agent wake): through the mux with an empty composer required, and no raw fallback, so a session that
      // just started a turn or holds a draft gets nothing typed.
      delivered = await receipt!
        .writeMux({ ...muxOptions, requireEmptyComposer: true, requireIdle: true,
          onIdleRefused: () => { idleRefused = true; } })
        .catch(muxFailure);
      // Typed but Enter withheld is not "nothing was typed": the text sits unsent in the composer, so the seq stays spent
      // and a retry cannot type it a second time.
      if (!delivered) undoOnFailure();
    } else if ((useMux || autoMux) && wantsWait) {
      // The response is already staying open for the wait, so the tmux write can be
      // awaited here. This is the ONE path where a writeViaMux failure is observable.
      const ok = await receipt!.writeMux(muxOptions).catch(muxFailure);
      if (ok) {
        delivered = true;
      } else if (mayFallBack()) {
        console.warn(`[Server] writeViaMux failed for session ${id}, falling back to direct write`);
        delivered = await writeRaw();
        if (!delivered) undoOnFailure();
      } else undoOnFailure();
    } else if (autoMux) {
      // Awaited, unlike the explicit useMux branch below. This shape also reaches here
      // from the browser's POST fallback, which sends its frames one at a time and
      // waits for each 2xx; answering only once Enter has gone out is what keeps the
      // next keystroke from overtaking it.
      const ok = await receipt!.writeMux(muxOptions).catch(muxFailure);
      if (!ok && mayFallBack()) {
        console.warn(`[Server] writeViaMux failed for session ${id}, falling back to direct write`);
        if (!await writeRaw()) undoOnFailure();
      } else if (!ok) undoOnFailure();
    } else if (useMux) {
      // Historical fire-and-forget: a 2xx accepts a still-pending write, it does
      // not confirm delivery. Only local failures may use the raw fallback;
      // terminal receipts settle asynchronously without replaying input.
      receipt!
        .writeMux(muxOptions)
        .then(async (ok) => {
          if (ok) return;
          if (!mayFallBack()) return undoOnFailure();
          console.warn(`[Server] writeViaMux failed for session ${id}, falling back to direct write`);
          if (!await writeRaw()) undoOnFailure();
        })
        .catch(async (cause) => {
          muxFailure(cause);
          if (mayFallBack() && await writeRaw()) return;
          undoOnFailure();
        });
    } else {
      // A known missing PTY is retryable, never a delivery acknowledgement.
      delivered = await writeRaw();
      if (!delivered) undoOnFailure();
    }
    // A callback alone cannot settle an async writer: a later error still dominates.
    if (!wantsWait && receipt?.pending) return {pending: true};

    // An idle-only write (agent wake) was awaited above, so its outcome is known even without a wait: a refusal (a turn
    // just started, or a draft in the composer) must not read as accepted.
    if (receipt?.held) {
      if (wantsWait) abort.abort();
      return {...createErrorResponse(ApiErrorCode.CONFLICT,
        'The original input receipt is held and will not be replayed.'), held: true, recoveryRequired: true};
    }
    if (heldByMove) {
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'A plan move owns this session\'s composer; nothing was typed');
    }
    if (receipt?.typedUnsent) return typedUnsentInput();
    if (heldByDecision) return decisionRefusal();
    if (terminalScope && idleRefused) return idleRefusal();
    if (terminalWriteUnconfirmed) return unconfirmedInput();
    if ((!wantsWait || terminalScope) && receipt?.notIssued) return {...createErrorResponse(ApiErrorCode.SESSION_BUSY,
      'Input was not issued because the terminal is unavailable or not accepting input; retry the same request when available.'),
      data: {delivered: false}};
    if (!wantsWait) return ifIdle ? { delivered } : {};

      // `send-keys` SUCCEEDS against a dead pane — tmux is happy to write into a corpse
      // — so a truthful `delivered` cannot come from the write's return value alone.
      // This is the case the field exists for: "delivered, but it timed out" tells an
      // agent to wait longer when the truth is "restart the worker".
      // Nothing was written and nothing will be: no turn is coming, so blocking for the
      // full timeout would only delay the caller's real recovery by up to ten minutes.
      // Releasing the waiter also hands its slot back immediately.
      const selfReleased = !delivered && !duplicate;
      if (selfReleased) abort.abort();

      if (!selfReleased && !currentSession()) return unconfirmedInput();
      if (terminalScope && !delivered && !duplicate) return unconfirmedInput();
      if (paired) {
        return reply.header(INPUT_WAIT_HANDOFF, 'authorized').type('application/json').send(Buffer.from(JSON.stringify({
          grant: paired.grant, delivery: { delivered, duplicate, workerDead, terminalScope },
        })));
      }

      const result = await waitPromise!;
      if (!access.current()) {
        if (selfReleased) throw sessionNotFoundError(id);
        return unconfirmedInput();
      }
      if (terminalScope && (result.signal === 'exit' || result.ended)) {
        return createErrorResponse(
          ApiErrorCode.OPERATION_FAILED,
          'The input write was accepted, but completion is unconfirmed after terminal interruption. Do not replay it.'
        );
      }
      return {
        success: true,
        data: {
          delivered,
          duplicate,
          // The pane's own liveness, so a failed write is not mistaken for a dead worker: during a broker or website
          // pause the write fails while the worker keeps running, and restarting it would cut a live turn.
          workerDead,
          status: session.status,
          limitPaused: session.isLimitPaused,
          // Identical `wait` object to the two GET endpoints, so one client helper
          // reads all three, `timeoutMs` (post-clamp) included.
          //
          // `aborted` is the CLIENT-facing "you hung up, nobody is reading this", and
          // by that definition it is unobservable — which is exactly what the API
          // reference promises. The abort above is the server releasing its own waiter
          // on a delivery that failed, and the client IS reading this response, so
          // reporting `aborted: true` there would break that promise and hand an agent
          // a second, contradictory reason for the same outcome. `delivered: false`
          // already says what happened; `ended` says the wait was released early.
          wait: { ...result, aborted: selfReleased || hookFence.changed() ? false : result.aborted, until: [...until] },
        },
      };
    } finally {
      hookFence.release();
      abort.abort();
    }
  });

  // ========== Wait For A Signal (agent orchestration) ==========
  //
  // A bounded long-poll: block until the session hits one of `until`, then answer.
  // This exists because SSE is the only "tell me when" channel Reverie has, and an
  // agent driving the API from a shell tool cannot hold a stream and parse events
  // inline. See docs/agent-control-plan.md.
  //
  // A TIMEOUT IS A 200, not an error: callers are expected to loop over short waits
  // (proxies such as `tailscale serve` cut idle connections), and turning every poll
  // boundary into a 4xx would make that loop indistinguishable from a real failure.

  app.get('/api/sessions/:id/wait', async (req, reply) => {
    const { id } = req.params as { id: string };
    const query = parseWaitQuery(SessionWaitQuerySchema, req.query, 'wait');
    const access = sessionAccessOrFail(ctx, id, req);
    const { session } = access;

    // An agent polls this URL in a loop with identical parameters. Any intermediary
    // applying heuristic freshness to the 200 would serve the stored `timedOut:true`
    // body to the next iteration instantly, turning the loop into a busy spin that
    // never observes the signal.
    reply.header('Cache-Control', 'no-store');
    const timeoutMs = clampWaitMs(query.timeout);
    const fresh = query.fresh === '1' || query.fresh === 'true';
    if (req.headers[SELECT_TERMINAL_WAIT] === 'renew') {
      const dead = workerIsDead(ctx, session);
      const probe = sendPairedWaitGrant(req, reply, access, timeoutMs, dead, {
        kind: 'signal', until: [], current: currentSignalFor(session, dead), fresh,
      });
      if (probe) return probe;
    }

    // Shared with the `wait` field on POST .../input: unknown token is a 400,
    // hook-only signals are rejected explicitly but dropped from the default.
    const { until, error } = resolveWaitSignals(query.until, { mode: session.mode, ...sessionHookOptions(session) });
    if (error) return createErrorResponse(ApiErrorCode.INVALID_INPUT, error);

    // The value actually applied after clamping, echoed below: a caller that asked
    // for 30 minutes and silently got 10 could not otherwise tell a poll boundary
    // from a wedged worker, and would kill a session that was working fine.
    const dead = workerIsDead(ctx, session);
    const currentSignal = currentSignalFor(session, dead);
    const native = sendPairedWaitGrant(req, reply, access, timeoutMs, dead, {
      kind: 'signal', until, current: currentSignal, fresh,
    });
    if (native) return native;

    // Free the waiter when the caller hangs up; the response can no longer be sent by
    // then, so freeing the slot is the entire purpose.
    const abort = abortOnClientHangUp(reply);
    const hookFence = fenceHookWait(session, until, abort);

    try {
      const finishStatus = directWaitStatus(id, access);
      const result = await sessionWaits.waitForSignal(id, {
        until,
        timeoutMs,
        owner: ownerFor(req),
        abortSignal: abort.signal,
        requireTransition: fresh,
        pane: waitPaneProbe(ctx, session),
        // Read BEFORE awaiting: this is the state the caller is asking about.
        currentSignal,
      });

      return {
        success: true,
        data: {
          sessionId: id,
          // Distinguish a usage-limit pause from a stall after a timeout.
          ...finishStatus(result),
          // One shape across all three endpoints, so a single `is_done(resp)` helper
          // works against any of them. `result.timeoutMs` is the value actually
          // applied after clamping, which is what makes the clamp observable.
          wait: { ...result, aborted: hookFence.changed() ? false : result.aborted, until: [...until] },
        },
      };
    } catch (err) {
      if (err instanceof WaitCapacityError) return waitCapacityResponse(err);
      throw err;
    } finally {
      hookFence.release();
    }
  });

  // ========== Wait For Output (agent orchestration) ==========
  //
  // The companion to /wait: block until a literal string appears in this session's
  // output. Same 200-on-timeout contract. The front feeds waits from attached
  // terminals. The terminal listener feeds waits for direct clients.
  //
  // ⚠️ A tmux repaint replays text already on screen, so `from=now` can match
  // something printed before the request. Callers need a marker unique per call.

  app.get('/api/sessions/:id/wait-output', async (req, reply) => {
    const { id } = req.params as { id: string };

    // Reject `regex` loudly instead of ignoring it. Matching is deliberately literal
    // (no ReDoS surface on a caller-supplied pattern over a live stream), and an agent
    // that assumed otherwise would silently wait on the wrong thing.
    if (req.query && typeof req.query === 'object' && 'regex' in req.query) {
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        'regex is not supported; use match=<literal substring> (optionally with nocase=1)'
      );
    }

    const query = parseWaitQuery(SessionWaitOutputQuerySchema, req.query, 'wait-output');
    const access = sessionAccessOrFail(ctx, id, req);
    const { session } = access;

    // Same reason as /wait: this URL is polled in a loop with identical parameters.
    reply.header('Cache-Control', 'no-store');

    const timeoutMs = clampWaitMs(query.timeout);
    const owner = ownerFor(req);
    if (req.headers[SELECT_TERMINAL_WAIT] !== undefined) {
      const native = sendPairedWaitGrant(req, reply, access, timeoutMs, workerIsDead(ctx, session), {
        kind: 'output', match: query.match, nocase: query.nocase === '1' || query.nocase === 'true',
        fromBuffer: query.from === 'buffer',
      });
      if (native) return native;
    }
    const abort = abortOnClientHangUp(reply);

    try {
      // Refuse excess waits before reading any history.
      sessionWaits.assertCapacity(id, owner);

      const paired = sessionWaits.frontOwnsWaits;
      const recording = paired ? session.terminalWaitRecording() : undefined;
      const fromBuffer = query.from === 'buffer';
      if (fromBuffer && paired && recording === undefined)
        throw new TerminalLaneFault(503, 'Terminal wait history is unavailable');

      const finishStatus = directWaitStatus(id, access);
      const result = await sessionWaits.waitForOutput(id, {
        match: query.match,
        nocase: query.nocase === '1' || query.nocase === 'true',
        timeoutMs,
        owner,
        abortSignal: abort.signal,
        pane: waitPaneProbe(ctx, session),
        initialText: fromBuffer && !paired ? session.terminalBuffer.slice(-MAX_BUFFER_SCAN_BYTES) : undefined,
        history: recording === undefined ? undefined : { recording, units: fromBuffer ? MAX_BUFFER_SCAN_BYTES : 0 },
      });

      return {
        success: true,
        data: {
          sessionId: id,
          ...finishStatus(result),
          // Same envelope as /wait; this one carries `matched`/`snippet`/`match`
          // where the signal wait carries `signal`/`until`.
          wait: { ...result, match: query.match },
        },
      };
    } catch (err) {
      if (err instanceof WaitCapacityError) return waitCapacityResponse(err);
      throw err;
    }
  });

  // ========== Send Composer Newline ==========
  app.post('/api/sessions/:id/send-key', async (req, reply) => {
    const { id } = req.params as { id: string };
    const body = req.body as Record<string, unknown>;
    const key = typeof body?.key === 'string' ? body.key : '';

    if (key !== 'S-Enter' && key !== 'C-Enter') {
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, `Key not allowed: ${key}`);
    }

    const { session, writable: currentSession } = sessionAccessOrFail(ctx, id, req);
    if (session.remote) return retiredRemoteSession(reply);
    if (!session.muxName) {
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'No tmux session');
    }

    const parent = req.headers['x-reverie-parent-session'];
    const agent = typeof parent === 'string' && parent !== '';
    const current = () => currentSession()
      && session.providerInputHeld === false && !session.terminalInputHeld && !session.viewerInputHeld
      && (!agent || !session.composerHeldByMove);
    const admitted = session.captureInputAdmission(current);
    const chord = key === 'C-Enter' ? 'line-feed' : getCli(session.mode)?.capabilities.newline ?? 'line-feed';
    const bytes = chord === 'esc-enter' ? '\x1b\r' : '\n';
    if (agent && session.refusesAgentDecisionInput(bytes)) {
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'The provider is waiting at a decision screen. Automated input is held.');
    }
    const native = session.rawInputHasNativeOutcome;
    let outcome: Effected | 'held' = 'refused';
    if (admitted()) {
      outcome = native ? await session.writePairedNewline(chord, admitted) : await ctx.mux.sendNewline(id, chord, admitted);
    }
    if (outcome === 'held') {
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'A previous terminal input is still held. Nothing was typed.');
    }
    if (outcome === 'refused') {
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, 'The terminal is unavailable for input. Nothing was typed.');
    }
    if (outcome === 'unconfirmed' || !admitted()) {
      let persistenceUnconfirmed = false;
      if (!native) {
        session.holdUnconfirmedInput();
        if (currentSession()) {
          try { ctx.persistSessionStateNow(session); } catch { persistenceUnconfirmed = true; }
        }
      }
      return {
        ...createErrorResponse(ApiErrorCode.OPERATION_FAILED, new TerminalInputUnconfirmedError().message),
        recoveryRequired: true,
        ...(persistenceUnconfirmed ? { sessionPersistence: 'unconfirmed' } : {}),
      };
    }
    session.trackUserInput(bytes);
    return {};
  });

  // ========== Resize Terminal ==========

  app.post('/api/sessions/:id/resize', async (req, reply) => {
    const { id } = req.params as { id: string };
    const { cols, rows, viewportType, force } = parseBody(ResizeSchema, req.body);
    const { session, writable } = sessionAccessOrFail(ctx, id, req);

    if (req.headers['x-reverie-terminal-resize'] === '1') {
      const scope = session.frontTerminalResizeScope?.();
      if (scope) {
        const viewport = viewportType === 'desktop' ? 'desktop' : viewportType ? 'small' : 'unspecified';
        const handoff = JSON.stringify({ ...scope, cols, rows, viewport, force: force ?? false });
        if (!writable()) return registrationChanged();
        reply.header('x-reverie-terminal-resize', handoff);
        return {};
      }
    }
    if (!writable()) return registrationChanged();
    session.resize(cols, rows, { viewportType, force });
    // Answer with the geometry the PTY ACTUALLY holds, which is not always the
    // one asked for: `Session.resize` declines small-viewport requests while a
    // desktop connection holds an active sizing claim. A browser terminal left
    // at a shape the PTY refused renders garbled output, not merely wrong-sized
    // output, so the client adopts this (issue #464). A session with no pane
    // reports nothing rather than the constructor defaults — see `ptyGeometry`.
    const geometry = session.ptyGeometry ?? {};
    return writable() ? geometry : registrationChanged();
  });

  // ========== Get Last Response (from transcript JSONL) ==========

  async function resolveActiveClaudeSessionIdFromHistory(
    read: SessionResponseRead,
    projectsDir: string,
  ): Promise<string | null> {
    const { session } = read;
    // A pane's own hook is stronger than a history match.
    const submitAt = session.lastSubmitAt;
    if (session.claudeSessionIdIsFirstHand || !submitAt) return null;
    const known = read.known(projectsDir, submitAt);
    if (known) return known;

    const original = session.claudeSessionId;
    const workingDir = session.workingDir;
    const siblingConversations: string[] = [];
    const siblingTimestamps: number[] = [];
    for (const sibling of ctx.sessions.values()) {
      if (sibling.id === session.id || sibling.workingDir !== workingDir) continue;
      if (sibling.claudeSessionId) siblingConversations.push(sibling.claudeSessionId);
      if (sibling.lastSubmitAt) siblingTimestamps.push(sibling.lastSubmitAt);
    }
    const candidate = await nativeOffice().officeCorrelateClaudeTranscript(
      join(homedir(), '.claude', 'history.jsonl'),
      projectsDir,
      { current: original || session.id, workingDir, timestamp: submitAt, siblingConversations, siblingTimestamps },
    );
    if (!candidate || session.claudeSessionId !== original ||
        session.claudeSessionIdPending || session.claudeSessionIdIsFirstHand)
      return null;
    return read.remember(projectsDir, submitAt, candidate) ? candidate : null;
  }

  app.get('/api/sessions/:id/last-response', async (req) => {
    const { id } = req.params as { id: string };
    const read = ctx.sessionReads.response(id, () => getAuthUser(req));
    if (!read) throw sessionNotFoundError(id);
    const { session, current } = read;
    const query = req.query as { context?: string };
    const full = query.context === 'full';
    const context = query.context === 'turn' ? 'turn' : full ? 'full' : 'latest';
    const empty = context === 'latest' ? { text: '', timestamp: '' } : { text: '', timestamp: '', messages: [] };

    // Codex sessions don't write to ~/.claude/projects — their transcripts
    // live in ~/.codex/sessions/**. Branch to a Codex-specific reader so the
    // response-viewer works for Codex panes too.
    if (getCli(session.mode)?.capabilities.transcript === 'codex-rollout') {
      return await readCodexLastResponse(read, full);
    }

    // DeepSeek Harness writes a real structured transcript under
    // `$DSH_HOME/sessions/**`, so read that rather than segmenting the pane.
    // ⚠️ For dsh the pane fallback is not merely coarse, it is WRONG: dsh-TUI
    // paints a full-screen splash, and the segmenter served its ASCII-art logo
    // back as the worker's answer (measured), which an agent polling for a
    // reply reads as a reply. So an EMPTY transcript result still wins over the
    // pane — "nothing said yet" is the honest answer. Only `null`, meaning a
    // Node too old to decode zstd, falls through to the segmenter below.
    // ⚠️ Local sessions only: a docker case's harness writes its transcript
    // inside the CONTAINER's ~/.dsh (the workspace bind-mount does not cover
    // it) and a remote-SSH case's lives on the remote host, so the local
    // reader would scan a $DSH_HOME that can never hold this session's file
    // and return "nothing said yet" forever — an agent polling that worker
    // would starve on an answer that exists. Those configurations keep the
    // pane segmenter below: coarse, but the real conversation.
    if (getCli(session.mode)?.capabilities.transcript === 'deepseek-zstd' && !session.docker && !session.remote) {
      const transcript = await readDeepSeekLastResponse(session, { blocks: full });
      if (!current()) return empty;
      if (transcript) {
        return {
          text: transcript.text,
          timestamp: transcript.timestamp,
          hasContext: transcript.text.length > 0 || transcript.blocks.length > 0,
          messages: full ? transcript.blocks : undefined,
        };
      }
    }

    // OpenCode / Gemini / Antigravity / Pi render their own TUIs and write no
    // Claude transcript, so the scan below finds nothing and the response viewer
    // renders permanently empty for them. Segment the terminal buffer instead —
    // the pane IS the transcript for these CLIs. Codex is already handled above,
    // where a real rollout file is the better source.
    if (isExternalCliTranscriptMode(session.mode)) {
      const blocks = parseExternalCliTranscript(session.terminalBuffer, session.mode);
      if (!current()) return empty;
      return {
        text: getLastTranscriptResponse(blocks),
        timestamp: '',
        hasContext: blocks.length > 0,
        messages: full ? blocks : undefined,
      };
    }

    // No website-side guess can identify the runtime selector's choice. Even
    // an existing SID transcript may be a different candidate from its seed.
    if (session.claudeSessionIdPending) {
      return { ...empty, hasContext: false, claudeSessionIdPending: true };
    }

    // Scan ~/.claude/projects/*/ for the transcript file
    const projectsDir = join(process.env.HOME || '/tmp', '.claude', 'projects');
    const beforeHistory = session.claudeSessionId;
    const mayAdopt = ctx.captureSessionRegistration(session);

    // Adopt the current conversation id if the user ran `/clear` — Claude CLI's
    // interactive PTY emits no JSON on stdout, so without this lookup the
    // stored id stays pinned to the pre-/clear transcript.
    const activeId = await resolveActiveClaudeSessionIdFromHistory(read, projectsDir);
    if (!current() || session.claudeSessionIdPending || session.claudeSessionId !== beforeHistory) return empty;
    if (activeId && activeId !== session.claudeSessionId) {
      if (session.claudeSessionIdIsFirstHand || !mayAdopt()) return empty;
      session.adoptClaudeSessionId(activeId);
      // Flush the Enter that vouched for this adoption to state.json. A `/clear`
      // emits no completion event, so without this the anchor could still be
      // unpersisted when the server restarts — and recovery would fall back to
      // the launch conversation.
      ctx.persistSessionState(session);
      // Docker sessions: keep the case's resume seed following the live conversation.
      if (session.docker) {
        void persistDockerCaseClaudeSessionId(REVERIE_CONFIG_DIR, session.docker.containerName, activeId).catch(
          () => {}
        );
      }
    }

    const beforeSelection = session.claudeSessionId;
    const transcript = await nativeOffice().officeFindClaudeTranscript(projectsDir, beforeSelection || session.id, session.id);
    if (!transcript || !current() || session.claudeSessionIdPending || session.claudeSessionId !== beforeSelection) return empty;

    if (transcript.sessionId !== session.claudeSessionId && transcript.sessionId !== session.id) {
      if (session.claudeSessionIdIsFirstHand || !mayAdopt()) return empty;
      session.adoptClaudeSessionId(transcript.sessionId);
      if (session.docker) {
        void persistDockerCaseClaudeSessionId(
          REVERIE_CONFIG_DIR,
          session.docker.containerName,
          transcript.sessionId
        ).catch(() => {});
      }
    }

    const beforeRead = session.claudeSessionId;
    try {
      const response = await nativeOffice().officeReadClaudeResponse(transcript.path, context);
      return current() && !session.claudeSessionIdPending && session.claudeSessionId === beforeRead ? JSON.parse(response) : empty;
    } catch {
      return empty;
    }
  });

  async function readCodexLastResponse(read: SessionResponseRead, full: boolean) {
    const empty = full ? { text: '', timestamp: '', messages: [] } : { text: '', timestamp: '' };
    const { session } = read;
    const lastSubmitAt = session.lastSubmitAt;
    const resumeSessionId = session.codexConfig?.resumeSessionId;
    const siblingSubmits: number[] = [];
    for (const sibling of ctx.sessions.values()) {
      if (sibling.id !== session.id && sibling.lastSubmitAt &&
          getCli(sibling.mode)?.capabilities.transcript === 'codex-rollout') {
        siblingSubmits.push(sibling.lastSubmitAt);
      }
    }
    const codexHome = process.env.CODEX_HOME || join(process.env.HOME || '/tmp', '.codex');
    try {
      const response = await read.codex(codexHome, {
        workingDir: session.workingDir,
        lastSubmitAt: lastSubmitAt ?? 0,
        resumeId: resumeSessionId,
        siblingSubmits,
      }, full);
      return response != null && read.current() ? JSON.parse(response) : empty;
    } catch {
      return empty;
    }
  }

  // The paired front owns the public stream. This private round trip uses the
  // same session authorization as a replay, including revocation.
  app.get('/api/sessions/:id/terminal/stream', async (req, reply) => {
    const { id } = req.params as { id: string };
    const { session, current } = sessionAccessOrFail(ctx, id, req);
    const recording = req.headers['x-reverie-terminal-view'] === '1'
      ? session.frontTerminalStreamHandle() : undefined;
    if (!current()) throw sessionNotFoundError(id);
    if (recording === undefined) return reply.code(503).send({
      success: false, error: 'Terminal stream is unavailable', errorCode: 'SERVICE_UNAVAILABLE',
    });
    return reply.header('x-reverie-terminal-view', recording).code(204).send();
  });

  // ========== Get Terminal Buffer ==========

  // Query params:
  //   tail=<bytes> - Only return last N bytes (faster initial load)
  //   full=1       - Explicitly request the entire tmux scrollback (COD-47)
  //   alt=recording - With full=1: if the pane is in the alternate screen, load
  //                  the visible frame over the byte recording instead
  app.get('/api/sessions/:id/terminal', async (req, reply) => {
    const routeStartedAt = performance.now();
    const { id } = req.params as { id: string };
    const query = req.query as { tail?: string; full?: string; lines?: string; alt?: string };
    const { session, current: sessionIsCurrent } = sessionAccessOrFail(ctx, id, req);
    const deleted = () => reply.code(404).send(createErrorResponse(ApiErrorCode.NOT_FOUND, 'Session not found'));

    const settingsStartedAt = performance.now();
    const { tmuxHistoryLimit, terminalBufferMaxBytes } = await ctx.getTerminalHistoryConfig();
    if (!sessionIsCurrent()) return deleted();
    const settingsMs = performance.now() - settingsStartedAt;
    const replayQuery = {
      full: typeof query.full === 'string' ? query.full : undefined,
      lines: typeof query.lines === 'string' ? query.lines : undefined,
      alt: typeof query.alt === 'string' ? query.alt : undefined,
      tail: query.tail === undefined ? undefined : String(query.tail),
    };
    const replay = new (nativeOffice().OfficeTerminalReplay)(replayQuery, tmuxHistoryLimit, terminalBufferMaxBytes);
    const muxName = session.muxName;
    const pane = ctx.mux.getSession(id);
    const registeredPane = pane?.discovered ? undefined : pane ?? undefined;
    const panePid = pane?.pid;
    const sessionPid = session.pid;
    const paneIsCurrent = () =>
      session.muxName === muxName && session.pid === sessionPid &&
      ctx.mux.getSession(id) === pane && pane?.pid === panePid;
    const captureStartedAt = performance.now();
    const historyLimitLines = replay.historyLines ?? undefined;
    let captureOpts: PaneCaptureOptions = historyLimitLines === undefined
      ? {}
      : { fullHistory: true, historyLimitLines, maxCaptureBytes: terminalBufferMaxBytes };
    const capture = async (opts: PaneCaptureOptions): Promise<string | null> => {
      if (!sessionIsCurrent() || !paneIsCurrent() || !muxName) return null;
      const buffer = await ctx.mux.captureActivePaneBuffer?.(muxName, opts, registeredPane);
      return sessionIsCurrent() && paneIsCurrent() ? (buffer ?? null) : null;
    };
    let liveBuffer = await capture(captureOpts);
    if (replay.switchToRecording(captureOpts.capturedAlternateOn === true, captureOpts.scrollbackOverride !== undefined)) {
      captureOpts = {};
      liveBuffer = await capture(captureOpts);
    }
    const captureFinishedAt = performance.now();
    const replayInput = (text: string | null) => {
      const capabilities = getCli(session.mode)?.capabilities;
      return {
        capture: text === null ? undefined : {
          text, cols: captureOpts.capturedGeometry?.cols, rows: captureOpts.capturedGeometry?.rows,
          historyLines: captureOpts.capturedHistoryLines,
        },
        remote: Boolean(session.remote),
        usesMux: session.usesMux,
        alternateScreen: capabilities?.altScreen,
        collapseRedraws: capabilities?.stripInkBloat !== false,
      };
    };
    if (!sessionIsCurrent()) return deleted();
    const currentCapture = paneIsCurrent() ? liveBuffer : null;
    const largeCapture = currentCapture !== null && currentCapture.length > FRONT_REPLAY_CAPTURE_UNITS;
    if (req.headers['x-reverie-terminal-replay'] === '1' && (!largeCapture || session.stageFrontReplayCapture)) {
      let pairedCapture = currentCapture;
      let staged: number | undefined;
      if (largeCapture) {
        staged = await session.stageFrontReplayCapture(currentCapture, () => sessionIsCurrent() && paneIsCurrent());
        if (!sessionIsCurrent()) return deleted();
        if (!paneIsCurrent()) {
          pairedCapture = null;
          staged = undefined;
        }
      }
      const snapshot = largeCapture && pairedCapture && staged === undefined
        ? undefined : session.frontTerminalReplaySnapshot?.(replay, Boolean(pairedCapture));
      if (snapshot !== undefined) {
        reply.header('x-reverie-recorded-replay', snapshot);
        if (staged !== undefined) reply.header('x-reverie-recorded-capture', staged);
        // The front adds replay preparation and total time. Compare the total
        // with handler time to distinguish delays outside the console route.
        const snapshotFinishedAt = performance.now();
        reply.header(
          'Server-Timing',
          `capture;dur=${(captureFinishedAt - captureStartedAt).toFixed(1)}, settings;dur=${settingsMs.toFixed(1)}, ` +
            `snapshot;dur=${(snapshotFinishedAt - captureFinishedAt).toFixed(1)}, ` +
            `handler;dur=${(snapshotFinishedAt - routeStartedAt).toFixed(1)}`
        );
        return {
          success: true,
          data: {
            ...replayInput(staged === undefined ? pairedCapture : ''),
            query: { full: replay.historyLines == null ? undefined : replayQuery.full, lines: replayQuery.lines, tail: replayQuery.tail },
            historyLimit: tmuxHistoryLimit,
            maxUnits: terminalBufferMaxBytes,
            status: session.status,
          },
        };
      }
    }
    let prepared = await session.prepareTerminalReplay(replay, replayInput(currentCapture));
    if (!sessionIsCurrent()) return deleted();
    if (currentCapture !== null && !paneIsCurrent()) {
      prepared = await session.prepareTerminalReplay(replay, replayInput(null));
      if (!sessionIsCurrent()) return deleted();
    }
    const finishedAt = performance.now();
    reply.header(
      'Server-Timing',
      `capture;dur=${(captureFinishedAt - captureStartedAt).toFixed(1)}, ` +
        `prepare;dur=${(finishedAt - captureFinishedAt).toFixed(1)}, ` +
        `total;dur=${(finishedAt - routeStartedAt).toFixed(1)}`
    );
    return { ...prepared, status: session.status };
  });

  // ========== OpenCode thread ==========

  // The owner points an OpenCode session at another conversation thread for its next start. The session id and everything keyed to
  // it (identity, policies, pin, rooms) stay; nothing is restarted here. Owner only: an agent never moves a session's thread.
  app.put('/api/sessions/:id/opencode-thread', async (req, reply) => {
    const { id } = req.params as { id: string };
    if (!(options.verifiedOwner ?? NO_OWNER)(req)) {
      return reply
        .code(403)
        .send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Only the owner may change a session thread'));
    }
    const { thread } = parseBody(OpenCodeThreadSchema, req.body, 'Invalid request body');
    const session = findSessionOrFail(ctx, id, req);
    if (session.mode !== 'opencode') {
      return reply
        .code(400)
        .send(createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Only an OpenCode session has a thread'));
    }
    // Two processes on one thread write over each other, the same rule the launch guard applies.
    const holder = [...ctx.sessions.values()].find(
      (s) => s.id !== id && ctx.store.getSession(s.id)?.openCodeConfig?.continueSession === thread
    );
    if (holder) {
      return reply
        .code(409)
        .send(createErrorResponse(ApiErrorCode.CONFLICT, `${holder.name} (${holder.id}) already resumes that thread`));
    }
    const previous = session.openCodeThread ?? null;
    try {
      session.setOpenCodeThread(thread);
    } catch (err) {
      return reply.code(400).send(createErrorResponse(ApiErrorCode.INVALID_INPUT, getErrorMessage(err)));
    }
    persistAndBroadcastSession(ctx, session);
    getLifecycleLog().log({
      event: 'thread_set',
      sessionId: id,
      name: session.name,
      mode: session.mode,
      extra: { from: previous, to: thread, by: 'owner' },
    });
    return { success: true, data: { thread, previous } };
  });

  // ========== Session mode (which CLI the pane runs) ==========

  // The owner switches a persistent session to another registered CLI (and back) without ending it: the pane is
  // restarted IN PLACE (respawn-pane -k), never killed, so the session id and everything keyed to it (identity,
  // rooms, pin, employee, OpenCode thread) stay. Owner only and pinned only: a pinned record survives an exit as
  // `stopped` instead of being removed. Processes of the old command that outlive the restart are reported, never
  // signalled here.
  app.post('/api/sessions/:id/mode', async (req, reply) => {
    const { id } = req.params as { id: string };
    const verified = () => (options.verifiedOwner ?? NO_OWNER)(req);
    if (!verified()) {
      return reply
        .code(403)
        .send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Only the owner may switch a session CLI'));
    }
    const mode = nativeOffice().officeSessionMode(JSON.stringify(req.body) ?? '');
    if (!mode) return reply.code(400).send(createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Invalid request body'));
    const { session, writable } = sessionAccessOrFail(ctx, id, req);
    const refuse = (code: number, err: ApiErrorCode, msg: string) =>
      reply.code(code).send(createErrorResponse(err, msg));
    const stale = () => refuse(409, ApiErrorCode.CONFLICT, 'The original session or pane changed during the CLI switch');
    const selection = session.prepareModeSwitch(mode);
    const { change } = selection;
    switch (change.admit({
      local: !(session.remote || session.docker),
      pinned: Boolean(session.pinned),
      enabled: getCli(mode)?.enabled === true,
      occupied: runtimeSwitches.has(id),
      busy: selectionBusy(session),
    })) {
      case 'placement': return refuse(400, ApiErrorCode.INVALID_INPUT, 'A remote or Docker session cannot switch CLI');
      case 'unpinned': return refuse(409, ApiErrorCode.CONFLICT, 'Pin the session before switching its CLI');
      case 'unchanged': return refuse(400, ApiErrorCode.INVALID_INPUT, `The session already runs ${mode}`);
      case 'disabled': return refuse(400, ApiErrorCode.INVALID_INPUT, `No enabled CLI "${mode}"`);
      case 'occupied': return refuse(409, ApiErrorCode.CONFLICT, 'A switch of this session is already running');
      case 'busy': return refuse(409, ApiErrorCode.SESSION_BUSY, 'Session is busy');
      case 'stale': return stale();
    }
    const muxRecord = ctx.mux.getSession(id);
    if (!muxRecord) return refuse(409, ApiErrorCode.CONFLICT, 'The session has no pane to restart');

    if (session.providerDispatchHeld) return refuse(409, ApiErrorCode.CONFLICT, new ProviderDispatchUnconfirmedError().message);
    if (session.terminalInputHeld) return refuse(409, ApiErrorCode.CONFLICT, new TerminalInputUnconfirmedError().message);
    session.assertRestartCliPreflight();
    const flight = runtimeSwitches.claimSelection(id, 'mode');
    if (!flight) return refuse(409, ApiErrorCode.CONFLICT, 'A switch of this session is already running');
    try {
      const from = change.original;
      const oldPid = muxRecord.pid ?? null;
      let newPid: number | null = null;
      let oldTree: Awaited<ReturnType<typeof ctx.mux.paneTree>> = [];
      let survivors: number[] = [];
      const capturePane = () => captureMuxPaneTransport(ctx.mux, id, muxRecord);
      let pane = capturePane();
      const original = () => flight.current() && verified() && writable() && !!session.pinned &&
        ctx.mux.getSession(id) === muxRecord;
      const selected = () => original() && change.current();
      const samePane = () => original() && pane();
      const publishable = () => selected() && pane();
      const canSelect = () => !selectionHeld(session) && getCli(mode)?.enabled === true && samePane();
      const audit = { event: 'mode_set', sessionId: id, name: session.name } as const;
      const extra = { from, to: mode, by: 'owner', oldPid };
      const result = await runSelection(flight.driver, ctx, session, {
        'inspect-pane': async () => {
          if (!canSelect()) return 'stale';
          oldTree = await ctx.mux.paneTree(oldPid);
          const begin = change.begin(canSelect(), selectionBusy(session));
          return begin === 'select' ? true : begin;
        },
        'audit-request': () => {
          if (!canSelect()) return 'stale';
          if (selectionBusy(session)) return 'busy';
          getLifecycleLog().log({ ...audit, mode: from, reason: 'requested', extra });
          return true;
        },
        'select-mode': () => {
          return selection.select(() => !selectionBusy(session) && canSelect()) ? true : 'stale';
        },
        'set-mux': () => {
          if (!publishable()) return 'stale';
          return ctx.mux.updateSessionMode(id, mode);
        },
        'accept-mode': () => {
          return change.settle(samePane(), 'restarted') === 'publish' ? true : 'stale';
        },
        'hold-mode': () => {
          return change.settle(original(), 'unconfirmed') === 'hold' ? true : 'stale';
        },
        'restore-mode': () => {
          if (change.settle(samePane(), 'refused') !== 'restore' || !selection.restore(samePane)) return 'stale';
          return true;
        },
        'restore-mux': () => {
          if (!publishable() || !ctx.mux.updateSessionMode(id, from)) return 'stale';
          return true;
        },
        'audit-failure': () => {
          if (!publishable()) return 'stale';
          getLifecycleLog().log({ ...audit, mode: from, reason: 'restart_failed', extra });
          return true;
        },
        survivors: async () => {
          if (!publishable()) return 'stale';
          // Only report surviving original processes. Never signal them.
          survivors = (await ctx.mux.survivors(oldTree)).map(process => process.pid);
          return true;
        },
        'audit-success': () => {
          if (!publishable()) return 'stale';
          getLifecycleLog().log({
            ...audit, mode, reason: survivors.length ? 'switched_with_survivors' : 'switched',
            extra: { ...extra, newPid, survivors },
          });
          return true;
        },
      }, {
        selected,
        beforeLaunch: publishable,
        publishable,
        prepareIntent: () => prepareSelectionIntent(req, session, selected),
        launched: () => {
          pane = capturePane();
          newPid = muxRecord.pid ?? null;
        },
      });
      if (result === 'busy') return refuse(409, ApiErrorCode.SESSION_BUSY, 'Session is busy');
      if (result === 'held') return refuse(409, ApiErrorCode.CONFLICT, new ProviderDispatchUnconfirmedError().message);
      if (result === 'restored' && publishable())
        return refuse(500, ApiErrorCode.OPERATION_FAILED, 'The pane did not restart; the session keeps its CLI');
      if (result !== 'started' || !publishable()) return stale();
      return { success: true, data: { from, to: mode, oldPid, newPid, survivors } };
    } finally {
      flight.release();
    }
  });

  // ═══════════════════════════════════════════════════════════════
  // Quick Actions (quick-run, quick-start)
  // ═══════════════════════════════════════════════════════════════

  // ========== Quick Run ==========

  app.post('/api/run', async (req) => {
    const runOwner = ownerFor(req);
    const capMsg = sessionCapacityMessage(ctx.sessions, runOwner);
    if (capMsg) return createErrorResponse(ApiErrorCode.SESSION_BUSY, capMsg);

    const {
      prompt,
      workingDir,
      envOverrides: runEnvOverrides,
    } = parseBody(QuickRunSchema, req.body, 'Invalid request body');

    if (!prompt.trim()) {
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'prompt is required');
    }
    const dir = workingDir || process.cwd();

    // Multi-user: confine a non-admin's one-shot working dir to their space.
    if (!isWorkingDirAllowed(getAuthUser(req), dir)) {
      return createErrorResponse(ApiErrorCode.FORBIDDEN, 'workingDir is outside your workspace');
    }

    // Validate workingDir exists and is a directory
    if (workingDir) {
      try {
        const stat = statSync(dir);
        if (!stat.isDirectory()) {
          return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'workingDir is not a directory');
        }
      } catch {
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'workingDir does not exist');
      }
    }

    // Section 6.3: the one-shot spawn path respects the
    // session's claudeMode, so resolve it for the owner (bypass -> auto for non-granted).
    const runClaudeModeConfig = await ctx.getClaudeModeConfig();
    const runClaudeMode = await resolveClaudeModeForUsername(runClaudeModeConfig.claudeMode, runOwner);
    const session = new Session({
      workingDir: dir,
      envOverrides: runEnvOverrides,
      claudeMode: runClaudeMode,
      allowedTools: runClaudeModeConfig.allowedTools,
      owner: runOwner,
    });
    let publication: PublishedSession;
    try {
      publication = await ctx.addSession(session, undefined, undefined, undefined, 'owner');
    } catch (error) {
      if (!(error instanceof SessionCapacityError)) throw error;
      await session.stop(false).catch(() => undefined);
      return createErrorResponse(ApiErrorCode.SESSION_BUSY, error.message);
    }
    const registered = () => publication.current() && session.owner === runOwner;
    let result: Awaited<ReturnType<Session['runPrompt']>> | undefined;
    let failure: unknown;

    try {
      requirePublishedSession(registered);
      ctx.store.incrementSessionsCreated();
      ctx.persistSessionState(session);
      await ctx.setupSessionListeners(session);
      requirePublishedSession(registered);
      getLifecycleLog().log({
        event: 'created',
        sessionId: session.id,
        name: session.name,
        reason: 'run_prompt',
      });

      ctx.broadcast(SseEvent.SessionCreated, ctx.getSessionStateWithRespawn(session));
      result = await session.runPrompt(prompt, { admitted: registered });
    } catch (error) {
      const unconfirmed = error instanceof ProviderDispatchUnconfirmedError || session.providerDispatchHeld;
      if (unconfirmed) return {
        ...createErrorResponse(ApiErrorCode.CONFLICT, `Provider dispatch is unconfirmed (session ${session.id})`),
        recoveryRequired: true, sessionId: session.id,
      };
      failure = error;
    }

    // Delete only the original candidate, and never retry an uncertain cleanup
    // by session ID after a successor could have acquired that registration.
    try {
      await cleanupOwnedCandidate(session, runOwner, result ? 'run_prompt_complete' : 'run_prompt_error', registered);
    } catch (error) {
      return {
        ...createErrorResponse(ApiErrorCode.CONFLICT, `${getErrorMessage(error)} (session ${session.id})`),
        recoveryRequired: true, sessionId: session.id,
      };
    }
    return result
      ? { sessionId: session.id, ...result }
      : createErrorResponse(ApiErrorCode.OPERATION_FAILED, `${getErrorMessage(failure)} (session ${session.id})`);
  });

  // ========== Quick Start ==========

  app.post('/api/quick-start', async (req, reply) => {
    const creation = sessionCreateAdmission(req);
    const creationCurrent = () => !creation || creation.current();
    const creationRefused = () => reply.code(403).send(
      createErrorResponse(ApiErrorCode.FORBIDDEN, 'The internal creation request is no longer authorized')
    );
    const owner = ownerFor(req);
    const capMsg = sessionCapacityMessage(ctx.sessions, owner);
    if (capMsg) return createErrorResponse(ApiErrorCode.SESSION_BUSY, capMsg);

    const {
      pinned,
      launchDeferral,
      newCaseOnly,
      caseName = 'testcase',
      sessionName,
      icon,
      channelId,
      chatroomId,
      employeeId,
      mode = 'claude',
      modelOverride,
      openCodeConfig: requestedOpenCodeConfig,
      codexConfig,
      geminiConfig,
      antigravityConfig,
      piConfig,
      grokConfig,
      deepSeekConfig,
      ompConfig,
      envOverrides,
      effort,
      advisorModel,
      parentSessionId,
      agentOrigin,
      customModel,
      tabGroupId,
    } = parseBody(QuickStartSchema, req.body);
    let replacement: ReturnType<typeof replacementAdmission>;
    try {
      replacement = replacementAdmission(req, employeeId);
    } catch (error) {
      return reply.code(error instanceof CompanyError ? error.status : 403)
        .send(createErrorResponse(spawnRefusalCode(error), getErrorMessage(error)));
    }
    const qsProtocol = captureLaunchProtocolAdmission(mode);
    const qsProtocolAdmitted = () => qsProtocol() && (!replacement || replacement.current()) && creationCurrent();
    if (!creationCurrent()) return creationRefused();
    if (!qsProtocolAdmitted()) return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'The selected launch protocol is unavailable');
    if (pinned && !(options.verifiedOwner ?? NO_OWNER)(req)) return reply.code(403).send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Only the verified owner may pin an expert runtime'));
    const qsDeferred = creation?.deferred === true;
    if (launchDeferral !== undefined || (qsDeferred && !(pinned && newCaseOnly && getCli(mode)?.kind === 'agent')))
      return reply.code(403).send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Only the office itself may save a session without launching it'));
    if (incompatibleLegacyThreadBinding(mode)) return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'The selected CLI has an incompatible legacy thread config codec');
    const qsBinding = legacyThreadBinding(mode);
    let openCodeConfig = requestedOpenCodeConfig;

    // Resolved ONCE here: the same value labels a case directory this request creates
    // (agent-case-marker.ts) and draws the tab lineage line on the session below.
    const qsParentSessionId = resolveParentSessionId(ctx, req, parentSessionId, owner);
    // Same source guard as POST /api/sessions: an agent resumes only a conversation of its own, and never "the latest".
    if (req.headers['x-reverie-parent-session'] !== undefined && qsParentSessionId) {
      const resumes = {
        openCodeConfig,
        codexConfig,
        geminiConfig,
        antigravityConfig,
        piConfig,
        grokConfig,
        ompConfig,
        deepSeekConfig,
      };
      const owns = (id: string) => agentOwnsConversation(ctx.sessions.get(qsParentSessionId), id);
      const refusal = resumeRefusalForAgent(
        resumes,
        owns,
        takeoverFor(qsParentSessionId, req.headers['x-reverie-parent-session'])
      );
      if (refusal) return createErrorResponse(ApiErrorCode.FORBIDDEN, refusal);
      const auditRefusal = await auditTakeovers(resumes, qsParentSessionId, owns);
      if (auditRefusal) return createErrorResponse(ApiErrorCode.OPERATION_FAILED, auditRefusal.message);
    }
    if (icon !== undefined && normalizeIcon(icon) === undefined) {
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Choose an icon with at most two characters');
    }
    let qsSpawnIdentity: ReturnType<CompanyService['prepareSpawn']> | undefined;
    if (options.company && getCli(mode)?.kind === 'agent') {
      try {
        qsSpawnIdentity = options.company.prepareSpawn({
          owner,
          parentSessionId: qsParentSessionId,
          agentCaller: req.headers['x-reverie-parent-session'] !== undefined,
          channelId: channelId ?? chatroomId,
          name: sessionName?.slice(0, nativeOffice().officeSessionNameLimit()),
          icon,
          employeeId,
        });
      } catch (error) {
        return createErrorResponse(spawnRefusalCode(error), getErrorMessage(error));
      }
    }

    // Multi-user: shell mode is arbitrary host-account execution, gated by the grant.
    // Resolve the owner's grant from the store so a GRANTED regular user is not wrongly denied.
    if (getCli(mode)?.capabilities.privilegedCommandGate && !(await canUsernameRunPrivilegedCommands(owner))) {
      return createErrorResponse(ApiErrorCode.FORBIDDEN, 'Shell sessions require the can-bypass-permissions grant');
    }

    // An archived SSH case still reserves its name for its owner. Never
    // reinterpret its path as a local or Docker workspace.
    let docker = undefined;
    let dockerResumeId: string | undefined;
    let casePath: string | null = null;
    // Security: fold ownership INTO the match (don't early-return) so a NON-OWNED
    // same-named remote/docker case is skipped and control falls through to the caller's
    // own LOCAL case — remote/docker names are globally unique but local names are
    // per-user, so a name collision must not shadow the caller's own case. canAccessOwned
    // is allow-all for admins/single-user, so flag-OFF stays byte-identical.
    const remoteCases = await readRemoteCases(REVERIE_CONFIG_DIR);
    const remoteCase = remoteCases.find(
      (item) => item.name === caseName && canAccessOwned(getAuthUser(req), item.owner)
    );
    const dockerCase = remoteCase
      ? undefined
      : (await readDockerCases(REVERIE_CONFIG_DIR)).find(
          (item) => item.name === caseName && canAccessOwned(getAuthUser(req), item.owner)
        );
    if (newCaseOnly && (remoteCase || dockerCase))
      return createErrorResponse(ApiErrorCode.ALREADY_EXISTS, 'That case already exists. Choose a distinct expert name.');
    if (remoteCase)
      return retiredRemoteSession(reply);
    if (dockerCase) {
      // Docker case: the CLI executes INSIDE a container via local tmux + `docker
      // exec`, so local availability gates do not apply. Reject per-session
      // settings that cannot cross into the container.
      const host = (await readDockerHosts(REVERIE_CONFIG_DIR)).find((item) => item.id === dockerCase.hostId);
      if (!host) return createErrorResponse(ApiErrorCode.NOT_FOUND, 'Docker host not found');
      if (
        subscriptionLaunch(req).selection ||
        (envOverrides && Object.keys(envOverrides).length > 0) ||
        effort ||
        advisorModel ||
        codexConfig ||
        geminiConfig ||
        antigravityConfig ||
        piConfig ||
        grokConfig ||
        deepSeekConfig ||
        ompConfig ||
        openCodeConfig ||
        customModel
      ) {
        return createErrorResponse(
          ApiErrorCode.INVALID_INPUT,
          'envOverrides, effort, advisorModel, per-CLI config, and custom model endpoints are not supported for docker cases (they do not cross into the container). Configure the container via the docker host command override instead.'
        );
      }

      const availability = await checkDockerAvailable(host.engine);
      if (!availability.ok) {
        return createErrorResponse(
          ApiErrorCode.OPERATION_FAILED,
          availability.error || 'docker daemon is not available'
        );
      }
      const sessionDocker = toSessionDocker(host, dockerCase);
      // An ADOPTED container skips every image-side gate: we never run `docker
      // create`, so the image is the user's business, and `ensureAgentBaseImage`
      // would build/require an image that has nothing to do with their container.
      // The prerequisite that DOES still hold is tmux inside it, so probe the live
      // container (not the image) and refuse before launch rather than dead-paning.
      if (sessionDocker.owned === false) {
        const probe = await probeAdoptableContainer(sessionDocker, [mode]);
        if (!probe.ok) {
          return createErrorResponse(ApiErrorCode.OPERATION_FAILED, probe.error || 'container is not usable');
        }
        // The probe already exec'd into the container; carry its facts onto the
        // live session so the launch chain does not have to re-ask.
        sessionDocker.runsAsRoot = probe.runsAsRoot;
        // No `mode !== 'shell'` arm: a mode with no binary of its own is reported
        // available by the probe unconditionally, so this reads the same answer for it.
        if (!probe.availableModes?.includes(mode)) {
          return createErrorResponse(
            ApiErrorCode.OPERATION_FAILED,
            `"${mode}" is not installed in container "${sessionDocker.containerName}". Adoption never modifies the container — install it inside, or pick another mode.`
          );
        }
      } else {
        // Ensure the base image exists, auto-building the default image on first use so
        // it is never a blocker. Dedup'd with any build kicked off at case-create, so
        // this awaits the SAME in-flight build rather than starting a second one.
        const ensured = await ensureAgentBaseImage(sessionDocker, sessionDocker.image, {
          onProgress: (line) => ctx.broadcast(SseEvent.DockerImageBuildProgress, { name: dockerCase.name, line }),
        });
        if (!ensured.ok) {
          return createErrorResponse(ApiErrorCode.OPERATION_FAILED, ensured.error || 'base image not available');
        }
        if (ensured.built) {
          ctx.broadcast(SseEvent.DockerImageBuildComplete, { name: dockerCase.name, image: sessionDocker.image });
        }
        // tmux is a hard prerequisite (the in-container tmux makes reconnect durable).
        // Skip the extra container-run probe for our OWN default image (the baked
        // Dockerfile always contains tmux); still verify a custom image.
        if (sessionDocker.image !== DEFAULT_AGENT_IMAGE) {
          const tmuxCheck = await checkDockerTmuxAvailable(sessionDocker);
          if (!tmuxCheck.ok) {
            return createErrorResponse(ApiErrorCode.OPERATION_FAILED, tmuxCheck.error || 'base image is missing tmux');
          }
        }
      }

      // Config drift (docs/docker-cases-plan.md §4): the desired create-config no
      // longer matches the existing container's reverie.confighash label. Refuse to
      // silently launch into the stale container — the frontend confirms a recreate
      // (POST /api/docker-cases/:name/recreate; workspace + transcripts ride bind
      // mounts and the conversation resumes), or the user reverts the host edit.
      const drift = await checkDockerConfigDrift(sessionDocker);
      if (drift.exists && drift.drifted) {
        return createErrorResponse(
          ApiErrorCode.CONFLICT,
          `Container config for case "${dockerCase.name}" changed since the container was created. Recreate the container to apply it (workspace and conversation survive), or revert the docker host edit.`
        );
      }

      casePath = dockerCase.hostWorkspacePath; // a REAL host dir (bind-mounted into the container)
      docker = sessionDocker;
      // Seed only Claude's resume id. Codex, Gemini, and the other CLIs have
      // separate conversation stores and must never receive a Claude UUID.
      if (mode === 'claude' && sessionDocker.resumeOnStart && dockerCase.lastClaudeSessionId) {
        dockerResumeId = dockerCase.lastClaudeSessionId;
      }
    } else {
      // Same pre-flight as POST /api/sessions: refuse before spawning a pane that would die
      // on `command not found`, with the resolver's own diagnostics, and a launcher CLI's
      // more specific reason (dsh: binary vs no pane-capable profile vs the profile the
      // caller named). External CLIs only — claude and shell fall through to tmux-manager's
      // own not-found throw, exactly as before.
      if (getCli(mode)?.capabilities.external) {
        const qsLaunchError = await resolveCliLaunchError(
          mode,
          legacyConfigForMode(mode, {
            openCodeConfig,
            codexConfig,
            geminiConfig,
            antigravityConfig,
            piConfig,
            grokConfig,
            deepSeekConfig,
          } as unknown as Record<string, unknown>)
        );
        if (qsLaunchError) {
          return createErrorResponse(ApiErrorCode.OPERATION_FAILED, qsLaunchError);
        }
      }

      // Resolve case path: check linked-cases registry first, then fall back to CASES_DIR.
      // This mirrors the behaviour of resolveCasePath() in case-routes so that linked
      // external project directories are honoured by quick-start just like regular case routes.
      let linkedCases: Record<string, string> = {};
      try {
        const raw = await fs.readFile(LINKED_CASES_FILE, 'utf-8');
        linkedCases = JSON.parse(raw);
      } catch {
        // File missing or unparseable — treat as empty registry
      }
      // Multi-user: the linked-cases registry is ownerless/global, so only admins may
      // resolve a name to an arbitrary linked path. A non-admin resolves inside their
      // OWN case space only (single-user: isAdmin true, so linked cases still honoured).
      const linked = isAdmin(req) ? linkedCases[caseName] : undefined;
      if (newCaseOnly && linked)
        return createErrorResponse(ApiErrorCode.ALREADY_EXISTS, 'That case is already linked. Choose a distinct expert name.');
      casePath = linked || validatePathWithinBase(caseName, resolveCasesDir(getAuthUser(req)));
      if (!casePath) {
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Invalid case path');
      }
    }

    // Docker and local resolution both establish the host workspace above.
    const resolvedCasePath = casePath as string;

    // Multi-user linchpin (section 6.2): confine the resolved workingDir to the caller's
    // own case space before any creation or scaffolding, including Docker's
    // host workspace. No-op for admins and single-user mode.
    if (!isWorkingDirAllowed(getAuthUser(req), resolvedCasePath)) {
      return createErrorResponse(ApiErrorCode.FORBIDDEN, 'case path is outside your workspace');
    }

    // Bounded probe of a local case folder: a linked case can sit on a network mount
    // that stopped answering, and a synchronous check there froze the whole server.
    // Only a DEFINITE absence may scaffold a new case; "did not answer" must not
    // create one over the top of where the real case is mounted.
    const localCaseState = docker ? undefined : await probePathKind(resolvedCasePath, { pastCap: true });
    if (localCaseState === 'unknown') {
      return createErrorResponse(
        ApiErrorCode.OPERATION_FAILED,
        describeUnknownPath('Case folder', resolvedCasePath, { pastCap: true })
      );
    }
    if (newCaseOnly && localCaseState !== 'absent')
      return createErrorResponse(ApiErrorCode.ALREADY_EXISTS, 'That case folder already exists. Choose a distinct expert name.');

    // Create case folder and CLAUDE.md if it doesn't exist (only for non-linked, non-remote,
    // non-docker cases — docker workspaces are scaffolded in their own block below)
    let workspaceHookPreparation: WorkspaceHookPreparation | undefined;
    if (localCaseState === 'absent') {
      try {
        const templatePath = await ctx.getDefaultClaudeMdPath();
        if (!creationCurrent()) return creationRefused();
        if (newCaseOnly) {
          mkdirSync(dirname(resolvedCasePath), { recursive: true });
          // Exclusive creation also refuses a directory or dangling symlink that
          // appeared after the bounded probe; never scaffold somebody else's files.
          mkdirSync(resolvedCasePath);
        } else mkdirSync(resolvedCasePath, { recursive: true });
        mkdirSync(join(resolvedCasePath, 'src'), { recursive: true });

        const claudeMd = generateClaudeMd(caseName, '', templatePath);
        writeFileSync(join(resolvedCasePath, 'CLAUDE.md'), claudeMd);

        workspaceHookPreparation = await prepareWorkspaceHooks(resolvedCasePath, workspaceHookPolicy(mode, 'freshCase'), {
          scaffold: true, enabled: () => ctx.getWorkspaceHooksEnabled(),
        });

        // Label a directory an AGENT asked us to create, so the scratch workspaces a
        // long orchestration leaves behind can be told apart from the user's real
        // projects later (see agent-case-marker.ts). This is the only branch that may
        // write it: it is the only one that creates the directory, and a pre-existing
        // case must never be labelled. Best-effort — a failed marker must not fail the
        // spawn it decorates.
        const qsAgentOrigin = resolveAgentCaseOrigin(req, agentOrigin, qsParentSessionId);
        if (qsAgentOrigin) {
          await writeAgentCaseMarker(
            resolvedCasePath,
            buildAgentCaseMarker({
              createdBy: qsAgentOrigin,
              parentSessionId: qsParentSessionId,
              parentSessionName: qsParentSessionId ? ctx.sessions.get(qsParentSessionId)?.name : undefined,
              mode,
              owner,
            })
          );
        }

        ctx.broadcast(SseEvent.CaseCreated, { name: caseName, path: resolvedCasePath });
      } catch (err) {
        return createErrorResponse(ApiErrorCode.OPERATION_FAILED, `Failed to create case: ${getErrorMessage(err)}`);
      }
    } else if (!docker) {
      // EXISTING case directory (a linked case, a cloned repo, anything Reverie did
      // not scaffold): install-or-refresh per the setting (see applyWorkspaceHooks).
      // Other modes keep the narrower COD-91 self-heal unconditionally: only claude
      // reads `.claude` hooks, so a shell/codex quick-start should not author a block
      // of its own. Skipped for remote cases — resolvedCasePath is a REMOTE path that
      // doesn't exist on the local filesystem.
      workspaceHookPreparation = await prepareWorkspaceHooks(resolvedCasePath, workspaceHookPolicy(mode, 'existingCase'), {
        scaffold: false, enabled: () => ctx.getWorkspaceHooksEnabled(),
      });
    }

    // Agent skill injection (docs/agent-control-plan.md §2): ADD-ONLY on create,
    // marker-guarded (a user's own copy is never touched). Each CLI that takes the
    // skill gets it in the directory it scans (`capabilities.agentSkillDir`:
    // `.claude/skills` for claude, `.agents/skills` for most others); skipped for
    // remote cases, whose casePath lives on another host. Docker cases qualify:
    // hostWorkspacePath is a real host dir and the skill crosses the bind mount.
    const quickStartSkillDir = agentSkillDir(getCli(mode)?.capabilities);
    if (quickStartSkillDir && (await ctx.getAgentSkillEnabled())) {
      await injectAgentSkill(resolvedCasePath, quickStartSkillDir);
    }

    // Docker cases: the workspace is a REAL host dir bind-mounted into the container.
    // Scaffold hooks (+ a CLAUDE.md) if MISSING so in-container permission prompts and
    // hook-idle detection fire (decision: wire hooks now). Never clobbers an existing
    // configured project. Docker opt-in and the CLI's session-create policy are
    // separate requirements; a local fresh-case scaffold never grants Docker access.
    const dockerHooksPolicy = workspaceHookPolicy(mode, 'sessionCreate');
    if (docker && docker.hooksEnabled && dockerHooksPolicy !== 'none') {
      const policy = dockerHooksPolicy;
      try {
        if (policy === 'install' && !existsSync(join(resolvedCasePath, 'CLAUDE.md'))) {
          const templatePath = await ctx.getDefaultClaudeMdPath();
          writeFileSync(join(resolvedCasePath, 'CLAUDE.md'), generateClaudeMd(caseName, '', templatePath));
        }
        workspaceHookPreparation = await prepareWorkspaceHooks(resolvedCasePath, policy, {
          scaffold: !existsSync(join(resolvedCasePath, '.claude', 'settings.local.json')),
          enabled: () => ctx.getWorkspaceHooksEnabled(),
        });
      } catch (error) {
        return createErrorResponse(ApiErrorCode.OPERATION_FAILED,
          `Docker workspace hooks could not be prepared; no provider was started. ${getErrorMessage(error)}`);
      }
    }

    // Model override → <case>/.claude/settings.local.json (claude-mode; local AND
    // docker — the docker workspace is a real host dir, so the settings file crosses
    // the bind mount and the in-container claude reads it). Remote was rejected above.
    if (getCli(mode)?.capabilities.model.source === 'claude-settings-file' && modelOverride !== undefined) {
      await updateCaseModel(resolvedCasePath, modelOverride || null);
    }

    // Strip stale disk entries for keys this request is actively setting (Claude only —
    // see POST /api/sessions for full rationale).
    // Same chain, same replacement as the create path above: byte-identical, drift-proof.
    if (!isExternalCliMode(mode) && envOverrides && Object.keys(envOverrides).length > 0) {
      await stripCaseEnvKeys(resolvedCasePath, Object.keys(envOverrides));
    }

    // Create a new session with the case as working directory
    // Apply global Nice priority config and model config from settings
    // A replacement of an employee resumes that employee's own thread (the guard above ran on what the caller asked for), so a
    // restart continues the same conversation instead of starting a stranger under the same name.
    // Decided once, here; the old session is stopped only just before the new one starts (claimEmployeeThread below), after every
    // check that can still refuse the request.
    let qsThread: string | undefined;
    if (qsBinding?.kind === 'forkable-continue') {
      qsThread =
        typeof openCodeConfig?.continueSession === 'string'
          ? openCodeConfig.continueSession
          : employeeThread(ctx, qsSpawnIdentity);
      if (qsThread && !openCodeConfig?.continueSession)
        openCodeConfig = { ...openCodeConfig, continueSession: qsThread };
    }
    const niceConfig = await ctx.getGlobalNiceConfig();
    const qsModelConfig = await ctx.getModelConfig();
    // Synced App Settings launch defaults, as on the create path: local launches only, so
    // never a remote or Docker case, and never a custom model endpoint launch.
    const qsRequestConfigs = {
      openCodeConfig,
      codexConfig,
      geminiConfig,
      antigravityConfig,
      piConfig,
      grokConfig,
      deepSeekConfig,
      ompConfig,
    };
    const qsLaunchConfigs =
      docker ? qsRequestConfigs : await applyLaunchDefaults(mode, qsRequestConfigs, !!customModel);
    // ⚠️ The model is read from a bag WITHOUT ompConfig, as it always was here: quick-start
    // has never taken omp's session model from ompConfig (the create path does). Kept as
    // found rather than changed in passing.
    const { ompConfig: qsLaunchOmpConfig, ...qsModelConfigs } = qsLaunchConfigs;
    // See the create path for why this is a capability rather than a mode ladder.
    const qsModelSource = getCli(mode)?.capabilities.model;
    const qsModel =
      qsModelSource?.source === 'flag'
        ? (legacyConfigForMode(mode, qsModelConfigs as unknown as Record<string, unknown>)?.[
            qsModelSource.param ?? 'model'
          ] as string | undefined)
        : qsModelSource?.source === 'claude-settings-file'
          ? modelOverride || qsModelConfig?.defaultModel || undefined
          : undefined;
    const qsClaudeModeConfig = await ctx.getClaudeModeConfig();
    const qsEffectiveClaudeMode = await resolveClaudeModeForUsername(qsClaudeModeConfig.claudeMode, owner);
    // Section 6.3: clamp Codex/Gemini/Antigravity bypass switches for a non-granted owner (no-op single-user/granted).
    const {
      codexConfig: qsGatedCodexConfig,
      geminiConfig: qsGatedGeminiConfig,
      antigravityConfig: qsGatedAntigravityConfig,
      piConfig: qsGatedPiConfig,
      grokConfig: qsGatedGrokConfig,
      deepSeekConfig: qsGatedDeepSeekConfig,
    } = await _clampExternalCliBypassForOwner(
      owner,
      qsLaunchConfigs.codexConfig,
      qsLaunchConfigs.geminiConfig,
      qsLaunchConfigs.antigravityConfig,
      qsLaunchConfigs.piConfig,
      qsLaunchConfigs.grokConfig,
      qsLaunchConfigs.deepSeekConfig
    );
    const qsTerminalHistoryConfig = await ctx.getTerminalHistoryConfig();
    const qsGatedEnvOverrides = await clampEnvOverridesForOwner(owner, envOverrides);
    const qsResolvedOmpConfig = resolveOmpConfigForCreate(mode, resolvedCasePath, qsLaunchOmpConfig);

    // Custom Model Endpoint Profiles, applied AT CREATE TIME (docs/custom-model-endpoints-plan.md)
    // rather than via the dedicated restart-in-place route (POST /api/sessions/:id/custom-
    // model, still what an ALREADY-RUNNING session uses to switch later): computing the
    // injection before the process exists and launching directly on it avoids the visible
    // native-boot-then-restart the restart-after-launch design otherwise shows on every
    // custom-model run — most jarring on a CLI like Codex whose TUI fully reinitializes.
    // Mirrors the dedicated route's own checks (llama-swap conflict, unsupported CLI,
    // unknown endpoint, a model id the CLI's argv pattern can't carry) rather than trusting
    // a lighter version of them, since this is the same server-side authority reached a
    // different way, not a separate, less-checked path.
    let qsCustomModelEnvOverrides = qsGatedEnvOverrides;
    // Only the INJECTED keys (never the caller's envOverrides merged in) — this is what
    // setCustomModel() bookkeeping must be given below. The Session constructor already
    // applies qsCustomModelEnvOverrides (the full merged set) directly; re-merging that
    // full set into setCustomModel() would put CLAUDE_CODE_EFFORT_LEVEL back after the
    // constructor stripped it (see setCustomModel()'s own doc comment in session.ts).
    let qsCustomModelAppliedEnvOverrides: Record<string, string> | undefined;
    let qsCustomModelLaunchModel: string | undefined;
    let qsCustomModelSessionId: string | undefined;
    let qsCustomModelSwapInProgress = false;
    let qsCustomModelBookkeeping:
      | {
          endpointId: string;
          modelId: string;
          label?: string;
          envKeys: string[];
          configDir?: string;
          launchModel?: string;
        }
      | undefined;
    if (customModel) {
      const cmEntry = getCli(mode);
      if (!cmEntry) return createErrorResponse(ApiErrorCode.INVALID_INPUT, `No CLI registry entry for mode ${mode}`);
      if (cmEntry.capabilities.customModelInjection.kind === 'unsupported') {
        return createErrorResponse(ApiErrorCode.OPERATION_FAILED, `${mode} has no known custom-model mechanism`);
      }
      const cmHosts = await readCustomModelHosts(REVERIE_CONFIG_DIR);
      const cmEndpoint = cmHosts.find((h) => h.id === customModel.endpointId);
      if (!cmEndpoint) return createErrorResponse(ApiErrorCode.NOT_FOUND, 'Model endpoint not found');
      const cmContextLength = cmEndpoint.modelContextLengths?.[customModel.modelId];

      // See the dedicated route's own comment for the full reasoning: some CLIs' own fixed
      // overhead can exceed a small enough real context on the very first message,
      // regardless of contextLengthVar. Warn before creating a session that's certain to
      // fail immediately.
      // See the dedicated route above for why this reads `confirmedContext` and never
      // `confirmedSwap`.
      if (
        !(customModel.confirmed || customModel.confirmedContext) &&
        exceedsSafeContextFloor(cmEntry, cmContextLength)
      ) {
        return {
          requiresContextWarning: true,
          modelId: customModel.modelId,
          contextLength: cmContextLength,
          minSafeContextTokens: CLAUDE_MIN_SAFE_CONTEXT_TOKENS,
        };
      }

      // See the dedicated route's own comment for the full reasoning: llama.cpp runs one
      // model at a time, llama-swap swaps on demand, and switching away from what another
      // live session is actively using deserves a warning, not a silent switch. There is no
      // "self" to exclude from the affected-sessions scan here — this session doesn't exist
      // yet.
      const cmSwapStatus = await getLlamaSwapStatus(cmEndpoint);
      const cmCurrentlyLoaded =
        cmSwapStatus.running.find((r) => r.state === 'ready')?.model ?? cmSwapStatus.running[0]?.model;
      const cmSwapNeeded = cmSwapStatus.isLlamaSwap && !!cmCurrentlyLoaded && cmCurrentlyLoaded !== customModel.modelId;
      // Broader than cmSwapNeeded (which only gates the confirmation ask above): true
      // whenever the TARGET model isn't already loaded and ready, including when nothing
      // is loaded at all yet. Drives the actual load trigger below.
      const cmTargetReady = cmSwapStatus.running.some((r) => r.model === customModel.modelId && r.state === 'ready');
      qsCustomModelSwapInProgress = cmSwapStatus.isLlamaSwap && !cmTargetReady;
      if (cmSwapNeeded && !(customModel.confirmed || customModel.confirmedSwap)) {
        const cmConflicting = [...ctx.sessions.values()].filter(
          (s) => s.customModel?.endpointId === cmEndpoint.id && s.customModel?.modelId === cmCurrentlyLoaded
        );
        if (cmConflicting.length > 0) {
          // Same reasoning as the dedicated /custom-model route above: the swap is
          // still blocked pending confirmation regardless of ownership, but a
          // non-admin caller only learns the names of sessions they can access.
          const cmRequestUser = getAuthUser(req);
          const cmAffectedSessions = cmConflicting
            .filter((s) => canAccessOwned(cmRequestUser, s.owner))
            .map((s) => ({ id: s.id, name: s.name }));
          return {
            requiresConfirmation: true,
            currentlyLoadedModel: cmCurrentlyLoaded,
            affectedSessions: cmAffectedSessions,
          };
        }
      }

      // Minted ourselves (rather than left to Session's own default) so the injection
      // below — and any configDir it writes — can target the REAL id the session launches
      // with, not a placeholder: `new Session({ id: ... })` accepts an explicit id for
      // exactly this reason.
      const plan = prepareCustomModelInjection(cmEntry, cmEndpoint, customModel.modelId, cmContextLength);
      if (plan.kind === 'unsupported') {
        return createErrorResponse(ApiErrorCode.OPERATION_FAILED, `${mode} has no known custom-model mechanism`);
      }
      if (plan.kind === 'invalid-model') {
        return createErrorResponse(
          ApiErrorCode.INVALID_INPUT,
          `Model id ${JSON.stringify(customModel.modelId)} cannot be passed to ${mode} on its command line`
        );
      }
      qsCustomModelSessionId = randomUUID();
      const cmApplied = plan.apply(qsCustomModelSessionId, resolvedCasePath);
      qsCustomModelEnvOverrides = { ...qsGatedEnvOverrides, ...cmApplied.envOverrides };
      qsCustomModelAppliedEnvOverrides = cmApplied.envOverrides;
      qsCustomModelLaunchModel = cmApplied.launchModel;
      qsCustomModelBookkeeping = {
        endpointId: cmEndpoint.id,
        modelId: customModel.modelId,
        label: cmEndpoint.label,
        envKeys: cmApplied.envKeys,
        configDir: cmApplied.configDir,
        launchModel: cmApplied.launchModel,
      };

      // Actually kick off llama-swap's load now — see the dedicated apply route's own
      // comment on triggerLlamaSwapLoad for why this can't just wait on the launched CLI's
      // first prompt. Fired here, before the session is even created, so the load starts
      // concurrently with Claude/Codex/etc. booting rather than after.
      if (qsCustomModelSwapInProgress) {
        triggerLlamaSwapLoad(cmEndpoint, customModel.modelId);
      }
    }

    let qsSessionOptions: ConstructorParameters<typeof Session>[0] = {
      workspaceHookPreparation,
      id: qsCustomModelSessionId,
      workingDir: resolvedCasePath,
      name: qsSpawnIdentity?.name ?? (sessionName ? sessionName.slice(0, nativeOffice().officeSessionNameLimit()) : ''),
      mux: ctx.mux,
      useMux: true,
      mode: mode,
      niceConfig: niceConfig,
      model: qsModel,
      claudeMode: qsEffectiveClaudeMode,
      allowedTools: qsClaudeModeConfig.allowedTools,
      owner,
      openCodeConfig: qsBinding?.kind === 'forkable-continue' ? qsLaunchConfigs.openCodeConfig : undefined,
      codexConfig: qsBinding?.kind === 'nested-resume' ? qsGatedCodexConfig : undefined,
      geminiConfig: mode === 'gemini' ? qsGatedGeminiConfig : undefined,
      antigravityConfig: mode === 'antigravity' ? qsGatedAntigravityConfig : undefined,
      piConfig: mode === 'pi' ? qsGatedPiConfig : undefined,
      grokConfig: mode === 'grok' ? qsGatedGrokConfig : undefined,
      deepSeekConfig: mode === 'deepseek' ? qsGatedDeepSeekConfig : undefined,
      ompConfig: qsResolvedOmpConfig,
      envOverrides: { ...qsCustomModelEnvOverrides, ...subscriptionLaunch(req).env },
      subscriptionProfile: subscriptionLaunch(req).selection,
      effort,
      advisorModel,
      docker,
      resumeSessionId: dockerResumeId,
      tmuxHistoryLimit: qsTerminalHistoryConfig.tmuxHistoryLimit,
      parentSessionId: qsParentSessionId,
    };
    if (qsCustomModelLaunchModel !== undefined) {
      const field = getCli(mode)?.launch.legacyConfigField;
      const bag = qsSessionOptions as unknown as Record<string, unknown>;
      const current = field && Object.hasOwn(bag, field) ? JSON.stringify(bag[field]) : undefined;
      const patch = nativeOffice().officeCliLaunchModelOptions(qsCustomModelLaunchModel, field, current);
      qsSessionOptions = { ...qsSessionOptions, ...JSON.parse(patch) as Partial<typeof qsSessionOptions> };
    }
    try {
      replacement?.assert();
    } catch (error) {
      return reply.code(error instanceof CompanyError ? error.status : 403)
        .send(createErrorResponse(spawnRefusalCode(error), getErrorMessage(error)));
    }
    const qsClaim = await claimEmployeeThread(
      launchFlights,
      ctx,
      qsSpawnIdentity,
      qsThread,
      req.headers['x-reverie-parent-session'] !== undefined,
      qsProtocolAdmitted
    );
    if ('refusal' in qsClaim) return threadLaunchFailure(qsClaim);
    if (!qsClaim.current()) {
      qsClaim.release();
      return createErrorResponse(ApiErrorCode.CONFLICT, 'The original launch reservation changed before construction');
    }
    let session: Session;
    try {
      session = new Session(qsSessionOptions);
    } catch (error) {
      qsClaim.release();
      throw error;
    }
    bindInitialLaunchAdmission(session, qsProtocolAdmitted);
    if (pinned) session.setPinned(true);

    // Records the selection for session.customModel/getCustomModelForPersist() and future
    // clear/switch calls — the actual env vars and launch-model config are already part of
    // the launch above (constructor envOverrides, piConfig/grokConfig/ompConfig.model), so
    // this is bookkeeping only, never a restart: setCustomModel() is synchronous state, no
    // tmux IO of its own (see its own doc comment in session.ts).
    if (qsCustomModelBookkeeping) {
      session.setCustomModel(qsCustomModelBookkeeping, qsCustomModelAppliedEnvOverrides);
    }

    let publication: PublishedSession | undefined;
    let qsReplacementIntent: RuntimeRestartIntent | undefined;
    const registered = () => publication?.current() === true && session.owner === owner;
    const startAdmitted = () => registered() && qsClaim.current()
      && (!qsReplacementIntent || qsReplacementIntent.current());
    try {
      publication = await ctx.addSession(session, tabGroupId ? { tabGroupId } : undefined, qsClaim.current, undefined, 'owner');
      requirePublishedSession(registered);
      ctx.store.incrementSessionsCreated();
      ctx.persistSessionState(session);
      await ctx.setupSessionListeners(session);
      // Pre-seed the agent skill's preamble cache for compatible local sessions.
      if (agentSkillDir(getCli(mode)?.capabilities) && !docker && (await ctx.getAgentSkillEnabled())) {
        requirePublishedSession(registered);
        await seedAgentSessionPreamble(session.id);
      }
      requirePublishedSession(registered);
      getLifecycleLog().log({
        event: 'created',
        sessionId: session.id,
        name: session.name,
        reason: 'quick_start',
      });
      ctx.broadcast(SseEvent.SessionCreated, ctx.getSessionStateWithRespawn(session));

      const publishStarted = (startedMode: string) => {
        requirePublishedSession(registered);
        getLifecycleLog().log({
          event: 'started',
          sessionId: session.id,
          name: session.name,
          mode: startedMode,
        });
        ctx.broadcast(SseEvent.SessionInteractive, { id: session.id, mode: startedMode });
      };
      const started = await qsClaim.runQuickStart(qsDeferred, getCli(mode)?.capabilities.startMode === 'shell', startAdmitted, {
        'claim-intent': async () => {
          qsReplacementIntent = ownerReplacementIntent(req, qsSpawnIdentity);
          await qsReplacementIntent?.claim();
        },
        'defer-launch': () => {
          getLifecycleLog().log({ event: 'launch_deferred', sessionId: session.id, name: session.name, mode });
        },
        'start-shell': async () => {
          await session.startShell(startAdmitted);
          publishStarted('shell');
        },
        'start-interactive': async () => {
          await session.startInteractive(startAdmitted);
          publishStarted(mode);
        },
        publish: async () => {
          if (qsSpawnIdentity) await options.company!.completeSpawn(
            session.id,
            qsSpawnIdentity,
            auditActor(ctx, req, owner),
            qsReplacementIntent?.token,
            (state) => {
              requirePublishedSession(registered);
              replacement?.assert(state);
            }
          );
          requirePublishedSession(registered);
          ctx.broadcast(SseEvent.SessionUpdated, { session: ctx.getSessionStateWithRespawn(session) });
        },
      });
      if (!started) {
        throw new CompanyError('The original session or launch admission changed during Quick Start', 409);
      }

      // Docker + claude: the pane command pins the conversation id (--session-id /
      // --resume, claudeDockerPaneCommand), so persist it as the case's resume seed
      // NOW — a later container stop/reboot relaunch resumes this conversation even
      // if no in-container hook ever reaches the host (loopback bind, no bridge
      // listener). Hook/last-response adoption updates it again after /clear.
      void persistDockerLaunchConversation(session, REVERIE_CONFIG_DIR).catch(() => {});

      // Save lastUsedCase to settings for TUI/web sync
      try {
        const settingsFilePath = SETTINGS_PATH;
        let settings: Record<string, unknown> = {};
        try {
          settings = JSON.parse(await fs.readFile(settingsFilePath, 'utf-8'));
        } catch (err) {
          if ((err as NodeJS.ErrnoException).code !== 'ENOENT') throw err;
        }
        requirePublishedSession(registered);
        settings.lastUsedCase = caseName;
        const dir = dirname(settingsFilePath);
        if (!existsSync(dir)) {
          mkdirSync(dir, { recursive: true });
        }
        // Use async write to avoid blocking event loop
        fs.writeFile(settingsFilePath, JSON.stringify(settings, null, 2)).catch((err) => {
          // Non-critical but log for debugging
          console.warn('[Server] Failed to save settings (lastUsedCase):', err);
        });
      } catch (err) {
        // Non-critical but log for debugging
        console.warn('[Server] Failed to prepare settings update:', err);
      }

      requirePublishedSession(registered);
      return {
        sessionId: session.id,
        casePath: resolvedCasePath,
        caseName,
        ...(qsSpawnIdentity ? { identity: qsSpawnIdentity } : {}),
        ...(customModel ? { modelSwapInProgress: qsCustomModelSwapInProgress } : {}),
        ...(tabGroupId ? { tabLayout: publication.layout } : {}),
      };
    } catch (err) {
      if (!publication) {
        replacementFailed(qsSpawnIdentity, qsClaim, err);
        if (err instanceof SessionCapacityError) {
          await session.stop(false).catch(() => undefined);
          return createErrorResponse(ApiErrorCode.SESSION_BUSY, err.message);
        }
        throw err;
      }
      const retained = retainUnconfirmedLaunch(err, session, qsClaim, registered, qsSpawnIdentity, ownerFor(req));
      if (retained) return retained;
      // Clean up session on error to prevent orphaned resources
      try { await cleanupOwnedCandidate(session, ownerFor(req), 'quick_start_error', registered); }
      catch (cleanup) { return retainUnconfirmedLaunch(cleanup, session, qsClaim, registered, qsSpawnIdentity, ownerFor(req)); }
      await qsReplacementIntent?.rollback().catch(() => {});
      replacementFailed(qsSpawnIdentity, qsClaim, err);
      return createErrorResponse(
        err instanceof CompanyError ? spawnRefusalCode(err) : ApiErrorCode.OPERATION_FAILED,
        getErrorMessage(err)
      );
    } finally {
      qsClaim.release();
      qsReplacementIntent?.finish();
    }
  });

  // ═══════════════════════════════════════════════════════════════
  // History — list past Claude conversations for resume
  // ═══════════════════════════════════════════════════════════════

  app.get('/api/history/sessions', async (req) => {
    const query = req.query as { projectKey?: string; offset?: string; limit?: string };
    const home = process.env.HOME || '/tmp';
    // Multi-user: this scans the host-wide ~/.claude/projects tree, so a non-admin
    // must only see history whose decoded workingDir is inside their own case space.
    // Do NOT trust the caller-supplied projectKey — confine on the decoded path.
    // No-op for admins / single-user mode.
    const user = getAuthUser(req);
    const scopeHistory = isMultiUserMode() && user.role !== 'admin';

    // Single-folder drill-down: when projectKey is provided, scan only that
    // directory, bypass the 50-cap, and honor offset/limit pagination.
    if (query.projectKey) {
      // Validate projectKey format to prevent path traversal
      if (!/^[A-Za-z0-9_-]+$/.test(query.projectKey)) {
        return { sessions: [], total: 0 };
      }
      const offset = Math.max(0, parseInt(query.offset || '0', 10) || 0);
      const limit = Math.min(100, Math.max(1, parseInt(query.limit || '20', 10) || 20));
      let all = await scanClaudeHistory(home, query.projectKey);
      // Confine to the caller's workspace (a projectKey maps to a single foreign cwd).
      if (scopeHistory) all = all.filter((r) => isWorkingDirAllowed(user, r.workingDir));
      all.sort((a, b) => new Date(b.lastModified).getTime() - new Date(a.lastModified).getTime());
      return { sessions: all.slice(offset, offset + limit), total: all.length };
    }

    // Global overview: scan all projects, return up to 50 most-recent sessions.
    let results = await scanClaudeHistory(home);

    // Multi-user: drop rows outside the non-admin caller's own case space.
    if (scopeHistory) results = results.filter((r) => isWorkingDirAllowed(user, r.workingDir));
    results.sort((a, b) => new Date(b.lastModified).getTime() - new Date(a.lastModified).getTime());
    return { sessions: results.slice(0, 50) };
  });

  /**
   * Gather the four read-only views the unified list is merged from, plus mux
   * stats. This is the expensive half (the lifecycle log and a scan of every
   * Claude transcript), factored out of the route handler because the
   * past-session search index rebuilds itself from the very same inputs, off
   * the request path, see session-history-index.ts.
   */
  async function gatherUnifiedInputs() {
    const saved = ctx.store.getState().sessions;
    const { owners } = sessionAttribution(ctx.sessions, saved);
    // Live (in-memory) sessions.
    const live: LiveSessionInput[] = [...ctx.sessions.values()].map((s) => {
      const st = s.toState();
      return {
        id: st.id,
        name: st.name,
        mode: st.mode,
        status: st.status,
        isWorking: s.isWorking,
        workingDir: st.workingDir,
        createdAt: st.createdAt,
        lastActivityAt: st.lastActivityAt,
        claudeSessionId: s.claudeSessionId ?? undefined,
        claudeSessionIdPending: s.claudeSessionIdPending || undefined,
        pinned: st.pinned,
        pinnedAt: st.pinnedAt,
      };
    });

    // Persisted sessions (state.json). resumeSessionId is the Claude
    // conversation UUID a resumed session continues — feed it to the merge's
    // alias map so its transcript row folds into this session.
    //
    // codex keeps its thread id in `codexConfig` instead, and state.json stores
    // that, so read it here as well. Without it a resumed codex session that has
    // been demoted to a persisted-only record loses its alias and duplicates: the
    // originator fallback below cannot rescue that one, because a RESUMED rollout
    // keeps the original session_meta (see findActiveCodexFile) and so still
    // names whichever pane first created the thread.
    const persisted: PersistedSessionInput[] = Object.values(saved).map((p) => ({
      id: p.id,
      name: p.name,
      mode: p.mode,
      status: p.status,
      workingDir: p.workingDir,
      createdAt: p.createdAt,
      lastActivityAt: p.lastActivityAt,
      claudeSessionId: p.resumeSessionId || p.codexConfig?.resumeSessionId,
      claudeSessionIdPending: p.claudeSessionIdPending,
      pinned: p.pinned,
      pinnedAt: p.pinnedAt,
    }));

    // Lifecycle audit log (newest-first, capped).
    let lifecycle: LifecycleInput[] = [];
    try {
      const entries = await getLifecycleLog().query({ limit: 2000 });
      lifecycle = entries.map((e) => ({
        sessionId: e.sessionId,
        name: e.name,
        mode: e.mode,
        ts: e.ts,
        event: e.event,
      }));
    } catch {
      // Lifecycle log may be unavailable; treat as empty.
    }

    // Transcript history (~/.claude/projects) — reuse the same scanner as the overview.
    const history: HistoryInput[] = [];
    try {
      for (const { workingDirExact: _workingDirExact, ...row } of await scanClaudeHistory(process.env.HOME || '/tmp')) {
        history.push(row);
      }
    } catch {
      // Projects dir may not exist.
    }

    // OMP's own session files (~/.omp/agent/sessions) — the non-claude twin
    // of the scan above; see omp-transcript.ts for why this exists at all.
    try {
      for (const h of await scanOmpSessionsHistory()) {
        history.push({
          sessionId: h.sessionId,
          workingDir: h.workingDir,
          sizeBytes: h.sizeBytes,
          lastModified: h.lastModified,
          firstPrompt: h.firstPrompt,
          lastPrompt: h.lastPrompt,
          mode: 'omp',
        });
      }
    } catch {
      // Best-effort, same as the claude scan above.
    }

    // Codex's own rollout store (~/.codex/sessions) — the same treatment omp
    // gets above, and for the same reason: codex writes no Claude transcript, so
    // without this a codex conversation disappears from the list as soon as its
    // session record does. `resumeId` is the rollout's own thread id, which is
    // what `codex resume` takes; see codex-transcript.ts.
    try {
      const codexRows = await scanCodexSessionsHistory();
      for (const h of codexRows) {
        history.push({
          sessionId: h.sessionId,
          workingDir: h.workingDir,
          sizeBytes: h.sizeBytes,
          lastModified: h.lastModified,
          firstPrompt: h.firstPrompt,
          lastPrompt: h.lastPrompt,
          mode: 'codex',
          resumeId: h.sessionId,
        });
      }

      // Fold a FRESH codex pane into its own rollout row. A resumed one already
      // folds, because Session sets `claudeSessionId` from the resume id it was
      // given; a fresh one has no thread id until codex writes the rollout, so
      // the link has to come from the other side. Reverie spawns every codex pane
      // with CODEX_INTERNAL_ORIGINATOR_OVERRIDE=reverie_<sessionId>, and codex
      // stamps that into session_meta.originator, so the rollout names the pane.
      //
      // Newest rollout wins: `/new` typed inside the TUI leaves several rollouts
      // carrying the same originator, and the pane is on the most recent one.
      // Rows arrive newest-first, so the first match is it.
      //
      // Never overwrites an id a session already knows — that one came from the
      // resume path and is authoritative.
      const codexThreads = codexThreadBySessionId(codexRows);
      for (const row of [...live, ...persisted]) {
        if (row.claudeSessionId && row.claudeSessionId !== row.id) continue;
        const threadId = codexThreads.get(row.id);
        if (threadId) row.claudeSessionId = threadId;
      }
    } catch {
      // Best-effort, same as the two scans above.
    }

    // Mux process stats (best-effort). The Rust terminal owner samples; without its lane the
    // sessions are listed with no statistics.
    let mux: MuxStatInput[] = [];
    try {
      const muxSessions = await sessionsWithStats(ctx.terminals, () => ctx.mux.getSessions());
      mux = muxSessions.map((m) => ({
        sessionId: m.sessionId,
        muxName: m.muxName,
        mode: m.mode,
        remote: m.remote !== undefined ? true : undefined,
        stats: m.stats ? { memoryMB: m.stats.memoryMB, cpuPercent: m.stats.cpuPercent } : undefined,
      }));
    } catch {
      // Mux stats are optional.
    }

    // The scans above yield to other requests. Never attribute an older
    // snapshot to a user who acquired this ID during a scan.
    const { owners: current } = sessionAttribution(ctx.sessions, ctx.store.getState().sessions);
    for (const [id, owner] of owners) {
      if (current.get(id) !== owner) owners.set(id, undefined);
    }
    return { sources: { live, persisted, lifecycle, history, mux }, owners };
  }

  /**
   * Publish a merged unified list as the past-session search index (issue #261).
   * The snapshot is stored UNSCOPED with a per-row owner, so it must only ever be
   * built from an unscoped merge, `harvestSources()` in search-routes re-applies
   * the ownership check on read.
   */
  function publishHistorySessionIndex(merged: UnifiedSessionItem[], ownerById: Map<string, string | undefined>): void {
    const liveIds = new Set(ctx.sessions.keys());
    setHistorySessionIndex(buildHistorySessionIndexItems(merged, ownerById, liveIds));
  }

  // Rebuild hook for the search route: it kicks this (fire-and-forget) when the
  // snapshot goes stale, so a search never pays for the scan itself.
  setHistoryIndexRefresher(async () => {
    if (ctx.testMode) return;
    const { sources, owners } = await gatherUnifiedInputs();
    publishHistorySessionIndex(mergeUnifiedSessions(sources), owners);
  });

  // Unified, read-only session list: merges live + persisted + lifecycle +
  // transcript history + mux stats into one de-duplicated, searchable list
  // (COD-121). Rust merges only the sources admitted for this view.
  app.get('/api/sessions/unified', async (req) => {
    const query = req.query as { q?: string; offset?: string; limit?: string };

    if (ctx.testMode) {
      return { sessions: [], total: 0 };
    }

    const { sources, owners } = await gatherUnifiedInputs();
    const user = getAuthUser(req);
    const scoped = isMultiUserMode() && user.role !== 'admin';
    const owned = (id: string) => canAccessOwned(user, owners.get(id));
    const merged = mergeUnifiedSessions(scoped ? {
      live: sources.live.filter((row) => owned(row.id)),
      persisted: sources.persisted.filter((row) => owned(row.id)),
      lifecycle: sources.lifecycle.filter((row) => owned(row.sessionId)),
      history: [],
      mux: sources.mux.filter((row) => owned(row.sessionId)),
    } : sources);

    // Refresh the search index off the back of this request, the home screen
    // fetches this endpoint whenever it opens, which is the same screen the
    // search box lives on, so the snapshot is warm before anyone types. A scoped
    // merge is a per-user subset and would corrupt the shared snapshot, so that
    // path re-merges unscoped instead (multi-user is opt-in and rarely hit).
    publishHistorySessionIndex(scoped ? mergeUnifiedSessions(sources) : merged, owners);

    const offset = query.offset !== undefined ? parseInt(query.offset, 10) : undefined;
    const limit = query.limit !== undefined ? parseInt(query.limit, 10) : undefined;
    return filterAndPaginate(merged, {
      q: query.q,
      offset: Number.isNaN(offset as number) ? undefined : offset,
      limit: Number.isNaN(limit as number) ? undefined : limit,
    });
  });

  // ═══════════════════════════════════════════════════════════════
  // Paste Image (clipboard / drag-drop upload)
  // ═══════════════════════════════════════════════════════════════

  const ALLOWED_IMAGE_EXTS = new Set(['.png', '.jpg', '.jpeg', '.gif', '.webp', '.bmp', '.heic', '.heif']);
  // Single-sourced from the attachment registry (what the file viewer can also play),
  // so an uploaded video is a type that previews. 3gp/mkv are deliberately out: they
  // would upload but not preview, and a phone's camera roll produces neither.
  const ALLOWED_VIDEO_EXTS = new Set([...VIDEO_ATTACHMENT_EXTENSIONS].map((e) => `.${e}`));
  const VIDEO_MIME_EXT: Record<string, string> = {
    mp4: '.mp4',
    quicktime: '.mov',
    'x-m4v': '.m4v',
    webm: '.webm',
    ogg: '.ogv',
  };
  // The per-file size cap (MAX_PASTE_IMAGE_BYTES) is enforced by @fastify/multipart (registered in server.ts).

  app.post('/api/sessions/:id/paste-image', async (req, reply) => {
    // CSRF defense: state-changing routes must come from same origin.
    // Cookies are SameSite=lax, multipart/form-data is a "simple" CORS request
    // (no preflight), so a cross-origin <form enctype="multipart/form-data">
    // submit attaches the session cookie unimpeded. Reject unless Origin/Referer
    // matches req.host. Non-browser clients (no Origin AND no Referer) must
    // supply X-Reverie-CSRF — a header browsers cannot add cross-origin without
    // a preflight, which our CORS config does not allow from other origins.
    const reqHost = req.headers.host;
    const origin = req.headers.origin;
    const referer = req.headers.referer;
    let csrfOk = false;
    if (origin) {
      try {
        csrfOk = new URL(origin).host === reqHost;
      } catch {
        /* invalid Origin → not ok */
      }
    } else if (referer) {
      try {
        csrfOk = new URL(referer).host === reqHost;
      } catch {
        /* invalid Referer → not ok */
      }
    } else {
      csrfOk = !!req.headers['x-reverie-csrf'];
    }
    if (!csrfOk) {
      reply.code(403);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'CSRF check failed');
    }

    const { id } = req.params as { id: string };
    // `?kind=video` selects the disk-streamed path (see below). It is read here so the
    // rate check draws on the right bucket before any work: videos get 3/min, images 30.
    const isVideo = (req.query as { kind?: string }).kind === 'video';

    // Rate limit per (IP, sessionId). Defends against disk-fill DoS — even an
    // authenticated client can otherwise loop large uploads. Videos get their own,
    // far lower bucket because the per-file cap is 1GB (see the bucket constants).
    const rateKey = `${req.ip}:${id}`;
    if (!(isVideo ? consumeVideoToken(rateKey) : consumePasteToken(rateKey))) {
      reply.code(429);
      reply.header('Retry-After', '60');
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        isVideo
          ? 'Rate limit exceeded (3 video uploads/min per session)'
          : 'Rate limit exceeded (30 uploads/min per session)'
      );
    }

    const session = findSessionOrFail(ctx, id, req);

    // The file lands on THIS host under the session's working directory, which
    // for a remote (SSH) session is the remote path: the agent there could never
    // read it, and the write would land in a same-named local directory or fail.
    // An owned Docker case is fine, its workspace is bind-mounted at the same
    // absolute path; an adopted container (owned: false) mounts nothing, so its
    // agent reads the file only if the container exposes that host path.
    if (session.remote) {
      reply.code(400);
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        'Prompt uploads are not supported for remote (SSH) sessions'
      );
    }

    // The upload is written under session.workingDir (ensureUploadDir below), and
    // a live session's workspace can sit on a network mount that stopped answering.
    // Probe it bounded before the first disk touch, as #516 requires for a path the
    // user named, so one dead mount cannot freeze a libuv threadpool worker per
    // upload. Only "unknown" (the mount is not answering) is refused here, the way
    // the create route does; absent / not-a-directory keep ensureUploadDir's own
    // errors, since a live session's workspace should be neither.
    if ((await probePathKind(session.workingDir, { pastCap: true })) === 'unknown') {
      return createErrorResponse(
        ApiErrorCode.OPERATION_FAILED,
        describeUnknownPath('Workspace', session.workingDir, { pastCap: true })
      );
    }

    if (!req.isMultipart()) {
      reply.code(400);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Expected multipart/form-data');
    }

    // Read the single file part. @fastify/multipart enforces the per-file size
    // cap (MAX_PASTE_IMAGE_BYTES) and the 1-file/4-field count limits (server.ts),
    // replacing a hand-rolled
    // boundary scanner with several bugs: literal boundary matches anywhere in
    // body, LF-only clients silently corrupted the last byte (hard-coded \r\n
    // offsets), no part-count cap.
    // `?kind=video` (read above for the rate check) is the ONLY way onto the video
    // path: it selects the larger, disk-streamed budget before the part is seen
    // (busboy takes its limits up front), and it admits video types alone, so an
    // image can never ride the video cap through memory. Without it the route is
    // byte-identical to the image-only version. Truncation is checked on the stream
    // below rather than thrown, since the file is being written as it arrives.
    let part: import('@fastify/multipart').MultipartFile | undefined;
    try {
      part = await req.file(
        isVideo ? { limits: { fileSize: MAX_PASTE_VIDEO_BYTES }, throwFileSizeLimit: false } : undefined
      );
    } catch (err: unknown) {
      reply.code(413);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, getErrorMessage(err) || 'Invalid multipart payload');
    }
    if (!part) {
      reply.code(400);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'No image uploaded');
    }
    if (part.fieldname !== 'image') {
      reply.code(400);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, `Unexpected field "${part.fieldname}", expected "image"`);
    }

    if (isVideo) {
      let ext = '';
      if (part.filename) {
        const origExt = extname(part.filename).toLowerCase();
        if (ALLOWED_VIDEO_EXTS.has(origExt)) ext = origExt;
      }
      const videoMime = (part.mimetype || '').toLowerCase().match(/^video\/(mp4|quicktime|x-m4v|webm|ogg)$/);
      if (videoMime) ext = VIDEO_MIME_EXT[videoMime[1]] ?? ext;
      if (!ext) {
        await finished(part.file.resume()).catch(() => {});
        reply.code(400);
        return createErrorResponse(
          ApiErrorCode.INVALID_INPUT,
          `Unsupported video type. Allowed: ${[...ALLOWED_VIDEO_EXTS].join(', ')}`
        );
      }
      const imageDir = await ensureUploadDir(session.workingDir);
      if (!imageDir) {
        await finished(part.file.resume()).catch(() => {});
        reply.code(403);
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, `${uploadDirectoryNames()[0]} is not a regular directory`);
      }
      const { filename, filepath, fh } = await openPasteFile(imageDir, ext);
      // Written as it arrives: a phone video is far too large to buffer the way an
      // image is. The container is judged on the first 12 bytes as soon as they are
      // in, so a mislabeled upload stops touching disk at its first chunk; the rest
      // of the body is drained unwritten (as busboy does past its own size limit),
      // which is what lets the answer reach the client. A transfer that dies midway
      // (the phone left the network) leaves no partial file behind.
      const head = Buffer.alloc(12);
      let headLen = 0;
      let mislabeled = false;
      try {
        for await (const chunk of part.file) {
          if (mislabeled) continue;
          if (headLen < head.length) {
            headLen += chunk.copy(head, headLen, 0, head.length - headLen);
            mislabeled = headLen === head.length && !imageMagicMatchesExt(head, ext);
            if (mislabeled) continue;
          }
          // writeFile loops until the whole chunk is on disk; a bare write() may be short.
          await fh.writeFile(chunk);
        }
      } catch (err: unknown) {
        await fs.unlink(filepath).catch(() => {});
        throw err;
      } finally {
        await fh.close();
      }
      let failure: { status: number; message: string } | null = null;
      if (headLen === 0) failure = { status: 400, message: 'Empty file' };
      else if (!imageMagicMatchesExt(head.subarray(0, headLen), ext)) {
        console.warn(
          `[paste-image] video magic mismatch: filename=${JSON.stringify(part.filename)} mime=${JSON.stringify(part.mimetype)} declaredExt=${ext} magic=${head.subarray(0, headLen).toString('hex')}`
        );
        failure = { status: 415, message: `Video bytes do not match declared type ${ext}` };
      } else if (part.file.truncated) {
        const maxMb = Math.round(MAX_PASTE_VIDEO_BYTES / (1024 * 1024));
        failure = { status: 413, message: `File too large (max ${maxMb}MB)` };
      }
      if (failure) {
        await fs.unlink(filepath).catch(() => {});
        reply.code(failure.status);
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, failure.message);
      }
      return { path: filepath, filename };
    }

    let imageBytes: Buffer;
    try {
      imageBytes = await part.toBuffer();
    } catch (err: unknown) {
      reply.code(413);
      const maxMb = Math.round(MAX_PASTE_IMAGE_BYTES / (1024 * 1024));
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, getErrorMessage(err) || `File too large (max ${maxMb}MB)`);
    }
    if (imageBytes.length === 0) {
      reply.code(400);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Empty file');
    }

    // Determine extension from filename or Content-Type.
    let ext = '.png';
    if (part.filename) {
      const origExt = extname(part.filename).toLowerCase();
      if (ALLOWED_IMAGE_EXTS.has(origExt)) ext = origExt;
    }
    const mimeMatch = (part.mimetype || '').toLowerCase().match(/^image\/(png|jpeg|jpg|webp|gif|bmp|heic|heif)$/);
    if (mimeMatch) {
      const map: Record<string, string> = {
        png: '.png',
        jpeg: '.jpg',
        jpg: '.jpg',
        webp: '.webp',
        gif: '.gif',
        bmp: '.bmp',
        heic: '.heic',
        heif: '.heif',
      };
      ext = map[mimeMatch[1]] ?? ext;
    }

    if (!ALLOWED_IMAGE_EXTS.has(ext)) {
      reply.code(400);
      return createErrorResponse(
        ApiErrorCode.INVALID_INPUT,
        `Unsupported image type: ${ext}. Allowed: ${[...ALLOWED_IMAGE_EXTS].join(', ')}`
      );
    }

    // Route HEIC on the raw bytes, NOT the declared ext/mime: on some Android
    // galleries (e.g. MIUI) a HEIF comes back mislabeled as image/jpeg, and
    // browsers that cannot decode HEIF upload the original file as-is — so a
    // HEIC payload can arrive under any declared type. Filename and
    // Content-Type are attacker-supplied anyway; only the bytes are trusted.
    if (imageMagicMatchesExt(imageBytes, '.heic')) {
      try {
        imageBytes = await convertHeicToJpeg(imageBytes);
        ext = '.jpg';
      } catch (err: unknown) {
        console.warn(
          `[paste-image] HEIC conversion failed: filename=${JSON.stringify(part.filename)} mime=${JSON.stringify(part.mimetype)} error=${getErrorMessage(err)}`
        );
        reply.code(415);
        return createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Could not convert HEIC image to JPEG');
      }
    } else if (!imageMagicMatchesExt(imageBytes, ext)) {
      // Sniff actual bytes — a polyglot HTML/PNG would otherwise pass and
      // serve back with image/png MIME. Log the real header so format
      // mismatches can be pinned down without a reproduce-and-guess loop. The
      // client re-encodes images to JPEG/PNG before upload, so this is rare.
      console.warn(
        `[paste-image] magic mismatch: filename=${JSON.stringify(part.filename)} mime=${JSON.stringify(part.mimetype)} declaredExt=${ext} magic=${imageBytes.subarray(0, 12).toString('hex')}`
      );
      reply.code(415);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, `Image bytes do not match declared type ${ext}`);
    }

    // {workingDir}/.reverie-uploads/, see ensureUploadDir.
    const imageDir = await ensureUploadDir(session.workingDir);
    if (!imageDir) {
      reply.code(403);
      return createErrorResponse(ApiErrorCode.INVALID_INPUT, `${uploadDirectoryNames()[0]} is not a regular directory`);
    }
    const { filename, filepath, fh } = await openPasteFile(imageDir, ext);
    try {
      await fh.writeFile(imageBytes);
    } finally {
      await fh.close();
    }

    return { path: filepath, filename };
  });
}

function retiredRemoteSession(reply: FastifyReply) {
  return reply.code(410).send(createErrorResponse(ApiErrorCode.OPERATION_FAILED, REMOTE_SSH_SESSIONS_RETIRED));
}

/** A spawn refused by the company keeps its own meaning: a name clash is a 409, an unknown employee a 404, a foreign caller a 403. */
function spawnRefusalCode(error: unknown): ApiErrorCode {
  if (!(error instanceof CompanyError)) return ApiErrorCode.INVALID_INPUT;
  if (error.status === 403) return ApiErrorCode.FORBIDDEN;
  if (error.status === 404) return ApiErrorCode.NOT_FOUND;
  if (error.status === 409) return ApiErrorCode.CONFLICT;
  return ApiErrorCode.INVALID_INPUT;
}

function threadLaunchFailure(outcome: ThreadRefusal) {
  const refusal = createErrorResponse(ApiErrorCode.CONFLICT, outcome.refusal);
  return outcome.unconfirmedStop === undefined
    ? refusal
    : { ...refusal, recoveryRequired: true, sessionId: outcome.unconfirmedStop, replacementClaim: 'held' as const };
}

/** The thread an employee's replacement resumes: the employee's own, else the one the replaced session was running. */
function employeeThread(
  ctx: { store: { getSession(id: string): { openCodeConfig?: { continueSession?: unknown } } | null | undefined } },
  identity: { threadId?: string; replacesSessionId?: string } | undefined
): string | undefined {
  if (!identity) return undefined;
  if (identity.threadId) return identity.threadId;
  const old = identity.replacesSessionId
    ? ctx.store.getSession(identity.replacesSessionId)?.openCodeConfig?.continueSession
    : undefined;
  return typeof old === 'string' ? old : undefined;
}

/** A caller's own `continueSession` wins; otherwise the employee's thread is resumed. */
function withEmployeeThread<T extends { continueSession?: unknown } | undefined>(
  config: T,
  thread: string | undefined
): T {
  if (!thread || config?.continueSession) return config;
  return { ...config, continueSession: thread } as T;
}
