import { getCli } from './config/cli-registry/registry.js';
import type { WorkspaceHookPhase, WorkspaceHookPolicy } from './config/cli-registry/types.js';
import {
  applyWorkspaceHooks,
  refreshStaleReverieHooks,
  writeHooksConfig,
  type SettingsWriteOutcome,
} from './hooks-config.js';
import { nativeOffice, type NativeWorkspaceHookPreparation } from './owner-auth/native-module.js';

const FILESYSTEM_FAILURE_CODES = new Set([
  'EACCES',
  'EPERM',
  'ENOSPC',
  'EROFS',
  'EIO',
  'ENOTDIR',
  'EISDIR',
  'ENOENT',
  'ELOOP',
  'EMFILE',
  'ENFILE',
  'ENAMETOOLONG',
  'ETIMEDOUT',
]);

export class WorkspaceHookPreparationError extends Error {
  constructor(
    readonly workspace: string,
    readonly outcome: Extract<SettingsWriteOutcome, { state: 'refused' | 'unconfirmed' }>
  ) {
    const code = outcome.state === 'unconfirmed' ? (outcome.cause as { code?: unknown } | undefined)?.code : undefined;
    // Expose a bounded filesystem diagnosis, never arbitrary exception text.
    const diagnostic = typeof code === 'string' && FILESYSTEM_FAILURE_CODES.has(code) ? ` (${code})` : '';
    super(
      `Workspace hook preparation ${outcome.state}: ${outcome.reason}${diagnostic}. Inspect and repair the case's .claude paths before retrying.`,
      { cause: outcome.state === 'unconfirmed' ? outcome.cause : undefined }
    );
    this.name = 'WorkspaceHookPreparationError';
  }
}

export function workspaceHookPolicy(mode: string, phase: WorkspaceHookPhase): WorkspaceHookPolicy {
  return getCli(mode)?.capabilities.workspaceHooks?.[phase] ?? 'none';
}

export type WorkspaceHookConfiguration = 'prepared' | 'opted-out' | 'unknown';

export type WorkspaceHookPreparation = NativeWorkspaceHookPreparation;

export function consumeWorkspaceHookPreparation(
  preparation: WorkspaceHookPreparation | null | undefined,
  workspace: string
): WorkspaceHookConfiguration {
  return preparation && preparation instanceof nativeOffice().OfficeWorkspaceHookPreparation
    ? preparation.consume(workspace) : 'unknown';
}

function withoutPublication(workspace: string, optedOut: boolean): WorkspaceHookPreparation {
  return Object.freeze(nativeOffice().OfficeWorkspaceHookPreparation.withoutPublication(workspace, optedOut));
}

/** The caller supplies only an authorized local workspace and its creation phase. */
export async function prepareWorkspaceHooks(
  workspace: string,
  policy: WorkspaceHookPolicy,
  options: { scaffold: boolean; enabled?: () => Promise<boolean> }
): Promise<WorkspaceHookPreparation> {
  let outcome: SettingsWriteOutcome;
  switch (policy) {
    case 'none':
      return withoutPublication(workspace, true);
    case 'refresh-only':
      try {
        outcome = await refreshStaleReverieHooks(workspace);
      } catch {
        return withoutPublication(workspace, false);
      }
      break;
    case 'install':
      try {
        outcome = options.scaffold
          ? await writeHooksConfig(workspace)
          : await applyWorkspaceHooks(workspace, await options.enabled?.());
      } catch (cause) {
        throw new WorkspaceHookPreparationError(workspace, {
          state: 'unconfirmed', reason: 'the required hooks configuration did not complete', cause,
        });
      }
      if (outcome.state === 'refused' || outcome.state === 'unconfirmed')
        throw new WorkspaceHookPreparationError(workspace, outcome);
      break;
    default: {
      const unexpected: never = policy;
      void unexpected;
      throw new Error('Unsupported workspace hook policy');
    }
  }
  if ('preparation' in outcome && outcome.preparation) return Object.freeze(outcome.preparation);
  if (policy === 'install' && outcome.state === 'completed')
    throw new WorkspaceHookPreparationError(workspace, {
      state: 'unconfirmed', reason: 'the native settings publication receipt is missing', cause: undefined,
    });
  return withoutPublication(workspace, outcome.state === 'opted-out');
}
