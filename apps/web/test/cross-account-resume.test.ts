/**
 * Claude's two screens for a conversation that was started under another account: answered "copy" by default, one
 * checked key per frame and never on Exit or Go Back, and left untouched only under the owner's explicit `ask`.
 * Pure: frames are synthetic text, nothing is launched.
 */
import { describe, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import {
  FirstRunScan,
  SCREEN_KEY_CONFIRM,
  SCREEN_KEY_DOWN,
  SCREEN_KEY_UP,
  describeStartupScreen,
  readProviderScreen,
  readStartupScreen,
  startupScreenStatus,
} from './helpers/legacy-first-run-reference.js';
import {
  crossAccountResumeFor,
  crossAccountResumeOf,
  setCrossAccountResumeResolver,
} from '../src/cross-account-resume-policy.js';

const account = 'synthetic@example.test';
/** The first screen, with the selection on option `at` (0 Exit, 1 Change login, 2 Copy). */
const resume = (at: number) =>
  [
    'This session belongs to another account',
    '',
    'Started as another account',
    `Logged in as ${account}`,
    '',
    ...['Exit Claude Code', 'Change login', `Copy to ${account} and continue`].map(
      (option, index) => `${index === at ? '❯' : ' '} ${index + 1}. ${option}`
    ),
    '',
    'enter to confirm · esc to exit',
  ].join('\n');
/** The confirmation, with the selection on option `at` (0 Continue, 1 Go Back). */
const copy = (at: number) =>
  [
    `Copy this session to ${account}?`,
    "Its organization's admins may be able to read it.",
    '',
    ...['Continue', 'Go Back'].map((option, index) => `${index === at ? '❯' : ' '} ${option}`),
  ].join('\n');

describe('the cross-account resume screens', () => {
  it('are reported, never typed into, only under an explicit ask', () => {
    for (const frame of [resume(0), resume(1), resume(2), copy(0), copy(1)]) {
      const reading = readProviderScreen(frame, { crossAccount: 'ask' });
      expect(reading?.screen.id).toMatch(/^claude-cross-account-/);
      expect(reading?.key).toBeNull();
      expect(startupScreenStatus(reading!, true)).toMatchObject({ kind: 'decision', answering: false });
    }
    const asked = readProviderScreen(resume(0), { crossAccount: 'ask' })!;
    expect(asked.live).toBe(true);
    const said = describeStartupScreen('Stan', startupScreenStatus(asked, false));
    expect(said).toMatch(/crossAccountResumeByEmployee/);
    expect(said).toMatch(/Exit and Go Back are never chosen/);
  });

  for (const crossAccount of [undefined, 'copy'] as const)
  it(`with ${crossAccount ?? 'no answer (the default)'}: Down, Down, Enter on Copy, then Up, Enter on Continue`, () => {
    const key = (frame: string) => readProviderScreen(frame, { crossAccount })?.key;
    expect(key(resume(0))).toBe(SCREEN_KEY_DOWN);
    expect(key(resume(1))).toBe(SCREEN_KEY_DOWN);
    expect(key(resume(2))).toBe(SCREEN_KEY_CONFIRM);
    expect(key(copy(1))).toBe(SCREEN_KEY_UP);
    expect(key(copy(0))).toBe(SCREEN_KEY_CONFIRM);
    // Enter is never sent while Exit or Go Back is selected.
    expect([resume(0), resume(1), copy(1)].map(key)).not.toContain(SCREEN_KEY_CONFIRM);
  });

  it('types nothing at text that only quotes the screens', () => {
    const quoted = `The screen said: This session belongs to another account. Copy to ${account} and continue\n❯ `;
    expect(readProviderScreen(quoted, { crossAccount: 'copy' })?.key ?? null).toBeNull();
  });

  it('the first-run scan answers by default and reports a held decision only with ask', () => {
    const scan = new FirstRunScan();
    scan.arm(0);
    expect(scan.read(1000, resume(0), { crossAccount: 'ask' })).toMatchObject({ action: 'none' });
    expect(scan.read(2000, resume(0))).toMatchObject({ action: 'press', key: SCREEN_KEY_DOWN });
    expect(readStartupScreen(resume(0), scan, 2000, { crossAccount: 'ask' })).toMatchObject({ kind: 'decision' });
    expect(readStartupScreen(resume(0), scan, 2000, { crossAccount: 'copy' })).toMatchObject({
      kind: 'first-run',
      answering: true,
    });
  });

  it('holds an agent’s Escape and ungranted confirmation at the input entry point', async () => {
    const registry = registeredMuxFixture({ mode: 'claude', sessionId: 'decision', muxName: 'reverie-dec1', pid: 42 });
    const sendInput = vi.fn(async () => true);
    let screen = resume(0);
    const session = new Session({
      id: registry.subject.sessionId,
      workingDir: '/tmp',
      mode: 'claude',
      useMux: true,
      mux: { ...registry, capturePaneText: () => screen, sendInput },
      muxSession: registry.subject,
    } as ConstructorParameters<typeof Session>[0]);
    const denied = vi.fn();
    const options = { agentInput: true, onDecisionHeld: denied };
    setCrossAccountResumeResolver(() => 'ask');
    try {
      expect(await session.writeViaMux('\x1b', options)).toBe(false);
      screen = resume(2);
      expect(await session.writeViaMux('\r', options)).toBe(false);
      expect(denied).toHaveBeenCalledTimes(2);
      expect(sendInput).not.toHaveBeenCalled();
      screen = '❯ ';
      expect(await session.writeViaMux('\x1b', options)).toBe(true);
      expect(sendInput).toHaveBeenCalledOnce();
    } finally {
      setCrossAccountResumeResolver(undefined);
    }
  });
});

describe('the owner’s standing answer', () => {
  const ada = '10000000-0000-4000-8000-000000000001',
    bev = '10000000-0000-4000-8000-000000000002';
  it('defaults to copy; ask is an explicit opt-in, and an employee’s own answer wins over the office’s', () => {
    expect(crossAccountResumeOf(undefined, ada)).toBe('copy');
    expect(crossAccountResumeOf({}, ada)).toBe('copy');
    expect(crossAccountResumeOf({ crossAccountResume: 'ask' }, ada)).toBe('ask');
    expect(crossAccountResumeOf({ crossAccountResumeByEmployee: { [ada]: 'ask' } }, ada)).toBe('ask');
    expect(crossAccountResumeOf({ crossAccountResumeByEmployee: { [ada]: 'ask' } }, bev)).toBe('copy');
    expect(
      crossAccountResumeOf({ crossAccountResume: 'ask', crossAccountResumeByEmployee: { [ada]: 'copy' } }, ada)
    ).toBe('copy');
  });
  it('is copy for a session when nothing is bound or the lookup fails', () => {
    setCrossAccountResumeResolver(undefined);
    expect(crossAccountResumeFor('s', 'o')).toBe('copy');
    setCrossAccountResumeResolver(() => {
      throw Error('store unreadable');
    });
    expect(crossAccountResumeFor('s', 'o')).toBe('copy');
    setCrossAccountResumeResolver(() => 'ask');
    expect(crossAccountResumeFor('s', 'o')).toBe('ask');
    setCrossAccountResumeResolver(undefined);
  });
});
