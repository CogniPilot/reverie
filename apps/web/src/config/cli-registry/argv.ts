/** Build a shell command from the validated registry and current launch inputs. */
import type { CliEntry, CliLaunch, EngineValue } from './types.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { matchesPattern } from './patterns.js';
import { renderClaudeLaunch } from '../../utils/claude-launch.js';

/** Resolved parameter values, keyed by the name declared in `CliLaunch.params`. */
export type ParamValues = Record<string, string | boolean | undefined>;

/** Values the caller supplies for the reserved engine params. */
export type EngineValues = Partial<Record<EngineValue, string>> & {
  /** Internal ordered conversation candidates; not a registry template or API field. */
  claudeResumeCandidates?: readonly string[];
  /** A verified fresh launch keeps the Office session and gives Claude this separate ID. */
  freshClaudeConversation?: string;
};

export function renderLaunch(
  launch: CliLaunch,
  params: ParamValues,
  engineValues: EngineValues,
  gatesPassed: ReadonlySet<string> = new Set()
): string {
  const { claudeResumeCandidates, freshClaudeConversation, ...engine } = engineValues;
  if (launch.resumeSelection === 'claude-transcript' && freshClaudeConversation === undefined) {
    if (!engineValues.sessionId) throw new Error('Claude transcript launch requires its session identity');
    const resume = launch.variants.find((variant) => variant.id === 'resume');
    const fresh = launch.variants.find((variant) => variant.id === 'new');
    if (!resume || !fresh) throw new Error('Claude transcript launch variants unavailable');
    const plain = { ...launch, resumeSelection: undefined };
    const ids = [...(claudeResumeCandidates ?? []), params.resumeId, engineValues.sessionId];
    const pattern = launch.params.resumeId;
    const candidates = ids.filter((id): id is string => typeof id === 'string' &&
      pattern?.type === 'token' && matchesPattern(pattern.pattern, id));
    return renderClaudeLaunch(candidates.map((id) => ({
      id,
      command: renderLaunch({ ...plain, variants: [resume] }, { ...params, resumeId: id }, engineValues, gatesPassed),
    })), renderLaunch({ ...plain, variants: [fresh] }, params, engineValues, gatesPassed));
  }
  return nativeOffice().officeCliLaunchArguments(
    JSON.stringify(launch), JSON.stringify(params), JSON.stringify(engine), [...gatesPassed], freshClaudeConversation
  );
}

/** Convenience: render an entry's launch command straight from a `CliEntry`. */
export function renderCliCommand(
  entry: CliEntry,
  params: ParamValues,
  engineValues: EngineValues,
  gatesPassed?: ReadonlySet<string>
): string {
  return renderLaunch(entry.launch, params, engineValues, gatesPassed);
}
