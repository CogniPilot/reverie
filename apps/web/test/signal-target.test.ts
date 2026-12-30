import { describe, it, expect } from 'vitest';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { parseLivePane } from '../src/signal-target.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';

describe('native console PTY custody', () => {
  it.each([0, 1, -1, NaN, 4_294_967_297, process.pid, process.ppid])(
    'refuses an invalid or foreign process ID (%s)',
    (pid) => expect(nativeOffice().officeCaptureConsolePty(pid)).toBeFalsy()
  );

  it('stops and confirms the original child even when it exits during grace', async () => {
    const child = spawn('sleep', ['5'], { detached: true, stdio: 'ignore' });
    const exit = once(child, 'exit');
    try {
      const pty = nativeOffice().officeCaptureConsolePty(child.pid!);
      expect(pty?.current()).toBe(true);
      child.once('exit', () => pty!.observeExit());
      expect(await pty!.stop(() => true, true)).toBe(true);
      expect(await exit).toEqual([null, 'SIGTERM']);
      expect(pty!.exitConfirmed()).toBe(true);
      expect(await pty!.stop(() => true)).toBe(false);
      expect(await pty!.stop(() => true, true)).toBe(true);
      await expect(pty!.stop(() => false, true)).rejects.toThrow('Direct terminal stop authority changed');
    } finally {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      await exit;
    }
  });

  it('rechecks Office authority before both signals', async () => {
    const program = "process.on('SIGTERM', () => {}); process.stdout.write('ready'); setInterval(() => {}, 1000);";
    const child = spawn(process.execPath, ['-e', program], { detached: true, stdio: ['ignore', 'pipe', 'ignore'] });
    const exit = once(child, 'exit');
    try {
      await Promise.race([
        once(child.stdout, 'data'),
        exit.then(() => { throw new Error('Test child exited before reporting its TERM handler'); }),
      ]);
      const pty = nativeOffice().officeCaptureConsolePty(child.pid!)!;
      await expect(pty.stop(() => false)).rejects.toThrow('Direct terminal stop authority changed');
      expect(pty.current()).toBe(true);

      let checks = 0;
      await expect(pty.stop(() => {
        if (++checks === 2) throw new Error('Original session changed');
        return true;
      })).rejects.toThrow('Original session changed');
      expect(checks).toBe(2);
      expect(pty.current()).toBe(true);

      child.once('exit', () => pty.observeExit());
      expect(await pty.stop(() => true, true)).toBe(true);
      expect(await exit).toEqual([null, 'SIGKILL']);
      expect(pty.exitConfirmed()).toBe(true);
    } finally {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      await exit;
    }
  });

  it('requires the original terminal receipt even when another observation confirms the same reaped child', async () => {
    const child = spawn('sleep', ['5'], { detached: true, stdio: 'ignore' });
    const exit = once(child, 'exit');
    try {
      const pty = nativeOffice().officeCaptureConsolePty(child.pid!)!;
      const other = nativeOffice().officeCaptureConsolePty(child.pid!)!;
      child.once('exit', () => other.observeExit());
      await expect(pty.stop(() => true, true)).rejects.toThrow('original PTY callback is pending');
      expect(await exit).toEqual([null, 'SIGTERM']);
      expect(pty.reaped()).toBe(true);
      expect(other.exitConfirmed()).toBe(true);
      expect(pty.exitConfirmed()).toBe(false);
    } finally {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      await exit;
    }
  });
});

describe('parseLivePane', () => {
  const NAME = 'reverie-ab';

  it('returns the pid of the one live pane of the exactly-named session', () => {
    expect(parseLivePane('0 7001 reverie-ab\n0 7002 reverie-cd\n', NAME)).toEqual({ state: 'live', pid: 7001 });
  });

  it('a dead remain-on-exit pane is dead, whatever pid tmux still reports for it', () => {
    expect(parseLivePane('1 7001 reverie-ab\n0 7001 reverie-cd\n', NAME)).toEqual({ state: 'dead' });
  });

  it('ignores sessions whose names only start with the target (tmux -t prefix match)', () => {
    expect(parseLivePane('0 7002 reverie-abcd\n0 7003 reverie-ab-x\n', NAME)).toEqual({ state: 'missing' });
  });

  it('a name with spaces cannot shift the fields onto the target', () => {
    expect(parseLivePane('0 7002 reverie-ab 0 7003\n', NAME)).toEqual({ state: 'missing' });
  });

  it('more than one pane is ambiguous', () => {
    expect(parseLivePane('0 7001 reverie-ab\n0 7004 reverie-ab\n', NAME)).toEqual({ state: 'ambiguous' });
  });

  it.each([
    ['no tmux answer', null],
    ['empty pane_dead', ' 7001 reverie-ab'],
    ['pane_dead not 0/1', '2 7001 reverie-ab'],
    ['pid 0', '0 0 reverie-ab'],
    ['pid not a number', '0 x reverie-ab'],
    ['negative pid', '0 -1 reverie-ab'],
  ])('%s is unreadable', (_label, out) => {
    expect(parseLivePane(out, NAME)).toEqual({ state: 'unreadable' });
  });
});

function hasTmux(): boolean {
  try {
    execFileSync('tmux', ['-V'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

describe.skipIf(!hasTmux())('parseLivePane against a private tmux server', () => {
  it('a remain-on-exit pane reads dead with its old pid kept; prefix names do not match', async () => {
    const sock = `signal-target-test-${process.pid}`;
    const tmux = (...a: string[]) => execFileSync('tmux', ['-L', sock, '-f', '/dev/null', ...a], { encoding: 'utf8' });
    try {
      tmux('new-session', '-d', '-s', 'reverie-abcd', 'sleep 30');
      tmux('set-option', '-g', 'remain-on-exit', 'on');
      const original = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', 'reverie-ab', 'true').trim());
      const list = async () => tmux('list-panes', '-a', '-F', '#{pane_dead} #{pane_pid} #{session_name}');
      let out = await list();
      for (let i = 0; i < 50 && !/^1 \d+ reverie-ab$/m.test(out ?? ''); i++) {
        await new Promise((r) => setTimeout(r, 50));
        out = await list();
      }
      const retained = Number(/^1 (\d+) reverie-ab$/m.exec(out)?.[1]);
      expect(original).toBeGreaterThan(1);
      expect(retained).toBe(original);
      expect(parseLivePane(out, 'reverie-ab')).toEqual({ state: 'dead' });
      expect(parseLivePane(out, 'reverie-abcd').state).toBe('live');
      expect(parseLivePane(out, 'reverie-abc')).toEqual({ state: 'missing' });
      // The exact-name kill the teardown uses: =NAME never falls through to a prefix.
      expect(() => tmux('kill-session', '-t', '=reverie-abc')).toThrow();
      expect(parseLivePane(await list(), 'reverie-abcd').state).toBe('live');
    } finally {
      try {
        tmux('kill-server');
      } catch {
        // already gone
      }
    }
  });
});
