/**
 * @fileoverview The console's own teardown signals only its verified PTY child, and reads a pane's liveness exactly.
 * Ending a session's processes is the terminal owner's, tested in `reverie_core::pane_end` and
 * `reverie_host::tmux_observation::pane_end` (the 2026-10-20 outage rules).
 *
 * Port: N/A (no server needed)
 */

import { describe, it, expect } from 'vitest';
import { execFileSync, spawn } from 'node:child_process';
import {
  parseLivePane,
  parseProcStat,
  readProcStat,
  stopPtyChild,
  type ProcStat,
  type SignalDeps,
} from '../src/signal-target.js';

const SERVER = 5400;
const SELF = 9000;
const SELF_PGID = 8990;


describe('parseProcStat / readProcStat', () => {
  it('parses a comm containing spaces and parentheses', () => {
    const fields = Array.from({ length: 50 }, (_, i) => String(i));
    // state, ppid=42, pgrp=43, ..., starttime at offset 19
    fields[0] = 'S';
    fields[1] = '42';
    fields[2] = '43';
    fields[19] = '123456';
    expect(parseProcStat(`77 (tmux: a) b)) ${fields.join(' ')}`)).toEqual({ ppid: 42, pgid: 43, startTime: 123456 });
  });

  it('returns null for garbage', () => {
    expect(parseProcStat('nonsense')).toBeNull();
  });

  it('reads a real child of this process', async () => {
    const child = spawn('sleep', ['5'], { detached: true, stdio: 'ignore' });
    try {
      await new Promise((r) => setTimeout(r, 50));
      const st = readProcStat(child.pid!);
      expect(st?.ppid).toBe(process.pid);
      expect(st?.pgid).toBe(child.pid);
      expect(readProcStat(0)).toBeNull();
    } finally {
      child.kill('SIGKILL');
    }
  });
});

/** A fake /proc whose entries a test may change mid-run; every signal is recorded, none is sent. */
function fakeProc(table: Record<number, ProcStat>, onKill?: (pid: number, sig: string) => void) {
  const calls: Array<[number, string]> = [];
  const deps: SignalDeps = {
    stat: (pid) => table[pid] ?? null,
    kill: (pid, sig) => {
      calls.push([pid, sig]);
      onKill?.(pid, sig);
    },
    selfPid: SELF,
    selfPgid: SELF_PGID,
  };
  return { deps, calls, table };
}

describe('stopPtyChild', () => {
  const ptyStat: ProcStat = { ppid: SELF, pgid: 6001, startTime: 50 };
  it('refuses a reused original PTY identity before its first signal', async () => {
    const signals: string[] = [];
    await expect(stopPtyChild({pid: 6001, kill: sig => {signals.push(String(sig));}}, {
      selfPid: SELF, selfPgid: SELF_PGID, stat: () => ({...ptyStat, startTime: 51}),
      kill: (_pid, sig) => {signals.push(sig);}, wait: async () => {},
    }, () => {}, 50)).rejects.toThrow(/original PTY identity changed/);
    expect(signals).toEqual([]);
  });

  it('withholds SIGKILL and reports cleanup-required if original admission changes during the TERM wait', async () => {
    const signals: string[] = [];
    let current = true;
    const admitted = () => {if (!current) throw new Error('Candidate cleanup required');};
    await expect(stopPtyChild({pid: 6001, kill: sig => {signals.push(String(sig));}}, {
      selfPid: SELF, selfPgid: SELF_PGID, stat: () => ptyStat,
      kill: (_pid, sig) => {signals.push(sig);}, wait: async () => {current = false;},
    }, admitted, 50)).rejects.toThrow(/cleanup required/);
    expect(signals).toEqual(['SIGTERM']);
  });
  function run(pid: number, table: Record<number, ProcStat>, afterTerm?: (t: Record<number, ProcStat>) => void) {
    const p = fakeProc(table);
    const ptyKills: string[] = [];
    const pty = { pid, kill: (sig?: string) => void ptyKills.push(sig ?? 'SIGHUP') };
    const result = stopPtyChild(pty, {
      ...p.deps,
      wait: async () => {
        afterTerm?.(table);
      },
    });
    return { result, ptyKills, calls: p.calls };
  }

  it('verified child leading its group: SIGTERM via the pty, then SIGKILL to its group', async () => {
    const r = run(6001, { 6001: { ...ptyStat } });
    expect(await r.result).toBe('stopped');
    expect(r.ptyKills).toEqual(['SIGTERM']);
    expect(r.calls).toEqual([[-6001, 'SIGKILL']]);
  });

  it('verified child not leading its group: SIGKILL to the child alone', async () => {
    const r = run(6001, { 6001: { ...ptyStat, pgid: 5000 } });
    await r.result;
    expect(r.calls).toEqual([[6001, 'SIGKILL']]);
  });

  it.each([
    ['zero', 0],
    ['one', 1],
    ['negative', -1],
    ['NaN', NaN],
    ['the console', SELF],
    ["the console's group", SELF_PGID],
  ])('TG-K1: pid %s gets no signal at all, not even the first', async (_label, pid) => {
    const table = { [pid as number]: { ...ptyStat } };
    const r = run(pid as number, table);
    expect(await r.result).toBe('unverified');
    expect(r.ptyKills).toEqual([]);
    expect(r.calls).toEqual([]);
  });

  it('TG-K1: the tmux server pid (not our child) gets no signal', async () => {
    const r = run(SERVER, { [SERVER]: { ppid: 1, pgid: SERVER, startTime: 5 } });
    expect(await r.result).toBe('unverified');
    expect(r.ptyKills).toEqual([]);
    expect(r.calls).toEqual([]);
  });

  it('TG-K1: a foreign or reused pid (parent is not the console) gets no signal', async () => {
    const r = run(6001, { 6001: { ppid: 4321, pgid: 6001, startTime: 77 } });
    expect(await r.result).toBe('unverified');
    expect(r.ptyKills).toEqual([]);
    expect(r.calls).toEqual([]);
  });

  it('TG-K1: an absent PTY child (no /proc entry) gets no signal', async () => {
    const r = run(6001, {});
    expect(await r.result).toBe('unverified');
    expect(r.ptyKills).toEqual([]);
    expect(r.calls).toEqual([]);
  });

  it('no group SIGKILL once the child has exited (its pgid no longer proves anything)', async () => {
    const r = run(6001, { 6001: { ...ptyStat } }, (t) => delete t[6001]);
    await r.result;
    expect(r.ptyKills).toEqual(['SIGTERM']);
    expect(r.calls).toEqual([]);
  });

  it('no SIGKILL when the pid was reused during the grace wait', async () => {
    const r = run(6001, { 6001: { ...ptyStat } }, (t) => {
      t[6001] = { ...ptyStat, startTime: 51 };
    });
    await r.result;
    expect(r.calls).toEqual([]);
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
