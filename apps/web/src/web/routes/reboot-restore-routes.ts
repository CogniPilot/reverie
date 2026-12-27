/**
 * @fileoverview Reboot-restore routes: offer back the sessions a host reboot destroyed.
 *
 * The boot pass leaves a plan in `web/reboot-restore-registry` when the machine
 * plausibly rebooted. The board reads it, shows a banner, and the user decides:
 * - `GET  /api/reboot-restore`: what is on offer, ownership-scoped
 * - `POST /api/reboot-restore/restore`: rebuild some or all of it
 * - `POST /api/reboot-restore/dismiss`: drop the offer
 *
 * A click, not the heuristic, is what creates panes. The heuristic only decides
 * whether the banner appears, so a wrong yes costs a line of text the user
 * dismisses rather than N CLI processes nobody asked for.
 *
 * Rebuilding is take-then-build: entries leave the plan synchronously at the top
 * of the route, before the first `await`, and the whole route is single-flighted,
 * so a double-click or two devices cannot put two panes on one conversation.
 * Three things are re-checked at click time rather than trusted from boot: the
 * owner's privilege grant, the workspace still being on disk, and the
 * conversation not already being live because the user resumed it by hand.
 *
 * A rebuilt session comes back attached and idle. Its terminal scrollback is
 * gone, because the pane is new. The banner says so.
 */

import { FastifyInstance } from 'fastify';
import { SessionCapacityError } from '../../session-capacity.js';
import { existsSync } from 'node:fs';
import { ApiErrorCode, createErrorResponse, getErrorMessage } from '../../types.js';
import { RebootRestoreRequestSchema } from '../schemas.js';
import {
  parseBody,
  getAuthUser,
  canAccessOwned,
  ownerFor,
  isWorkingDirAllowedForUsername,
  sessionCapacityMessage,
} from '../route-helpers.js';
import { rebootRestoreRegistry, type RebootRestoreFlight } from '../reboot-restore-registry.js';
import {
  nativeResumeThread,
  rejectAlreadyLive,
  type RebootObservations,
  type RebootRestoreEntry,
  type RebootRestoreRejection,
} from '../../reboot-restore.js';
import { clampEnvOverridesForOwner } from '../../session-env-clamp.js';
import {rebootRestoreLaunchConfig} from '../../utils/native-thread-profile.js';
import { Session } from '../../session.js';
import { resolveClaudeModeForUsername } from '../../user-store.js';
import { getCli } from '../../config/cli-registry/registry.js';
import { agentSkillDir, applyWorkspaceHooks, seedAgentSessionPreamble } from '../../hooks-config.js';
import { getLifecycleLog } from '../../session-lifecycle-log.js';
import { STATS_COLLECTION_INTERVAL_MS } from '../../config/server-timing.js';
import { SseEvent } from '../sse-events.js';
import { rebootSessionConfig } from '../../rust-front/session-restore.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import type { SessionPort, EventPort, ConfigPort, InfraPort } from '../ports/index.js';
import type { PersistedSessionRestore } from '../ports/session-port.js';

type RebootRestoreCtx = SessionPort & EventPort & ConfigPort & InfraPort;

/** The banner's view of one restorable session. The record itself never leaves the server. */
function toBannerItem(entry: RebootRestoreEntry) {
  return {
    id: entry.sessionId,
    name: entry.name,
    workingDir: entry.workingDir,
    mode: entry.mode,
    owner: entry.owner,
  };
}

export function registerRebootRestoreRoutes(
  app: FastifyInstance, ctx: RebootRestoreCtx, isPersonalSession: (sessionId: string) => boolean
): void {
  const accessorFor = (req: Parameters<typeof getAuthUser>[0]) => {
    const user = getAuthUser(req);
    return (owner: string | undefined, sessionId: string) => canAccessOwned(user, owner) && isPersonalSession(sessionId);
  };

  // ========== What is on offer ==========

  app.get('/api/reboot-restore', async (req) => {
    const entries = rebootRestoreRegistry.list(accessorFor(req));
    return {
      sessions: entries.map(toBannerItem),
      // Said plainly here so the banner never implies a full restore: the pane is
      // new, so the conversation continues and the terminal history does not.
      scrollbackRestored: false,
    };
  });

  // ========== Spend it ==========

  app.post('/api/reboot-restore/restore', async (req, reply) => {
    const body = parseBody(RebootRestoreRequestSchema, req.body, 'Invalid reboot restore request');
    const canAccess = accessorFor(req);
    const owner = ownerFor(req);

    // Take BEFORE the first await: a second click must find nothing to spend.
    // The flight is per owner, because `take()` already guarantees two callers
    // never receive the same entry, so one user's restore need not block another's.
    const flight = rebootRestoreRegistry.begin(owner);
    if (!flight) {
      return reply.code(409).send(createErrorResponse(ApiErrorCode.CONFLICT, 'A reboot restore is already running'));
    }
    try {
      const taken = flight.take(canAccess, body.sessionIds);
      if (taken.length === 0) return { restored: [], skipped: [] };
      return await spendRebootRestore(ctx, taken, isPersonalSession, { flight });
    } finally {
      flight.finish();
    }
  });

  // ========== Drop it ==========

  app.post('/api/reboot-restore/dismiss', async (req) => {
    const dismissed = rebootRestoreRegistry.clear(accessorFor(req));
    return { dismissed };
  });
}

function retainHeldRestore(ctx: RebootRestoreCtx, session: Session, published: () => boolean): void {
  const current = () => published() && ctx.sessions.get(session.id) === session;
  if (!current()) return;
  try {
    ctx.persistSessionStateNow(session);
  } catch (err) {
    console.error(`[reboot-restore] could not save the held launch: ${getErrorMessage(err)}`);
  }
  if (!current()) return;
  try {
    ctx.broadcast(SseEvent.SessionCreated, ctx.getSessionStateWithRespawn(session));
  } catch (err) {
    console.error(`[reboot-restore] could not announce the held session: ${getErrorMessage(err)}`);
  }
}

// The live registration can precede its saved record. Include both until
// publication catches up and exclude only this attempt's exact registration.
function liveRebootPanes(ctx: RebootRestoreCtx, own?: Session) {
  const sessions: string[] = [];
  const conversations: string[] = [];
  for (const [id, session] of ctx.sessions) {
    if (own === session && id === own.id) continue;
    sessions.push(id);
    const record = ctx.store.getSession(id);
    const saved = record ? nativeResumeThread(record) : undefined;
    for (const thread of [session.claudeSessionId, session.nativeResumeThread, saved]) {
      if (thread) conversations.push(thread);
    }
  }
  return { sessions, conversations };
}

/**
 * Rebuild `taken` entries with their saved ids. Shared by the Restore click and the
 * boot-time auto-restore of pinned sessions, so both apply the same checks: already
 * live (by id or open conversation), capacity, workspace present and allowed. Entries
 * that never became a pane remain held until the native flight finishes.
 */
export async function spendRebootRestore(
  ctx: RebootRestoreCtx,
  taken: readonly RebootRestoreEntry[],
  shouldRestore: (sessionId: string) => boolean,
  options: { attachOnly?: boolean; flight?: RebootRestoreFlight } = {}
): Promise<{ restored: ReturnType<typeof toBannerItem>[]; skipped: RebootRestoreRejection[] }> {
  // Drop conversations already on screen even if the following settings
  // lookup fails. Each later admission gets a fresh observation.
  const live = liveRebootPanes(ctx);
  const { restore, skipped } = rejectAlreadyLive(taken, live.sessions, live.conversations);
  const flight = options.flight;
  for (const entry of skipped) flight?.consume(entry.sessionId);

  const restored: ReturnType<typeof toBannerItem>[] = [];
  const failures: RebootRestoreRejection[] = [...skipped];
  const workspaceHooksEnabled = await ctx.getWorkspaceHooksEnabled();

  for (const entry of restore) {
    const ownerCurrent = () => shouldRestore(entry.sessionId);
    const offerCurrent = () => flight?.current(entry.sessionId) ?? true;
    const admit = (observations: RebootObservations) => flight
      ? flight.admitRebuild(entry.sessionId, observations)
      : nativeOffice().officeAdmitRebootRequest(JSON.stringify(entry), observations);
    const owner = ownerCurrent();
    let admission = admit({ ownerCurrent: owner });
    if (admission === 'ready') {
      admission = admit({ ownerCurrent: owner, live: liveRebootPanes(ctx) });
    }
    if (admission === 'ready') {
      admission = nativeOffice().officeRebootWorkspaceAdmission(
        () => !sessionCapacityMessage(ctx.sessions, entry.owner),
        () => existsSync(entry.workingDir),
      );
    }
    if (admission !== 'ready') {
      failures.push({ sessionId: entry.sessionId, reason: admission });
      continue;
    }
    const vacancy = ctx.claimSessionVacancy(entry.sessionId);
    if (!vacancy) {
      failures.push({ sessionId: entry.sessionId, reason: 'rebuild-failed' });
      continue;
    }
    // A vacancy protects only this id. Another session may open the same
    // conversation during any await, including transport preparation.
    let refusal: RebootRestoreRejection['reason'] | undefined;
    let candidate: Session | undefined;
    const available = (own?: Session) => {
      if (refusal) return false;
      const result = admit({ ownerCurrent: ownerCurrent(), live: liveRebootPanes(ctx, own) });
      if (result === 'ready') return true;
      refusal = result;
      return false;
    };
    try {
      // The saved owner's workspace grant still applies when another user spends the offer.
      if (!(await isWorkingDirAllowedForUsername(entry.owner, entry.workingDir))) {
        failures.push({ sessionId: entry.sessionId, reason: 'workspace-forbidden' });
        continue;
      }
      const saved = entry.state;
      const claudeModeConfig = await ctx.getClaudeModeConfig();
      const claudeMode = await resolveClaudeModeForUsername(claudeModeConfig.claudeMode, saved.owner);
      const envOverrides = await clampEnvOverridesForOwner(saved.owner,
        (saved as {__envOverrides?: Record<string,string>}).__envOverrides);
      // Revalidate the current protocol after awaited grant/config checks and
      // before constructing a session. The retained offer is not launch authority.
      const launch = rebootRestoreLaunchConfig(saved, entry.resumeConversationId);
      if (!vacancy.current() || !available())
        throw new Error('Recovery canceled or the original session vacancy changed');
      const session = new Session({
        ...rebootSessionConfig(saved),
        ...launch,
        workerAttachOnly: options.attachOnly,
        mux: ctx.mux,
        useMux: true,
        claudeMode,
        allowedTools: claudeModeConfig.allowedTools,
        envOverrides,
      });

      candidate = session;
      const selected = () => available(vacancy.published() ? session : undefined);
      const current = () => vacancy.rebuildCurrent(ownerCurrent(), offerCurrent());
      const mayDispatch = () => {
        try {
          return current() && available(session);
        } catch (err) {
          // The writer needs an explicit refusal before it publishes any intent.
          // Leave the offer intact if another session cannot be inspected.
          console.warn(`[reboot-restore] launch check failed: ${getErrorMessage(err)}`);
          refusal = 'rebuild-failed';
          return false;
        }
      };
      const assertCurrent = () => {
        if (!current())
          throw new Error('Recovery canceled by current owner intent or session replacement');
      };
      let restore: PersistedSessionRestore | undefined;
      const completed = await vacancy.runRebuild(ownerCurrent, offerCurrent, {
        async register() {
          await ctx.addSession(session, undefined, selected, vacancy, 'owner');
        },
        async prepare() {
          restore = ctx.preparePersistedSessionRestore(session, saved, { assertCurrent, target: 'launch' });
          await restore.beforeSpawn();
        },
        listen: () => ctx.setupSessionListeners(session),
        async start() {
          if (!mayDispatch()) throw new Error('Recovery launch is no longer available');
          await session.startInteractive(current, mayDispatch);
        },
        'restore-history'() {
          if (!restore) throw new Error('Session rebuild preparation is unavailable');
          restore.afterSpawn();
        },
        persist: () => ctx.persistSessionState(session),
        async 'install-hooks'() {
          if (workspaceHooksEnabled && getCli(session.mode)?.capabilities.hooks === 'always') {
            await applyWorkspaceHooks(session.workingDir, true).catch((err: unknown) =>
              console.warn(`[reboot-restore] hook install failed for ${session.workingDir}: ${getErrorMessage(err)}`)
            );
          }
        },
        async 'seed-preamble'() {
          const skillDir = agentSkillDir(getCli(session.mode)?.capabilities);
          const skillEnabled = skillDir && (await ctx.getAgentSkillEnabled());
          assertCurrent();
          if (skillEnabled) {
            await seedAgentSessionPreamble(session.id).catch((err: unknown) =>
              console.warn(`[agent-skill] preamble seed failed for ${session.id}: ${getErrorMessage(err)}`)
            );
          }
        },
        announce() {
          getLifecycleLog().log({ event: 'recovered', sessionId: session.id, name: session.name });
          ctx.broadcast(SseEvent.SessionCreated, ctx.getSessionStateWithRespawn(session));
        }
      });
      if (!completed) throw new Error('Recovery canceled by current owner intent or session replacement');
      restored.push(toBannerItem(entry));
      flight?.consume(entry.sessionId);
    } catch (err) {
      if (candidate?.providerDispatchHeld) {
        // A provider may already be running. Preserve its original observers,
        // registration and intent so reconciliation can inspect that terminal.
        flight?.consume(entry.sessionId);
        failures.push({ sessionId: entry.sessionId, reason: 'operation-unconfirmed' });
        retainHeldRestore(ctx, candidate, vacancy.published);
        continue;
      }
      if (err instanceof SessionCapacityError) {
        failures.push({ sessionId: entry.sessionId, reason: 'capacity-reached' });
        continue;
      }
      // One entry that will not start must not stop the rest of the pass, and
      // must not leave a registered session with no pane behind it: by this
      // point the session is in `ctx.sessions`, holds a tab-layout slot and has
      // listeners.
      //
      // Reaching this is rarer than it looks, measured against a real server:
      // the CLI resolver finds its binary by absolute path rather than through
      // PATH, and tmux falls back to another directory rather than failing when
      // it cannot enter the workspace, so neither of the two obvious "freshly
      // booted machine" failures throws. What is left is the mux layer itself
      // failing, which is why this path is defended rather than expected.
      if (!refusal) console.error(`[reboot-restore] failed to rebuild ${entry.sessionId}:`, err);
      // Not cleanupSession(): that is the user-initiated delete, and it would
      // count this session's historical tokens into the lifetime totals, demote
      // a pinned record to `stopped` (which this pass reads as an intentional
      // kill, making the session permanently unrestorable) and delete the
      // workspace's `.reverie-uploads`. This undoes only the construction.
      // Only discard the object this attempt registered, never a replacement with the same id.
      if (vacancy.published())
        await ctx
          .discardPartiallyBuiltSession(entry.sessionId)
          .catch((discardErr: unknown) =>
            console.error(`[reboot-restore] discarding a failed rebuild failed: ${getErrorMessage(discardErr)}`)
          );
      // Native admission consumes a live conflict. Other failures stay on offer for retry.
      failures.push({ sessionId: entry.sessionId, reason: refusal ?? 'rebuild-failed' });
      continue;
    } finally {
      vacancy.release();
    }
  }

  if (restored.length > 0) {
    // A reboot leaves recovery with nothing alive to find, so its own block never
    // started the stats collector. A start replaces a running interval, so it is
    // safe to ask whether or not the collector is already running. The restore
    // never waits for it or fails with it: the Rust terminal owner samples.
    void ctx.terminals.statsStart(STATS_COLLECTION_INTERVAL_MS).catch((err: unknown) => {
      console.warn(`[reboot-restore] process statistics did not start: ${getErrorMessage(err)}`);
    });
  }

  return { restored, skipped: failures };
}

/**
 * After a restart, rebuild the pinned sessions in the plan without waiting for a click.
 * The server calls this only when the owner enabled it (`rebootRestoreAutoPinned` in
 * settings); everything unpinned stays on offer. Runs per owner under the same
 * single-flight as the route, so a click meanwhile cannot put a second pane on a session.
 */
/**
 * The owner's switch for the boot-time auto-restore: only an explicit
 * `rebootRestoreAutoPinned: true` in settings runs it; anything else is a no-op (null).
 */
export async function autoRestorePinnedIfEnabled(
  settings: Record<string, unknown>,
  ctx: RebootRestoreCtx,
  isPersonalSession: (sessionId: string) => boolean
): Promise<{ restored: string[]; skipped: RebootRestoreRejection[] } | null> {
  if (settings.rebootRestoreAutoPinned !== true) return null;
  return autoRestorePinnedSessions(ctx, isPersonalSession);
}

export async function autoRestorePinnedSessions(
  ctx: RebootRestoreCtx,
  isPersonalSession: (sessionId: string) => boolean
): Promise<{ restored: string[]; skipped: RebootRestoreRejection[] }> {
  const eligible = (_owner: string | undefined, sessionId: string) => isPersonalSession(sessionId);
  const byOwner = new Map<string | undefined, string[]>();
  for (const entry of rebootRestoreRegistry.list(eligible, true)) {
    byOwner.set(entry.owner, [...(byOwner.get(entry.owner) ?? []), entry.sessionId]);
  }
  const restored: string[] = [];
  const skipped: RebootRestoreRejection[] = [];
  for (const [owner, sessionIds] of byOwner) {
    const flight = rebootRestoreRegistry.begin(owner);
    if (!flight) continue; // a click is already restoring for this owner
    let taken: RebootRestoreEntry[] = [];
    try {
      taken = flight.take((candidateOwner, id) => candidateOwner === owner && eligible(candidateOwner, id), sessionIds, true);
      const result = await spendRebootRestore(ctx, taken, isPersonalSession, { flight });
      restored.push(...result.restored.map((item) => item.id));
      skipped.push(...result.skipped);
    } catch (err) {
      // One owner's failure (a settings or grant lookup that throws before any entry's own
      // guard) must not stop the others; what never became a pane goes back on offer.
      console.error(`[reboot-restore] auto-restore pass failed for ${owner ?? 'the single user'}:`, err);
      skipped.push(...taken.filter((entry) => flight.current(entry.sessionId))
        .map((entry) => ({ sessionId: entry.sessionId, reason: 'rebuild-failed' as const })));
    } finally {
      flight.finish();
    }
  }
  return { restored, skipped };
}
