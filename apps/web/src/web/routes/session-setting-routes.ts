/** Console effects for the Rust session settings HTTP routes. */
import type { FastifyInstance, FastifyRequest } from 'fastify';
import { imageWatcher } from '../../image-watcher.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import type { Session } from '../../session.js';
import type { ConfigPort, EventPort, InfraPort, SessionPort } from '../ports/index.js';
import { canAccessOwned, findSessionOrFail, getAuthUser, invalidBody, persistAndBroadcastSession } from '../route-helpers.js';
import { SseEvent } from '../sse-events.js';

type Context = SessionPort & EventPort & ConfigPort & InfraPort;

type SettingWrite =
  | { setting: 'name'; name: string }
  | { setting: 'color'; color: string }
  | { setting: 'auto-clear'; enabled: boolean; threshold?: number }
  | { setting: 'auto-compact'; enabled: boolean; threshold?: number; prompt?: string }
  | { setting: 'auto-resume' | 'image-watcher' | 'flicker-filter'; enabled: boolean }
  | { setting: 'pin'; pinned: boolean };

type SettingOutcome =
  | { kind: 'applied'; value: object }
  | { kind: 'invalid-color'; value: null }
  | { kind: 'missing-pin'; value: string };

function pin(ctx: Context, req: FastifyRequest, id: string, pinned: boolean): SettingOutcome {
  const session = ctx.sessions.get(id);
  const user = getAuthUser(req);
  if (session) {
    if (!canAccessOwned(user, session.owner)) return { kind: 'missing-pin', value: id };
    session.setPinned(pinned);
    persistAndBroadcastSession(ctx, session);
    const value = { pinned: session.pinned, pinnedAt: session.pinnedAt ?? undefined };
    ctx.broadcast(SseEvent.SessionPinned, { id, ...value });
    return { kind: 'applied', value };
  }
  // Stopped pinned sessions retain a saved row and must still be unpinnable.
  const value = ctx.store.setSavedSessionPin(id, pinned, (owner) => canAccessOwned(user, owner));
  if (!value) return { kind: 'missing-pin', value: id };
  ctx.broadcast(SseEvent.SessionPinned, { id, ...value });
  return { kind: 'applied', value };
}

async function apply(
  ctx: Context,
  req: FastifyRequest,
  id: string,
  write: SettingWrite,
  syncClaudeTitle: (session: Session) => Promise<void>
): Promise<SettingOutcome> {
  if (write.setting === 'pin') return pin(ctx, req, id, write.pinned);
  const session = findSessionOrFail(ctx, id, req);
  switch (write.setting) {
    case 'name':
      // Saving the same name on blur preserves automatic naming and the transcript.
      if (session.renameIfChanged(write.name)) {
        ctx.mux.updateSessionName(id, session.name);
        persistAndBroadcastSession(ctx, session);
        await syncClaudeTitle(session);
      }
      return { kind: 'applied', value: { name: session.name } };
    case 'color':
      if (!session.setColor(write.color)) return { kind: 'invalid-color', value: null };
      persistAndBroadcastSession(ctx, session);
      return { kind: 'applied', value: { color: session.color } };
    case 'auto-clear':
      session.setAutoClear(write.enabled, write.threshold);
      persistAndBroadcastSession(ctx, session);
      return { kind: 'applied', value: { enabled: session.autoClearEnabled, threshold: session.autoClearThreshold } };
    case 'auto-compact':
      session.setAutoCompact(write.enabled, write.threshold, write.prompt);
      persistAndBroadcastSession(ctx, session);
      return {
        kind: 'applied',
        value: {
          enabled: session.autoCompactEnabled,
          threshold: session.autoCompactThreshold,
          prompt: session.autoCompactPrompt,
        },
      };
    case 'auto-resume':
      session.setAutoResume(write.enabled);
      persistAndBroadcastSession(ctx, session);
      return { kind: 'applied', value: { enabled: session.autoResumeEnabled, resumeAt: session.autoResumeAt ?? undefined } };
    case 'image-watcher':
      if (write.enabled) imageWatcher.watchSession(session.id, session.workingDir);
      else imageWatcher.unwatchSession(session.id);
      session.imageWatcherEnabled = write.enabled;
      ctx.persistSessionState(session);
      return { kind: 'applied', value: { imageWatcherEnabled: write.enabled } };
    case 'flicker-filter':
      session.flickerFilterEnabled = write.enabled;
      persistAndBroadcastSession(ctx, session);
      return { kind: 'applied', value: { flickerFilterEnabled: write.enabled } };
  }
}

export function registerSessionSettingRoutes(
  app: FastifyInstance,
  ctx: Context,
  syncClaudeTitle: (session: Session) => Promise<void>,
  paired: boolean
): void {
  const office = nativeOffice();
  const { routes, selection, project } = office.officeSessionSettingsHttp();
  for (const { setting, method, path } of routes) {
    app.route({
      method,
      url: path,
      handler: async (req, reply) => {
        const { id } = req.params as { id: string };
        const decoded = office.officeDecodeSessionSetting(setting, JSON.stringify(req.body) ?? 'null');
        if (decoded == null) invalidBody('Invalid request body');
        const outcome = await apply(ctx, req, id, JSON.parse(decoded) as SettingWrite, syncClaudeTitle);
        const payload = JSON.stringify(outcome.value);
        if (paired && req.headers[selection] === project) {
          return reply.type('application/json; charset=utf-8').header(selection, outcome.kind).send(Buffer.from(payload));
        }
        return JSON.parse(office.officeSessionSettingReply(setting, outcome.kind, payload)) as unknown;
      },
    });
  }
}
