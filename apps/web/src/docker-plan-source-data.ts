/** Data projection for the shared Rust Office and worker context codec. */
import { z } from 'zod';
import { nativeOffice } from './owner-auth/native-module.js';

type ContextRole = 'claude-projects' | 'claude-instructions' | 'codex-sessions' | 'codex-history' | 'codex-instructions';

export interface DockerPlanSourceContext {
  source:
    | { kind: 'none' }
    | { kind: 'home'; relative: string[]; dev: string; ino: string }
    | { kind: 'intake'; dev: string; ino: string };
  roles: ContextRole[];
  conversation: { nativeId: string; relative: string[]; sha256: string } | null;
}

function read(value: unknown, provider?: 'anthropic' | 'openai'): DockerPlanSourceContext {
  const wire = nativeOffice().officePlanSourceContext(JSON.stringify(value) ?? '', provider);
  return JSON.parse(wire) as DockerPlanSourceContext;
}

export const DockerPlanSourceContext = z.unknown().transform((value, context) => {
  try {
    return read(value);
  } catch {
    context.addIssue({ code: 'custom', message: 'Closed provider context required' });
    return z.NEVER;
  }
});

export function dockerPlanContextForProvider(
  value: unknown,
  provider: 'anthropic' | 'openai'
): DockerPlanSourceContext {
  return read(value, provider);
}
