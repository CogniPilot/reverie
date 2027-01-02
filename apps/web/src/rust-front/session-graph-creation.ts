/** Encode accepted constructor values without making another mutable session graph. */
import type { NativeSessionCreation } from '../owner-auth/native-module.js';
import { units } from './document-transfer.js';
import { scalar } from './wire-number.js';

const optional = (value: string | undefined): number[] | null => value === undefined ? null : units(value);
export function graphCreation(config: NativeSessionCreation): Record<string, unknown> {
  const { identity, runtime, placement, tab, conversation, launch } = config;
  return {
    launch: launch && {
      subscription: launch.subscription, contentKey: optional(launch.contentKey), configContentEnv: launch.configContentEnv,
      model: optional(launch.model), claudeMode: optional(launch.claudeMode), allowedTools: optional(launch.allowedTools),
      providers: launch.providers.map(({ field, json }) => ({ field: units(field), json })),
      overrides: launch.overrides.map(({ key, value }) => ({ key: units(key), value: optional(value) })),
      effort: optional(launch.effort), advisorModel: optional(launch.advisorModel),
    },
    identity: {
      id: units(identity.id), workingDir: optional(identity.workingDir), remote: identity.remote,
      dockerHooks: identity.dockerHooks ?? null, workerAttachOnly: identity.workerAttachOnly,
      historyLimit: scalar(identity.historyLimit), createdAt: scalar(identity.createdAt),
      parentSessionId: optional(identity.parentSessionId), owner: optional(identity.owner),
    },
    runtime: {
      mode: units(runtime.mode), acceptsPrompts: runtime.acceptsPrompts, resumeId: optional(runtime.resumeId),
      priority: runtime.priority === undefined ? null : { enabled: runtime.priority.enabled, niceValue: scalar(runtime.priority.niceValue) },
    },
    placement: {
      useMux: placement.useMux, docker: placement.docker, remote: placement.remote,
      workerSocket: optional(placement.workerSocket), resourceLaunch: placement.resourceLaunch,
      remoteViewer: placement.remoteViewer, discovered: placement.discovered, dockerContinuation: placement.dockerContinuation,
      restoredHold: placement.restoredHold, restoredUnconfirmedInput: placement.restoredUnconfirmedInput === true,
    },
    tab: { name: units(tab.name), source: optional(tab.source) },
    conversation: {
      ompResume: optional(conversation.ompResume), codexResume: optional(conversation.codexResume), configuredResume: optional(conversation.configuredResume),
      chain: conversation.chain.map(units), pending: conversation.pending,
      threads: (conversation.threads ?? []).map((row) => {
        if (typeof row.thread === 'string') return { kind: 'id', key: units(row.key), thread: units(row.thread) };
        if (typeof row.legacyJson === 'string') return { kind: 'legacyJson', key: units(row.key), json: units(row.legacyJson) };
        throw new Error('Invalid runtime thread');
      }),
    },
  };
}
