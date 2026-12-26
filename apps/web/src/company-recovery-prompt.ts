/** Deliver one crash-recovery instruction only after the agent composer is ready. */
import { getCli } from './config/cli-registry/registry.js';
import { nativeOffice, type NativeRecoveryComposer } from './owner-auth/native-module.js';

export interface RecoveryPromptSession {
  readonly mode: string;
  readonly pid: number | null;
  readonly paneDialog: string | null;
  readonly isWorking: boolean;
  readonly terminalBuffer: string;
  writeViaMux(
    text: string,
    options: {
      opencodeGuard: boolean;
      admitted?: () => boolean;
      requireEmptyComposer?: boolean;
      fromUser?: boolean;
      onOutcome(outcome: 'submitted' | 'stranded' | 'unverified'): void;
    }
  ): Promise<boolean>;
}

function observeComposer(session: RecoveryPromptSession): NativeRecoveryComposer {
  return { contents: session.terminalBuffer, working: session.isWorking, dialogOpen: !!session.paneDialog };
}

export function recoveryComposerReady(session: RecoveryPromptSession, mark: string): boolean {
  return nativeOffice().officeRecoveryComposerReady(observeComposer(session), mark);
}

const wait = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

export async function deliverRecoveryPrompt(
  session: RecoveryPromptSession,
  text: string,
  allowed: () => boolean,
  sleep: (ms: number) => Promise<void> = wait
): Promise<void> {
  const mark = getCli(session.mode)?.capabilities.composerReadyMark;
  if (!mark) throw new Error('This agent has no safe composer readiness marker');
  await deliver(session, text, allowed, sleep, {}, mark);
}

/** Submit once, allowing the CLI's guarded Enter retries to finish. */
export async function submitRecoveryPrompt(
  session: RecoveryPromptSession, text: string, allowed: () => boolean,
  sleep: (ms: number) => Promise<void> = wait,
  options: { fromUser?: boolean } = {}
): Promise<void> {
  await deliver(session, text, allowed, sleep, options);
}

function deliver(
  session: RecoveryPromptSession, text: string, allowed: () => boolean,
  sleep: (ms: number) => Promise<void>, options: { fromUser?: boolean }, mark?: string
): Promise<void> {
  let outcome: 'submitted' | 'stranded' | 'unverified' | undefined;
  const current = () => allowed() && session.pid !== null;
  return nativeOffice().officeDeliverRecoveryPrompt(text, mark, async (effect) => {
    switch (effect.action) {
      case 'observe-composer':
        return current() ? { kind: 'composer', composer: observeComposer(session) } : { kind: 'unavailable' };
      case 'submit': {
        if (!current()) return { kind: 'unavailable' };
        const sent = await session.writeViaMux(effect.text, {
          ...options, opencodeGuard: true, admitted: allowed, requireEmptyComposer: true,
          onOutcome: (value) => { outcome = value; },
        });
        return { kind: sent ? 'accepted' : 'refused' };
      }
      case 'observe-submission':
        if (outcome !== undefined) return { kind: outcome === 'submitted' ? 'submitted' : 'unconfirmed' };
        return { kind: !effect.checkAdmission || allowed() ? 'pending' : 'unavailable' };
      case 'sleep':
        await sleep(effect.delayMs);
        return { kind: 'elapsed' };
    }
  });
}
