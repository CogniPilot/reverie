import {TerminalInputUnconfirmedError} from '../../terminal-input-outcome.js';
import { CompanyError, type CompanyService, type RuntimeRestartIntent } from '../../company-service.js';
import type { FastifyInstance, FastifyRequest } from 'fastify';
import { randomBytes } from 'node:crypto';
import type { SessionPort } from '../ports/session-port.js';
import type { EventPort } from '../ports/event-port.js';
import { SseEvent } from '../sse-events.js';
import { finishConfirmedOwnerStop, ownerStopPending, pendingOwnerStops, recordOwnerStop, settleOwnerStopRecord } from '../../owner-stop-journal.js';
import {ProviderDispatchUnconfirmedError, type Session} from '../../session.js';
import { getCli } from '../../config/cli-registry/registry.js';
import { selectedSubscription } from '../../subscription-profiles.js';
import { readCustomModelHosts } from '../../custom-model-hosts.js';
import { resolveLocalModelProfile } from '../../local-model-profile.js';
import { applyCustomModelInjection, removeConfigDir } from '../../custom-model-injection-apply.js';
import { getDataDir } from '../../config/instance.js';
import { findSessionOrFail, invalidBody, ownerFor, resolveParentSessionId } from '../route-helpers.js';
import { hireEffort } from './company-hire-routes.js';
import { nativeOffice, type NativeOwnerStopReply, type NativeRuntimeRequest } from '../../owner-auth/native-module.js';
import type { CustomModelBookkeeping, SessionMode } from '../../types.js';
import { restartEligibility, runtimeSwitches } from '../../session-restart-policy.js';
export { runtimeSwitches } from '../../session-restart-policy.js';

function decodeRuntime(body: unknown): NativeRuntimeRequest {
  const input = nativeOffice().officeDecodeRuntimeRequest(JSON.stringify(body) ?? '');
  if (typeof input === 'string') invalidBody(input);
  return input;
}

export function runtimeView(session: Session) {
  const custom = session.getCustomModelForPersist();
  const { model, effort } = session.runtimeModelSettings(hireEffort(session.mode).field);
  return {
    mode: session.mode,
    source: custom ? { kind: 'local', endpointId: custom.endpointId } : session.subscriptionProfile ? { kind: 'subscription', profileId: session.subscriptionProfile.id } : null,
    model: custom?.modelId ?? model,
    effort,
  };
}

/**
 * An owner stop's timing. The laptop sends no signal after `dispatchMs` from the request. When the stop's answer is lost,
 * the website asks the laptop to settle it every `settleRetryMs`; no amount of elapsed time settles it by itself.
 */
export interface StopBounds { dispatchMs: number; settleRetryMs: number }
export const STOP_BOUNDS: StopBounds = { dispatchMs: 25_000, settleRetryMs: 5_000 };
/** Supplies the original laptop's settlement reply to the native journal. */
export async function settleOwnerStop(laptopStop: LaptopAgentStop, sessionId: string, fence: string, retryMs: number): Promise<void> {
  return settleOwnerStopRecord(sessionId, fence, retryMs, async () =>
    JSON.stringify(await laptopStop.settle(sessionId, fence)) ?? '');
}

/**
 * After a restart: resume settling every recorded owner stop. Each session's input, restarts and pane replacement stay
 * held (by its record) until the laptop settles the stop, and the record is then removed. Resolves, per record, once its
 * restart hold is back and settling has begun; the settling itself runs until the laptop answers. session names the
 * restored session for a record, if any, for the log.
 */
export function resumeOwnerStops(laptopStop: LaptopAgentStop, session?: (id: string) => Session | undefined,
  retryMs = STOP_BOUNDS.settleRetryMs): Promise<void>[] {
  return pendingOwnerStops().map(async ([id, stop]) => {
    if (!stop.fence) return;
    const release = runtimeSwitches.claim(id);
    if (!release) return;
    console.log(`[owner-stop] holding ${session?.(id) ? 'restored' : 'unrestored'} session ${id.slice(0, 8)} until its stop is settled`);
    void settleOwnerStop(laptopStop, id, stop.fence, retryMs)
      .catch((error) => console.error('[owner-stop] settlement is unavailable; holding input:', error))
      .finally(release);
  });
}

export interface LaptopAgentStop {
  stop(sessionId: string, notAfter: number, fence: string): Promise<unknown>;
  settle(sessionId: string, fence: string): Promise<unknown>;
}

export function registerSessionRuntimeRoutes(app: FastifyInstance, ctx: SessionPort & Partial<EventPort> & { mux?: { updateSessionMode(id: string, mode: SessionMode): unknown } }, verifiedOwner: (req: FastifyRequest) => boolean, loadSession?: (id: string, req: FastifyRequest) => Session | undefined, company?: CompanyService, onRuntimeSaved?: (session: Session, stillCurrent: () => boolean, preserveRecipe?: boolean) => Promise<void>,
  laptopStop?: LaptopAgentStop, deadPaneWaitMs = 15_000, stopBounds: StopBounds = STOP_BOUNDS) {
  const switching = runtimeSwitches;
  const authorize = (req: FastifyRequest) => req.headers['x-reverie-parent-session'] === undefined && verifiedOwner(req);
  const publication = (session: Session, current: () => boolean, preserveRecipe: boolean, created: boolean) => {
    let state: unknown;
    return {
      persist: () => { ctx.persistSessionStateNow(session); },
      'save-runtime': () => onRuntimeSaved?.(session, current, preserveRecipe),
      project: () => { state = ctx.getSessionStateWithRespawn?.(session); },
      notify: () => {
        if (state !== undefined) ctx.broadcast?.(created ? SseEvent.SessionCreated : SseEvent.SessionUpdated,
          created ? state : { session: state });
      },
    };
  };
  app.post('/api/company/employees/:id/restart', async (req, reply) => {
    const id = (req.params as { id: string }).id;
    const self = req.headers['x-reverie-service-token'] === undefined
      ? resolveParentSessionId(ctx, req, undefined, ownerFor(req)) : undefined;
    if (!authorize(req) && !self) return reply.code(403).send({ success: false, error: 'Office management permission is required' });
    let action: ReturnType<CompanyService['officeAction']> | undefined;
    try { action = company?.officeAction?.(id, ownerFor(req), authorize(req) ? undefined : self); }
    catch (error) { if (error instanceof CompanyError) return reply.code(error.status).send({success:false,error:error.message}); throw error; }
    const authorized = () => action ? action.current() : authorize(req);
    if (!authorized()) return reply.code(403).send({ success: false, error: 'Office management permission is required' });
    const recovery = nativeOffice().officeDecodeRecoveryRequest(JSON.stringify(req.body ?? {}));
    if (typeof recovery === 'string') invalidBody(recovery);
    const employee = company?.view(ownerFor(req)).employees.find((e) => e.id === (req.params as { id: string }).id);
    if (!employee) return reply.code(404).send({ success: false, error: 'Unknown active company expert' });
    if (employee.onVacation) return reply.code(409).send({ success: false, error: 'Return this expert from vacation before restarting' });
    if (!authorize(req) && employee.desiredRunning === false)
      return reply.code(409).send({success:false,error:'Enter the office before restarting this expert'});
    const session = ctx.sessions.get(employee.sessionId) ?? loadSession?.(employee.sessionId, req);
    if (!session) {
      const reason = employee.runtimeRecipe
        ? { code: 'EMPLOYEE_SESSION_UNAVAILABLE', error: 'The runtime settings are saved, but the office could not open the employee’s bound session. Inspect the employee’s runtime recovery status.' }
        : { code: 'EMPLOYEE_RUNTIME_RECIPE_MISSING', error: 'No saved runtime recipe is available for this expert. Restore their runtime settings before restarting.' };
      return reply.code(409).send({ success: false, ...reason });
    }
    // A wedged agent on an isolated laptop cannot change runtime in place. With the owner's confirmed recovery, the
    // broker stops only that agent's in-laptop process group (no exit receipt, so the laptop keeps running) and the
    // dead-pane recovery below relaunches it with the saved recipe and thread. Raw terminal output is not counted as
    // activity here: a stuck agent keeps redrawing its status line.
    if (!session.hasDeadPane?.() && recovery.forceRestart && laptopStop && process.env.REVERIE_WORKER_SOCKET) {
      if (employee.desiredRunning === false)
        return reply.code(409).send({ success: false, error: 'Enter the office before restarting this expert' });
      if (recovery.confirmSessionId !== session.id)
        return reply.code(409).send({ success: false, error: 'Confirm this current expert session before recovery' });
      // A start, restart or attach in progress may be about to create a process; a stop must not race it (the session refuses
      // any new process while a stop is recorded, see Session._refuseNewProcessWhileStopHeld).
      if (runtimeSwitches.has(session.id) || ownerStopPending(session.id) || session.paneLifecycleInFlight || session.runningTaskCount > 0 || session.paneDialog)
        return reply.code(409).send({ success: false, error: 'Wait for running tasks, an open dialog or an existing restart to finish' });
      if (session.lastSubmitAt > 0 && Date.now() - session.lastSubmitAt < 120_000)
        return reply.code(409).send({ success: false, error: 'Input reached this expert within two minutes; wait before recovering it' });
      const registered = ctx.captureSessionRegistration(session);
      const selection = session.captureRuntimeSelection();
      const pane = session.captureOwnerStopPane(() => authorized() && registered() && selection());
      if (!pane)
        return reply.code(409).send({ success: false, error: 'The current expert pane could not be identified for recovery' });
      // The checks above and this hold run with no await between them: from here no input (a person's included) can reach
      // the agent the owner confirmed as stalled, so the stop below cannot kill newly accepted work. Held until the stop resolves.
      const releaseInput = session.holdInputForRecovery();
      if (!releaseInput)
        return reply.code(409).send({ success: false, error: 'Input is being typed to this expert; wait before recovering it' });
      const release = runtimeSwitches.claim(session.id);
      if (!release) {
        releaseInput();
        return reply.code(409).send({ success: false, error: 'An existing restart is holding this session' });
      }
      const notAfter = Date.now() + stopBounds.dispatchMs, fence = randomBytes(16).toString('hex');
      // Written (fsync'd) before the request, so that a website restart keeps holding this agent's input until the stop is
      // settled: every Session for this id refuses input while the record exists, and startup resumes settling it.
      const releaseClaims = () => { release(); releaseInput(); };
      const settled = () => {
        void finishConfirmedOwnerStop(session.id, fence, stopBounds.settleRetryMs)
          .catch(error => console.error('[owner-stop] could not finish a confirmed stop:', error));
        releaseClaims();
      };
      let paneCurrent: boolean;
      try {
        recordOwnerStop(session.id, { fence, notAfter });
        paneCurrent = pane.current();
      } catch {
        // Publication can fail after the rename. No broker call was made.
        settled();
        return reply.code(503).send({ success: false, error: 'The stop could not be prepared safely, so nothing was stopped. Try again.' });
      }
      let outcome: NativeOwnerStopReply;
      if (!paneCurrent) { settled(); return reply.code(409).send({success:false,error:'Office permission or employee binding changed'}); }
      try {
        const answer = await laptopStop.stop(session.id, notAfter, fence);
        outcome = nativeOffice().officeOwnerStopReply(JSON.stringify(answer) ?? '', session.id, fence);
        if (outcome.kind === 'unknown') throw new Error('The laptop returned an unconfirmed stop reply');
      } catch (error) {
        // Unknown outcome (timeout, lost connection, a failure after the signal): an engine exec the laptop accepted can
        // still run, however long ago the client gave up, and would signal whatever then holds the pane. Neither elapsed
        // time nor a dead pane releases anything: input, restarts and pane respawns stay held until the laptop settles
        // this stop's fence (it never signals, or its signal has run and exited).
        void settleOwnerStop(laptopStop, session.id, fence, stopBounds.settleRetryMs)
          .catch((error) => console.error('[owner-stop] settlement is unavailable; holding input:', error))
          .finally(releaseClaims);
        return reply.code(409).send({ success: false, error: `The laptop did not confirm the stop (${error instanceof Error ? error.message : 'unknown error'}). ` +
          'This expert\'s input, restarts and any new process in its pane stay held until the laptop confirms whether the stop ran; then open Restart again.' });
      }
      if (outcome.kind === 'refused') {
        // Definitive: the broker sent no signal, so the agent keeps running and its input is given back now.
        settled();
        return reply.code(409).send({ success: false, error: `The laptop agent was not stopped: ${outcome.message ?? 'refused'}` });
      }
      const ended = await pane.wait(deadPaneWaitMs).finally(settled);
      if (!ended || !session.hasDeadPane?.())
        return reply.code(409).send({ success: false, error: 'The agent was stopped but its session has not reported the exit yet. Open Restart again in a moment.' });
    }
    if (!authorized()) return reply.code(409).send({ success:false,error:'Office permission or employee binding changed' });
    // Preserve saved recipe/account/thread. Normal broker J decides whether
    // to reattach a live provider or stop/settle/recreate its dead inner pane.
    if (session.hasDeadPane?.()) {
      if (employee.desiredRunning === false)
        return reply.code(409).send({ success: false, error: 'Enter the office before restarting this expert' });
      if (recovery.forceRestart && recovery.confirmSessionId !== session.id)
        return reply.code(409).send({ success: false, error: 'Confirm this current expert session before recovery' });
      if (runtimeSwitches.has(session.id) || ownerStopPending(session.id) || session.runningTaskCount > 0)
        return reply.code(409).send({ success: false, error: 'Wait for running tasks or an existing restart to finish' });
      const registered = ctx.captureSessionRegistration(session);
      const pane = session.captureRecoveryPane();
      const selection = session.captureRuntimeSelection();
      const selected = () => registered() && selection();
      const expectedRuntime = JSON.stringify(runtimeView(session));
      const flight = switching.claimRecipe(session.id, 'recover-dead', () => ({
        originalPane: pane(), runningTasks: session.runningTaskCount > 0, stopPending: ownerStopPending(session.id),
      }));
      if (!flight) return reply.code(409).send({ success: false, error: 'An existing restart is holding this session' });
      let intent: RuntimeRestartIntent | undefined;
      const original = () => flight.current() && authorized() && selected() &&
        JSON.stringify(runtimeView(session)) === expectedRuntime;
      const current = () => !!intent?.current() && original();
      const updates = publication(session, current, true, false);
      try {
        intent = company?.prepareRuntimeRestart(session.id, ownerFor(req), original);
        if (!intent) return reply.code(409).send({ success: false, error: 'Current expert binding is unavailable' });
        const restart = intent;
        const complete = await flight.run(current, {
          'claim-intent': () => restart.claim(),
          'recover-dead': async () => {
            if (!await session.restartDeadCli(current))
              throw new CompanyError('Recovery was not confirmed; the expert changed, stopped or its pane is already live', 409);
          },
          ...updates,
        });
        if (!complete || !current()) return reply.code(409).send({ success: false, error: 'This expert changed or stopped during recovery' });
        return { success: true, data: { employee: company?.view(ownerFor(req)).employees.find(e => e.id === employee.id),
          sessionId: session.id, recovery: 'normal-launch-requested' } };
      } catch (error) {
        if (error instanceof ProviderDispatchUnconfirmedError) {
          await flight.retain(selected, current, updates);
          return reply.code(409).send({ success: false, error: error.message });
        }
        if (error instanceof CompanyError) return reply.code(error.status).send({ success: false, error: error.message });
        // No automatic second launch, rollback restart, lease break or provider signal.
        return reply.code(409).send({ success: false, error: 'Recovery outcome is unconfirmed. Reconnect to inspect this expert before another action.' });
      } finally { intent?.finish(); flight.release(); }
    }
    // A live isolated laptop is never replaced in place: the runtime route refuses it before any work check, with
    // or without stalled-session recovery. Leaving and entering the office stops and starts that laptop under the same
    // identity, so the owner is told that instead of a refusal they cannot act on.
    if (process.env.REVERIE_WORKER_SOCKET && ctx.sessions.has(session.id))
      return reply.code(409).send({ success: false, error: `${employee.name || 'This expert'}’s laptop is running, so Restart cannot replace it in place. To recover them, use Leave office, then Enter office. That stops and starts their laptop and keeps their identity, saved conversation, memory and files.` });
    const runtime = runtimeView(session);
    if (!runtime.source) return reply.code(409).send({ success: false, error: 'Choose a plan or local model profile in runtime settings before restarting' });
    const result = await changeRuntime(req, reply, employee.sessionId, decodeRuntime({ ...runtime, ...recovery }), authorized, true);
    if (!result.success) return result;
    return {success:true,data:{employee:company?.view(ownerFor(req)).employees.find(e=>e.id===employee.id),sessionId:employee.sessionId,recovery:'normal-launch-requested'}};
  });
  app.get('/api/sessions/:id/runtime', async (req, reply) => {
    if (!authorize(req)) return reply.code(403).send({ success: false, error: 'Only the verified owner may view runtime settings' });
    const id = (req.params as { id: string }).id;
    const session = ctx.sessions.has(id) ? findSessionOrFail(ctx, id, req) : loadSession?.(id, req);
    if (!session) return reply.code(404).send({ success: false, error: 'Unknown expert runtime' });
    return { success: true, data: runtimeView(session) };
  });
  const changeRuntime = async (req: FastifyRequest, reply: import('fastify').FastifyReply, id: string,
    body: NativeRuntimeRequest, authorized: () => boolean, preserveRecipe = false) => {
    if (!authorized()) return reply.code(403).send({ success: false, error: 'Runtime action is no longer authorized' });
    const detached = !ctx.sessions.has(id);
    const session = detached ? loadSession?.(id, req) : findSessionOrFail(ctx, id, req);
    if (!session) return reply.code(404).send({ success: false, error: 'Unknown expert runtime' });
    const fail = (status: number, error: string) => reply.code(status).send({ success: false, error });
    if (session.providerDispatchHeld) return fail(409, new ProviderDispatchUnconfirmedError().message);
    if (session.terminalInputHeld) return fail(409, new TerminalInputUnconfirmedError().message);
    // A worker transport respawn replaces the server's terminal viewer. The
    // broker may reuse its still-running laptop and ignore the new launch line,
    // so a new viewer PID cannot confirm a runtime switch. Keep the selected
    // recipe intact until a supported whole-session replacement is performed.
    if (!detached && process.env.REVERIE_WORKER_SOCKET)
      return fail(409, 'An isolated laptop cannot change runtime in place. Use a supported whole-session replacement; reconnecting its terminal does not restart the running agent.');
    const workBlocked = () => {
      const state = restartEligibility(session);
      if (body.forceRestart) return body.confirmSessionId !== id || !state.recoverable;
      return state.blocked;
    };
    if (switching.has(id) || workBlocked()) return fail(409, 'Wait for current work to finish. Recovery requires a confirmed stalled session with no running tasks or recent activity.');
    if (session.remote || session.docker) return fail(400, 'Remote and nested-container runtimes cannot be changed here');
    const entry = getCli(body.mode);
    if (!entry?.enabled || entry.kind !== 'agent') return fail(400, 'Choose an enabled agent harness');
    const effort = hireEffort(body.mode);
    if (body.effort && !effort.values.includes(body.effort)) return fail(400, 'Choose an effort supported by this harness');
    const flight = switching.claimRecipe(id, detached ? 'start-detached' : 'restart-attached');
    if (!flight) return fail(409, 'An existing restart is holding this session');
    const vacancy = detached ? ctx.claimSessionVacancy(id) : undefined;
    if (detached && !vacancy) {
      flight.release();
      return fail(409, 'The original session registration changed');
    }
    const registered = vacancy ? () => vacancy.current() || vacancy.published() : ctx.captureSessionRegistration(session);
    let runtimeCurrent = session.captureRuntimeSelection();
    let rollback: (() => boolean) | undefined;
    let configDir: string | undefined;
    let intent: RuntimeRestartIntent | undefined;
    const wasPinned = session.pinned;
    const selected = () => registered() && runtimeCurrent();
    const original = () => flight.current() && selected() && authorized();
    const current = () => original() && (!intent || intent.current());
    const updateMuxMode = () => { ctx.mux?.updateSessionMode(id, session.mode); };
    const updates = publication(session, current, preserveRecipe, detached);
    const held = detached ? publication(session, current, preserveRecipe, false) : updates;
    const idle = () => !workBlocked() && !session.providerDispatchHeld && !session.terminalInputHeld && !ownerStopPending(id);
    const canLaunch = () => idle() && current();
    try {
      intent = company?.prepareRuntimeRestart?.(id, ownerFor(req), original);
      const requireIntent = () => {
        if (!current()) throw new CompanyError('This expert changed or stopped during restart', 409);
      };
      let selection: typeof session.subscriptionProfile;
      let env: Record<string, string> = {};
      let custom: CustomModelBookkeeping | undefined;
      let model = body.model;
      if (body.source.kind === 'subscription') {
        const account = await selectedSubscription(body.source.profileId, body.mode);
        selection = account.selection; env = account.env;
      } else {
        if (entry.capabilities.customModelInjection.kind === 'unsupported') return fail(400, 'This harness cannot use local models');
        const hosts = await readCustomModelHosts(getDataDir());
        const resolved = resolveLocalModelProfile(hosts, body.source.endpointId, body.model);
        const endpointId = body.source.endpointId;
        const host = hosts.find((h) => h.id === endpointId)!;
        // Config-directory injection rewrites files before restart and cannot safely roll back in place.
        if (entry.capabilities.customModelInjection.kind === 'configDir') return fail(400, 'This harness needs a separate session to change local model profiles safely');
        // The discovered window drives claude's CLAUDE_CODE_MAX_CONTEXT_TOKENS, as on quick-start.
        const contextLength = host.modelContextLengths?.[resolved.customModel.modelId];
        requireIntent();
        const applied = applyCustomModelInjection(entry, host, resolved.customModel.modelId, session.id, contextLength, session.workingDir);
        if (!applied) return fail(400, 'This harness cannot use the selected local profile');
        configDir = applied.configDir; env = applied.envOverrides;
        custom = { ...resolved.customModel, label: host.label, envKeys: applied.envKeys, configDir, launchModel: applied.launchModel };
        model = applied.launchModel;
      }
      if (!current() || workBlocked() || (detached && loadSession && !loadSession(id, req)))
        return fail(409, 'This expert changed or stopped while runtime settings were being validated');
      const sourceKey = body.source.kind === 'subscription' ? 'subscription:' + body.source.profileId : 'local:' + body.source.endpointId;
      const complete = await flight.run(current, {
        'claim-intent': async () => { await intent?.claim(); },
        'configure': () => {
          rollback = session.configureRuntime({
            mode: body.mode as SessionMode, selection, env, sourceKey, model, customModel: custom,
            effort: body.effort, effortField: effort.field, preserveRecipe,
          }, current);
          runtimeCurrent = session.captureRuntimeSelection();
        },
        'set-mux-mode': updateMuxMode,
        pin: () => { session.setPinned(true); },
        'start-detached': async () => { await session.startInteractive(current); },
        register: async () => { await ctx.addSession(session, undefined, current, vacancy); },
        'prepare-listeners': async () => { await ctx.setupSessionListeners(session); },
        'restart-attached': async () => {
          if (!await session.restartCli(current, canLaunch))
            throw new Error('The selected runtime did not start');
        },
        ...updates,
      });
      if (!complete) throw new CompanyError('This expert changed or stopped during restart', 409);
      return { success: true, data: runtimeView(session) };
    } catch (error) {
      if (flight.committed()) return fail(409, 'The runtime was saved. Refresh its status before requesting another change.');
      if (error instanceof ProviderDispatchUnconfirmedError) {
        // Keep the attempted recipe and desired intent. Never replay a launch,
        // roll its metadata back, or stop an unknown old/new provider here.
        await flight.retain(selected, current, held);
        return fail(409, error.message);
      }
      const restore = rollback;
      let confirmed = !restore;
      if (restore && selected()) {
        try {
          const originalTransport = session.captureRollbackTransport();
          let provider = session.captureRuntimePublicationCurrent();
          confirmed = await flight.rollback({
            published: vacancy?.published() ?? false, originallyStopped: intent?.originallyStopped ?? false,
            current: current(), preserveRecipe,
          }, effect => {
            // The original process can legitimately change during the selected stop or restart.
            if (effect === 'persist' || effect === 'complete') return selected();
            return idle() && originalTransport() && provider() && (effect === 'restart-original' ? current() : selected());
          }, {
            'restore-recipe': () => {
              if (!restore()) throw new CompanyError('The original runtime selection changed', 409);
              // The restored recipe changes the provider binding, never the physical client or pane.
              provider = session.captureRuntimePublicationCurrent();
              runtimeCurrent = session.captureRuntimeSelection();
            },
            'restore-pin': () => session.setPinned(wasPinned),
            'set-mux-mode': updateMuxMode,
            'stop-launch': () => session.captureStop(true, selected)(),
            'discard-launch': () => ctx.discardPartiallyBuiltSession(id, 'current'),
            'restart-original': async () => {
              if (!await session.restartCli(current, canLaunch)) throw new Error('Previous runtime did not restart');
            },
            persist: updates.persist,
          });
        } catch {
          // Only a failed original launch can admit this final save. Never submit it again.
          await flight.retain(selected, current, held);
        }
      }
      // Restoring a stopped intent for an unresolved launch could cause the
      // supervisor to stop the replacement or work that arrived during cleanup.
      if (confirmed) await intent?.rollback();
      if (!registered()) return fail(409, 'The original session registration changed');
      if (!runtimeCurrent()) return fail(409, 'The original runtime selection changed');
      if (!confirmed) return fail(409, 'Recovery is unconfirmed. Check the current runtime before another change.');
      if (configDir && session.getCustomModelForPersist()?.configDir !== configDir) removeConfigDir(id, configDir);
      if (error instanceof CompanyError) return fail(error.status, error.message);
      return preserveRecipe
        ? fail(409, 'Runtime start outcome is unconfirmed. Inspect the expert before another explicit action.')
        : fail(400, 'Runtime change failed; previous settings were restored. Check the account and harness compatibility.');
    } finally { vacancy?.release(); intent?.finish(); flight.release(); }
  };
  app.post('/api/sessions/:id/runtime', async (req, reply) => {
    if (!authorize(req)) return reply.code(403).send({success:false,error:'Only the verified owner may change runtime settings'});
    return changeRuntime(req, reply, (req.params as {id:string}).id, decodeRuntime(req.body), () => authorize(req));
  });
  // Internal closed same-recipe entry for an explicit attendance action. No HTTP identity is fabricated.
  return async (id: string, req: FastifyRequest, reply: import('fastify').FastifyReply, authorized: () => boolean) => {
    if (!authorized()) throw new CompanyError('Office permission or employee binding changed',409);
    const employee=company?.view(ownerFor(req)).employees.find(e=>e.id===id);
    if (!employee || employee.onVacation || employee.desiredRunning===false)
      throw new CompanyError('Employee is no longer in the office',409);
    const session=ctx.sessions.get(employee.sessionId) ?? loadSession?.(employee.sessionId,req);
    if (!session) throw new CompanyError('No saved runtime recipe is available for this expert',409);
    const runtime=runtimeView(session);
    if (!runtime.source) throw new CompanyError('Saved runtime source is unavailable',409);
    return changeRuntime(req,reply,employee.sessionId,decodeRuntime(runtime),authorized,true);
  };
}
