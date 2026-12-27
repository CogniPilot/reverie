import { execFileSync, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { expect, it, onTestFinished } from 'vitest';
import { planFixtureEmptyComposer } from './helpers/boxed-plan-provider.js';
import { frontTmuxEffects } from './helpers/front-tmux-effects.js';

const hasTmux = spawnSync('tmux', ['-V']).status === 0;

it.skipIf(!hasTmux || process.platform !== 'linux')(
  'recognizes the same empty fixture prompt in native capture and the Rust front replay',
  async () => {
    const socket = 'rv-plan-' + randomUUID().slice(0, 13);
    const session = 'reverie-abcd';
    const tmux = (...args: string[]) =>
      execFileSync('tmux', ['-L', socket, '-f', '/dev/null', ...args], { encoding: 'utf8' });
    const marker = 'BCPLAN_FORCE_PREPARED_' + randomUUID();
    const text = marker + '\n⏵⏵ shift+tab to cycle permissions\n❯ ';
    const program = 'process.stdout.write(' + JSON.stringify(text) + '); process.stdin.resume()';
    tmux('new-session', '-d', '-x', '100', '-y', '8', '-s', session, process.execPath, '-e', program);
    try {
      const front = await frontTmuxEffects(socket);
      onTestFinished(() => front.close());
      const replay = async () => (await front.effects.replay(session, undefined, undefined))?.text ?? '';
      const native = () => tmux('capture-pane', '-p', '-J', '-t', session);
      await expect.poll(replay).toContain(marker);
      expect(planFixtureEmptyComposer(native())).toBe(true);
      expect(planFixtureEmptyComposer(await replay())).toBe(true);
      tmux('send-keys', '-t', session, '-l', 'draft ❯');
      await expect.poll(replay).toContain('draft');
      expect(planFixtureEmptyComposer(native())).toBe(false);
      expect(planFixtureEmptyComposer(await replay())).toBe(false);
    } finally {
      spawnSync('tmux', ['-L', socket, 'kill-server']);
    }
  },
  120_000
);
