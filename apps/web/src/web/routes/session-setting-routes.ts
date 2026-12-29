/** Console effects for the Rust session settings HTTP routes. */
import { basename, join } from 'node:path';
import type { FastifyInstance, FastifyRequest } from 'fastify';
import { imageWatcher } from '../../image-watcher.js';
import { nativeOffice, type NativeSessionTitle } from '../../owner-auth/native-module.js';
import type { Session } from '../../session.js';
import type { ConfigPort, EventPort, InfraPort, SessionPort } from '../ports/index.js';
import { getAuthUser, invalidBody, persistAndBroadcastSession, sessionNotFoundError } from '../route-helpers.js';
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

// A local Claude conversation can also display the chosen tab name in /resume.
// The tab is already saved. Transcript discovery and the append are best effort.
async function syncClaudeTitle(ctx: Context, session: Session, title: NativeSessionTitle): Promise<void> {
  try {
    if (!title.current()) return;
    const hookPath = ctx.getTranscriptPath(session.id);
    const transcript = hookPath
      ? { sessionId: basename(hookPath, '.jsonl'), path: hookPath }
      : await nativeOffice().officeFindClaudeTranscript(
          join(process.env.HOME || '/tmp', '.claude', 'projects'), session.claudeSessionId || session.id, session.id,
        );
    if (transcript && ctx.getTranscriptPath(session.id) === hookPath) {
      await title.append(transcript.path, transcript.sessionId);
    }
  } catch (err) {
    console.warn(`[Session] Could not carry rename into the Claude transcript for ${session.id}:`, err);
  }
}

async function apply(ctx: Context, req: FastifyRequest, id: string, write: SettingWrite): Promise<SettingOutcome> {
  const target = ctx.selectSessionSetting(id, getAuthUser(req), write.setting);
  if (target.kind !== 'live' || !target.edit.current()) {
    if (write.setting !== 'pin') throw sessionNotFoundError(id);
    const value = target.kind === 'stopped' && ctx.store.setSavedSessionPin(id, write.pinned, target.allowed);
    if (!value) return { kind: 'missing-pin', value: id };
    ctx.broadcast(SseEvent.SessionPinned, { id, ...value });
    return { kind: 'applied', value };
  }
  const { session, edit } = target;
  const current = () => edit.current();
  // Capture the accepted value before calling out to persistence or listeners.
  const publish = (value: object): SettingOutcome => {
    persistAndBroadcastSession(ctx, session, current);
    return { kind: 'applied', value };
  };
  switch (write.setting) {
    case 'pin': {
      session.setPinned(write.pinned);
      const value = { pinned: session.pinned, pinnedAt: session.pinnedAt ?? undefined };
      const result = publish(value);
      if (current() && session.pinned === value.pinned && (session.pinnedAt ?? undefined) === value.pinnedAt) {
        ctx.broadcast(SseEvent.SessionPinned, { id, ...value });
      }
      return result;
    }
    case 'name': {
      // Saving the same name on blur preserves automatic naming and the transcript.
      const changed = session.renameIfChanged(write.name);
      const name = session.name;
      if (changed && current()) {
        const title = session.takeClaudeTitle(edit);
        ctx.mux.updateSessionName(id, name);
        const stillNamed = () => current() && session.name === name;
        persistAndBroadcastSession(ctx, session, stillNamed);
        if (title && stillNamed()) await syncClaudeTitle(ctx, session, title);
      }
      return { kind: 'applied', value: { name } };
    }
    case 'color':
      if (!session.setColor(write.color)) return { kind: 'invalid-color', value: null };
      return publish({ color: session.color });
    case 'auto-clear':
      session.setAutoClear(write.enabled, write.threshold);
      return publish({ enabled: session.autoClearEnabled, threshold: session.autoClearThreshold });
    case 'auto-compact':
      session.setAutoCompact(write.enabled, write.threshold, write.prompt);
      return publish({
        enabled: session.autoCompactEnabled,
        threshold: session.autoCompactThreshold,
        prompt: session.autoCompactPrompt,
      });
    case 'auto-resume':
      session.setAutoResume(write.enabled);
      return publish({ enabled: session.autoResumeEnabled, resumeAt: session.autoResumeAt ?? undefined });
    case 'image-watcher':
      if (write.enabled) imageWatcher.watchSession(session.id, session.workingDir);
      else imageWatcher.unwatchSession(session.id);
      if (current()) {
        session.imageWatcherEnabled = write.enabled;
        ctx.persistSessionState(session);
      }
      return { kind: 'applied', value: { imageWatcherEnabled: write.enabled } };
    case 'flicker-filter':
      session.flickerFilterEnabled = write.enabled;
      return publish({ flickerFilterEnabled: write.enabled });
  }
}

export function registerSessionSettingRoutes(
  app: FastifyInstance,
  ctx: Context,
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
        const outcome = await apply(ctx, req, id, JSON.parse(decoded) as SettingWrite);
        const payload = JSON.stringify(outcome.value);
        if (paired && req.headers[selection] === project) {
          return reply.type('application/json; charset=utf-8').header(selection, outcome.kind).send(Buffer.from(payload));
        }
        return JSON.parse(office.officeSessionSettingReply(setting, outcome.kind, payload)) as unknown;
      },
    });
  }
}
