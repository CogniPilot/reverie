/**
 * The manager's tmux effects as Rust carries them out: what crosses for each, how a long text crosses in parts, and
 * what a failed lane comes to. The last test carries real effects out on a private tmux socket through the native module.
 */
import { execFileSync } from 'node:child_process';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { TerminalLaneFault } from '../../src/rust-front/terminal-lane-fault.js';
import { terminalReads } from '../../src/rust-front/terminal-reads.js';
import { TmuxEffects, type Effect, type EffectTransport } from '../../src/rust-front/tmux-effects.js';
import { LaneRegistry } from '../../src/rust-front/mux-registry.js';
import { expectMouseModeForLayout, frontTmuxEffects, type FrontTmuxEffects } from '../helpers/front-tmux-effects.js';

/** An owner that holds texts as the Rust one does, answering `answers` in order for everything else. */
function fakeOwner(answers: unknown[], maxPart = 8) {
  const seen: Effect[] = [];
  const held = new Map<number, string>();
  let next = 1;
  const answer = (effect: Effect): unknown => {
    seen.push(effect);
    if (typeof effect === 'object' && 'hold' in effect) {
      const id = effect.hold.to ?? next++;
      held.set(id, (held.get(id) ?? '') + effect.hold.part);
      return { held: id };
    }
    if (typeof effect === 'object' && 'take' in effect) {
      const text = held.get(effect.take.held);
      held.delete(effect.take.held);
      return { text: text === undefined ? null : { part: text, rest: null } };
    }
    const reply = answers.shift();
    if (reply instanceof Error) throw reply;
    return reply;
  };
  const transport: EffectTransport = {
    // Like the lane, the request leaves before the caller yields.
    run: (effect) => {
      try {
        return Promise.resolve(answer(effect));
      } catch (error) {
        return Promise.reject(error as Error);
      }
    },
    runSync: answer,
    maxPart,
  };
  return { transport, seen, held, hold: (text: string) => (held.set(next, text), next++) };
}

describe('tmux effects', () => {
  it('sends a short text whole and a long one in parts it then names', async () => {
    const owner = fakeOwner([{ done: true }, { done: true }]);
    const effects = new TmuxEffects(owner.transport);
    expect(effects.setEnvironment('reverie-0a', 'KEY', 'short')).toBe(true);
    expect(effects.setEnvironment('reverie-0a', 'KEY', 'ä'.repeat(9))).toBe(true);
    expect(owner.seen[0]).toEqual({ setEnvironment: { name: 'reverie-0a', key: 'KEY', value: 'short' } });
    // Two bytes a character: no part cuts one, and each fits eight bytes.
    const parts = owner.seen.slice(1, -1) as Array<{ hold: { part: string; to: number | null } }>;
    expect(parts.map(({ hold }) => hold.part)).toEqual(['ää'.repeat(2), 'ää'.repeat(2), 'ä']);
    expect(parts.map(({ hold }) => hold.to)).toEqual([null, 1, 1]);
    expect(owner.seen.at(-1)).toEqual({ setEnvironment: { name: 'reverie-0a', key: 'KEY', value: { held: 1 } } });
    expect(owner.held.get(1)).toBe('ä'.repeat(9));
  });

  it('removes a variable with no value', () => {
    const owner = fakeOwner([{ done: true }]);
    new TmuxEffects(owner.transport).setEnvironment('reverie-0a', 'KEY', undefined);
    expect(owner.seen).toEqual([{ setEnvironment: { name: 'reverie-0a', key: 'KEY', value: null } }]);
  });

  it('reads a long answer to its end', async () => {
    const owner = fakeOwner([]);
    const rest = owner.hold(' and the rest');
    owner.transport.runSync = ((run) => (effect: Effect) =>
      typeof effect === 'object' && 'capture' in effect ? { text: { part: 'first', rest } } : run(effect))(
      owner.transport.runSync
    );
    expect(new TmuxEffects(owner.transport).capture('reverie-0a', undefined, false)).toBe('first and the rest');
    expect(owner.seen.at(-1)).toEqual({ take: { held: rest } });
  });

  it('carries each key as the contract names it', async () => {
    const owner = fakeOwner(Array.from({ length: 6 }, () => ({ effected: 'applied' })));
    const effects = new TmuxEffects(owner.transport);
    await effects.input('reverie-0a', 42, { kind: 'literal', text: 'hi' });
    await effects.input('reverie-0a', 42, { kind: 'enter' });
    await effects.input('reverie-0a', 42, { kind: 'escape' });
    await effects.input('reverie-0a', 42, { kind: 'stage', text: 'x', buffer: 'b' });
    await effects.input('reverie-0a', 42, { kind: 'paste', buffer: 'b' });
    await effects.input('reverie-0a', 42, { kind: 'discard', buffer: 'b' });
    expect(owner.seen.map((effect) => (effect as { input: { keys: unknown } }).input.keys)).toEqual([
      { literal: { text: 'hi' } },
      'enter',
      'escape',
      { stage: { text: 'x', buffer: 'b' } },
      { paste: { buffer: 'b' } },
      { discard: { buffer: 'b' } },
    ]);
  });

  it('writes a launch before it returns', () => {
    const owner = fakeOwner([{ effected: 'applied' }]);
    void new TmuxEffects(owner.transport).launch('reverie-0a', {
      program: 'echo',
      onlyIfDead: true,
      boxed: false,
      environment: { A: '1', B: undefined },
    });
    expect(owner.seen).toEqual([
      { launch: { name: 'reverie-0a', program: 'echo', onlyIfDead: true, boxed: false, environment: { A: '1' } } },
    ]);
  });

  it('reads a failed lane as no answer and an unconfirmed change', async () => {
    const lost = () => new Error('lane lost');
    const owner = fakeOwner([lost(), lost(), lost(), lost(), lost(), { effected: 'nonsense' }]);
    const effects = new TmuxEffects(owner.transport);
    expect(effects.exists('reverie-0a')).toBe(false);
    expect(await effects.panePid('reverie-0a')).toBeNull();
    expect(await effects.liveness()).toBeNull();
    expect(await effects.input('reverie-0a', 1, { kind: 'enter' })).toBe('unconfirmed');
    expect(await effects.launch('reverie-0a', { program: 'x', onlyIfDead: false, boxed: false, environment: {} })).toBe(
      'unconfirmed'
    );
    expect(await effects.input('reverie-0a', 1, { kind: 'enter' })).toBe('unconfirmed');
  });

  it('accepts only a positive pid', async () => {
    const owner = fakeOwner([{ pid: 0 }, { pid: 1.5 }, { pid: 7 }]);
    const effects = new TmuxEffects(owner.transport);
    expect(await effects.panePid('reverie-0a')).toBeNull();
    expect(await effects.panePid('reverie-0a')).toBeNull();
    expect(await effects.panePid('reverie-0a')).toBe(7);
  });
});

const tmuxPresent = (() => {
  try {
    execFileSync('tmux', ['-V'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
})();

describe.runIf(process.platform === 'linux' && tmuxPresent)('tmux effects of a front\'s terminal owner', () => {
  // The suite already has a private TMUX_TMPDIR. Leave room for its path.
  const socket = `lane-effects-${process.pid}`;
  let front: FrontTmuxEffects;
  beforeAll(async () => {
    front = await frontTmuxEffects(socket);
  }, 120_000);
  afterAll(async () => {
    await front?.close();
    try {
      execFileSync('tmux', ['-L', socket, 'kill-server'], { stdio: 'ignore' });
    } catch {
      // Never started, or gone.
    }
  }, 60_000);

  it('leaves a front deletion busy when the owner refuses to give its claim back', () => {
    const registry = new LaneRegistry(front.effects);
    const sessionId = 'occupied';
    const reads = vi.spyOn(terminalReads(), 'request').mockImplementation(() => {
      throw new TerminalLaneFault(409, 'Another operation owns this terminal');
    });
    try {
      expect(registry.beginMutation(sessionId)).toBeNull();
      expect(reads.mock.calls).toEqual([[{ muxBegin: { sessionId } }], [{ muxAbandon: { sessionId } }]]);
      expect(registry.hasMutations).toBe(false);
    } finally {
      reads.mockRestore();
    }
  });

  it('recovers the original console claim when its reply went missing', () => {
    const registry = new LaneRegistry(front.effects);
    const id = 'lost-claim';
    expect(terminalReads().request({ muxBegin: { sessionId: id } })).toHaveProperty('muxBegun');
    const recovered = registry.beginMutation(id)!;
    try {
      expect(registry.ownsMutation(recovered)).toBe(true);
    } finally {
      registry.releaseMutation(recovered);
    }
    expect(registry.hasMutations).toBe(false);
  });

  it('carries real effects out on a private socket', async () => {
    const effects = front.effects;
    const registry = new LaneRegistry(effects);
    const id = '0a1b2c3d-fixture';
    const name = 'reverie-0a1b2c3d';
    expect(effects.available()).toBe(true);
    const claim = registry.beginMutation(id)!;
    expect(claim).toBeTruthy();
    const environment = { ...process.env, PS1: '$ ' };
    // The tmux client gets exactly this environment, so it must name the same socket directory.
    expect(await registry.prepareCreation(claim, name, 2000, environment)).toBe(true);
    expect(effects.exists(name)).toBe(true);
    expect(effects.exists('reverie-0a')).toBe(false);
    // A value ending in the tmux separator keeps it.
    expect(registry.setLaunchEnvironment(claim, name, 'REVERIE_TEST', 'value;')).toBe(true);
    const shown = execFileSync('tmux', ['-L', socket, 'show-environment', '-t', '=' + name, 'REVERIE_TEST'], {
      encoding: 'utf8',
    });
    expect(shown.trim()).toBe('REVERIE_TEST=value;');
    const previousPid = await effects.panePid(name);
    const draft = {
      sessionId: id, muxName: name, pid: null, createdAt: null, mode: 'shell' as const,
      owner: 'original', attached: false, workingDir: '/tmp',
    };
    expect(await registry.launchCreated(claim, draft, {
      program: 'exec bash --noprofile --norc -i', onlyIfDead: false, boxed: false, environment,
    }, () => registry.ownsMutation(claim))).toBe(true);
    expect(registry.get(id)).toBeUndefined();
    const created = registry.publishCreated(claim);
    expect(created?.pid).toBeGreaterThan(1);
    expect(created?.pid).not.toBe(previousPid);
    expect(registry.get(id)).toBe(created);
    expect(registry.publishCreated(claim)).toBeUndefined();
    registry.releaseMutation(claim);
    expect(await effects.hideStatus(name)).toBe(true);
    // The Rust owner observes pane counts and controls mouse mode on its own lane.
    const tmux = (...args: string[]) => execFileSync('tmux', ['-L', socket, ...args], { encoding: 'utf8' }).trim();
    const target = '=' + name + ':';
    await expectMouseModeForLayout(front.lane, tmux, target);
    const pid = await effects.panePid(name);
    expect(pid).toBe(created?.pid);
    expect(pid).toBeGreaterThan(1);
    expect(await effects.input(name, pid! + 1, { kind: 'literal', text: 'echo nope' })).toBe('refused');
    expect(await effects.input(name, pid!, { kind: 'literal', text: 'echo effect-$((40+2))' })).toBe('applied');
    expect(await effects.input(name, pid!, { kind: 'enter' })).toBe('applied');
    let screen: string | null = null;
    for (let i = 0; i < 100 && !screen?.includes('effect-42'); i++) {
      await new Promise((resolve) => setTimeout(resolve, 50));
      screen = await effects.captureAsync(name, undefined, false);
    }
    expect(screen).toContain('effect-42');
    expect(tmux('list-panes', '-t', target, '-F', '#{pane_pid}')).toBe(String(pid));

    const restart = registry.beginMutation(id)!;
    expect(restart).toBeTruthy();
    try {
      const current = () => registry.ownsMutation(restart);
      const launch = { program: 'exec sleep 30', boxed: false, owner: draft.owner, environment };
      expect(await registry.respawn(restart, { ...launch, owner: 'other', mode: 'force' }, current)).toBeNull();
      expect(await registry.respawn(restart, { ...launch, mode: 'workerViewer' }, current)).toBeNull();
      expect(await effects.panePid(name)).toBe(pid);
      const replaced = await registry.respawn(restart, { ...launch, mode: 'force' }, current);
      expect(replaced).toBeGreaterThan(1);
      expect(replaced).not.toBe(pid);
      expect(registry.get(id)).toBe(created);
      expect(created?.pid).toBe(replaced);
      expect(await effects.panePid(name)).toBe(replaced);
    } finally {
      registry.releaseMutation(restart);
    }
    expect(await effects.kill(name)).toBe(true);
    expect(effects.exists(name)).toBe(false);
  });
});
