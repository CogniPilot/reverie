/**
 * A fake terminal owner for the manager's tmux effects (`src/rust-front/tmux-effects.ts`), injected through
 * `new TmuxManager(fakeTerminalOwner({ effects: transport }))`. It records every effect and answers each one as tmux would for a session that
 * exists and runs, unless the test answers it first. Like the lane, it receives a request before the caller yields.
 */
import type { NativeTerminalCommand } from '../../src/owner-auth/native-module.js';
import type { Effect, EffectTransport } from '../../src/rust-front/tmux-effects.js';

/** The pane pid the fake reports when a test says nothing else. */
export const FAKE_PANE_PID = 99999;

/** What an answer may be: an outcome as the owner writes it, a promise of one, or undefined for the default. */
export type FakeAnswer = (effect: Effect) => unknown;

export interface FakeTmuxEffects {
  transport: EffectTransport;
  /** Every effect, in the order the manager asked for them. */
  seen: Effect[];
}

/** The keys of an input effect as the console names them. */
export function terminalCommand(effect: Effect): NativeTerminalCommand | undefined {
  if (typeof effect !== 'object' || !('input' in effect)) return undefined;
  const keys = effect.input.keys;
  if (keys === 'enter' || keys === 'escape') return { kind: keys };
  const text = (value: unknown): string => {
    if (typeof value !== 'string') throw new Error('The fake owner holds no texts');
    return value;
  };
  if ('literal' in keys) return { kind: 'literal', text: text(keys.literal.text) };
  if ('stage' in keys) return { kind: 'stage', text: text(keys.stage.text), buffer: keys.stage.buffer };
  if ('paste' in keys) return { kind: 'paste', buffer: keys.paste.buffer };
  return { kind: 'discard', buffer: keys.discard.buffer };
}

function fallback(effect: Effect): unknown {
  if (effect === 'serverPid') return { pid: null };
  if (effect === 'liveness') return { text: null };
  if (typeof effect === 'string') return { done: true };
  if ('paneDead' in effect || 'exists' in effect) return { done: false };
  if ('input' in effect || 'launch' in effect) return { effected: 'applied' };
  if ('capture' in effect) return { text: null };
  if ('replay' in effect) return { frame: { geometry: null, text: { part: '', rest: null } } };
  if ('providerHooks' in effect) return { hooks: null };
  if ('end' in effect) return { ended: 'ended' };
  if ('tree' in effect || 'survivors' in effect) return { processes: [] };
  return { done: true };
}

export function fakeTmuxEffects(answer: FakeAnswer = () => undefined): FakeTmuxEffects {
  const seen: Effect[] = [];
  const boxedPids = new Map<string, number>();
  let nextBoxedPid = 100_000;
  const reply = (effect: Effect): unknown => {
    seen.push(effect);
    const answered = answer(effect);
    if (answered !== undefined) return answered;
    if (typeof effect === 'object') {
      if ('startupPane' in effect) {
        const { name } = effect.startupPane;
        const exists = answer({ exists: { name } }) as { done?: boolean } | undefined;
        const dead = answer({ paneDead: { name } }) as { done?: boolean } | undefined;
        return { startupPane: exists?.done ? dead?.done ? 'dead' : 'live' : 'missing' };
      }
      if ('launch' in effect && effect.launch.boxed) boxedPids.set(effect.launch.name, ++nextBoxedPid);
      if ('panePid' in effect) return { pid: boxedPids.get(effect.panePid.name) ?? FAKE_PANE_PID };
    }
    return fallback(effect);
  };
  return {
    seen,
    transport: {
      run: (effect) => {
        try {
          return Promise.resolve(reply(effect));
        } catch (error) {
          return Promise.reject(error as Error);
        }
      },
      runSync: (effect) => {
        const answered = reply(effect);
        if (answered instanceof Promise) throw new Error('A synchronous effect was answered later');
        return answered;
      },
      maxPart: Infinity,
    },
  };
}

/** How a test answered terminal input before the effects moved: one keystroke command and what it came to. */
export type InputHandler = (
  socket: string,
  target: string,
  pid: number,
  command: NativeTerminalCommand
) => { outcome(): Promise<string> };

export interface FakeTerminalInput extends FakeTmuxEffects {
  /** Answer every input effect with `handler` from now on. */
  mockImplementation(handler: InputHandler): FakeTerminalInput;
  mockRestore(): void;
}

/** A fake owner whose input effects a test answers one keystroke command at a time. */
export function fakeTerminalInput(answer: FakeAnswer = () => undefined): FakeTerminalInput {
  let handler: InputHandler | undefined;
  const fake = fakeTmuxEffects((effect) => {
    const command = terminalCommand(effect);
    if (!command || !handler || typeof effect !== 'object' || !('input' in effect)) return answer(effect);
    const sent = handler('', effect.input.name, effect.input.pid, command);
    return sent.outcome().then((effected) => ({ effected }));
  });
  const input: FakeTerminalInput = {
    ...fake,
    mockImplementation(next) {
      handler = next;
      return input;
    },
    mockRestore() {
      handler = undefined;
    },
  };
  return input;
}
