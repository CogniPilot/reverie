import { execFileSync, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { expect, it, onTestFinished } from 'vitest';
import { frontTmuxEffects } from './helpers/front-tmux-effects.js';

const hasTmux = spawnSync('tmux', ['-V']).status === 0;

it.skipIf(!hasTmux || process.platform !== 'linux')('returns terminal replays and geometry through the replay effect', async () => {
  const socket = `rv-replay-${randomUUID().slice(0, 13)}`;
  const session = 'reverie-abcd';
  const tmux = (...args: string[]) =>
    execFileSync('tmux', ['-L', socket, '-f', '/dev/null', ...args], { encoding: 'utf8' });
  try {
    tmux('new-session', '-d', '-x', '48', '-y', '4', '-s', session, 'sh', '-c',
      "printf 'older row\nrow 2\nrow 3\nrow 4\nrow 5\n\\033[31mready\\033[0m\n'; exec cat");
    const front = await frontTmuxEffects(socket);
    onTestFinished(() => front.close());
    const effects = front.effects;
    const visible = () => effects.replay(session, undefined, undefined);
    await expect.poll(async () => (await visible())?.text).toContain('\x1b[31mready');
    const screen = await visible();
    expect(screen?.text).toContain('\x1b[1;1H');
    expect(screen?.text).not.toContain('older row');
    expect(screen?.geometry).toMatchObject({
      cols: 48, rows: 4, historyLines: expect.any(Number), alternateOn: false,
    });

    const history = { lines: 100, maxBytes: 65_536 };
    const full = await effects.replay(session, undefined, history);
    expect(full?.text).toContain('older row\r\nrow 2\r\n');
    expect(full?.geometry).toEqual(screen?.geometry);

    const remote = await effects.replay(session, undefined, { ...history, scrollback: 'remote row\n' });
    expect(remote?.text.startsWith('remote row\x1b[0m\r\n')).toBe(true);
    expect(remote?.text).not.toContain('older row');
    expect(await effects.replay('invalid/session', undefined, undefined)).toBeNull();
  } finally {
    spawnSync('tmux', ['-L', socket, 'kill-server']);
  }
}, 120_000);
