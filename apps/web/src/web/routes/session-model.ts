import type { FastifyRequest } from 'fastify';
import { getCli } from '../../config/cli-registry/registry.js';
import { getDataDir } from '../../config/instance.js';
import { readCustomModelHosts } from '../../custom-model-hosts.js';
import { prepareCustomModelInjection } from '../../custom-model-injection-apply.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { observeModels, useOf, type SessionModelTarget } from '../../rust-front/session-models.js';
import { sessionCaller } from '../../rust-front/session-reads.js';
import type { Session } from '../../session.js';
import { ApiErrorCode, createErrorResponse } from '../../types.js';
import { getAuthUser } from '../route-helpers.js';
import { getLlamaSwapStatus, triggerLlamaSwapLoad } from './custom-model-routes.js';

type Sessions = ReadonlyMap<string, Session>;

const response = (body: unknown) => ({ kind: 'response', body } as const);
const changed = { kind: 'changed' } as const;

/** Both launch routes supply the same endpoint observations. Only the native
 * review can request confirmation or issue a single-use load. */
export async function prepareSessionModel(
  req: FastifyRequest, sessions: Sessions, mode: string, target: SessionModelTarget,
  current: () => boolean, sessionId: string, busy?: () => boolean,
) {
  const caller = () => sessionCaller(getAuthUser(req));
  const original = caller();
  const entry = getCli(mode);
  if (!entry) return response(createErrorResponse(ApiErrorCode.INVALID_INPUT, `No CLI registry entry for mode ${mode}`));
  const unsupported = () => response(createErrorResponse(
    ApiErrorCode.OPERATION_FAILED, `${mode} has no known custom-model mechanism`,
  ));
  const injection = entry.capabilities.customModelInjection;
  if (injection.kind === 'unsupported') return unsupported();

  const hosts = await readCustomModelHosts(getDataDir());
  if (!current()) return changed;
  const endpoint = hosts.find(host => host.id === target.endpointId);
  if (!endpoint) return response(createErrorResponse(ApiErrorCode.NOT_FOUND, 'Model endpoint not found'));
  const contextLength = endpoint.modelContextLengths?.[target.modelId];
  const check = nativeOffice().officeCheckSessionModel(
    original, target, sessionId,
    injection.kind === 'env' && injection.contextLengthVar && typeof contextLength === 'number' ? contextLength : undefined,
  );
  if (check.kind === 'warn') return response({
    requiresContextWarning: true, modelId: target.modelId, contextLength, minSafeContextTokens: check.minimum,
  });

  const status = await getLlamaSwapStatus(endpoint);
  if (!current()) return changed;
  if (busy?.()) return response(createErrorResponse(ApiErrorCode.SESSION_BUSY, 'Session is busy'));
  const { rows, sources } = status.isLlamaSwap ? observeModels(sessions.values()) : { rows: [], sources: [] };
  const review = check.probe.review(caller(), rows, status.isLlamaSwap ? status.running : undefined);
  if (review.kind === 'changed' || !current()) return changed;
  if (review.kind === 'confirm') {
    const affectedSessions = review.visible.map(index => ({ id: rows[index]!.id, name: sources[index]!.name }));
    return response({ requiresConfirmation: true, currentlyLoadedModel: review.displaced, affectedSessions });
  }

  const plan = prepareCustomModelInjection(entry, endpoint, target.modelId, contextLength);
  if (plan.kind === 'unsupported') return unsupported();
  if (plan.kind === 'invalid-model') return response(createErrorResponse(
    ApiErrorCode.INVALID_INPUT,
    `Model id ${JSON.stringify(target.modelId)} cannot be passed to ${mode} on its command line`,
  ));
  return {
    kind: 'ready' as const,
    apply(directory: string) {
      const { envOverrides, ...settings } = plan.apply(sessionId, directory);
      return {
        model: { endpointId: endpoint.id, modelId: target.modelId, label: endpoint.label, ...settings },
        envOverrides,
      };
    },
    warm(session: Session, admitted: () => boolean): boolean {
      if (!review.load || !admitted()) return false;
      const selected = useOf(session);
      if (!selected) return false;
      const peers = observeModels(sessions.values()).rows;
      const model = review.load.claim(caller(), selected, peers);
      if (model == null || sessions.get(session.id) !== session || !admitted()) return false;
      triggerLlamaSwapLoad(endpoint, model);
      return true;
    },
  };
}
