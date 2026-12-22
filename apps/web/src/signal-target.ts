/**
 * @fileoverview Which pids the console's own teardown may signal: its PTY child, the tmux attach client.
 *
 * Ending a session's processes is the terminal owner's (`reverie_core::pane_end`, `Effect::End`), which records
 * the incident of 2026-10-20 that shaped these rules. The console keeps the PTY it spawned itself: node-pty's kill()
 * is a bare process.kill(pid), and pid 0 there is our own group, so the child gets its FIRST signal, not only its
 * SIGKILL, only once verified as our own live child (stopPtyChild), and every later signal re-checks its start time.
 *
 * @module signal-target
 */
import { readFileSync } from 'node:fs';
import { nativeOffice } from './owner-auth/native-module.js';

export interface ProcStat {
  ppid: number;
  pgid: number;
  /** Start time in clock ticks since boot (field 22): identifies one process across pid reuse. */
  startTime: number;
}

/** Parse `/proc/<pid>/stat`. The comm field may contain spaces and ')', so split after the LAST ')'. */
export function parseProcStat(raw: string): ProcStat | null {
  const close = raw.lastIndexOf(')');
  if (close < 0) return null;
  // After ") ": state(3) ppid(4) pgrp(5) ... starttime(22) → offsets 0, 1, 2 ... 19.
  const rest = raw.slice(close + 2).trim().split(' ');
  const ppid = Number(rest[1]);
  const pgid = Number(rest[2]);
  const startTime = Number(rest[19]);
  if (![ppid, pgid, startTime].every(Number.isInteger)) return null;
  return { ppid, pgid, startTime };
}

export function readProcStat(pid: number): ProcStat | null {
  if (!Number.isInteger(pid) || pid <= 0) return null;
  try {
    return parseProcStat(readFileSync(`/proc/${pid}/stat`, 'utf8'));
  } catch {
    return null;
  }
}

export type PaneLiveness =
  | { state: 'live'; pid: number }
  | { state: 'dead' | 'missing' | 'ambiguous' | 'unreadable' };

export function parseLivePane(output: string | null, muxName: string): PaneLiveness {
  return nativeOffice().officeReadPaneLiveness(output, muxName);
}

/** Process access for stopPtyChild, injected so tests drive it without real signals. */
export interface SignalDeps {
  stat: (pid: number) => ProcStat | null;
  kill: (pid: number, signal: NodeJS.Signals) => void;
  selfPid: number;
  selfPgid: number | null;
}

/** The part of a node-pty IPty this needs. Its kill() is a bare process.kill(pid). */
export interface PtyChild {
  pid: number;
  kill(signal?: string): void;
}

/**
 * Stop the console's own PTY child: SIGTERM, a grace wait, then SIGKILL to its
 * group when it leads one (that covers the child too), else to it alone. Every
 * signal, the first included, needs the child verified at that moment: a positive
 * pid, not the console or its group, a child of the console, and the same process
 * (start time) as when first identified. Otherwise nothing is signalled.
 */
export async function stopPtyChild(
  pty: PtyChild,
  deps: SignalDeps & { wait: (pids: number[]) => Promise<unknown>; warn?: (msg: string) => void },
  admitted: () => void = () => {},
  expectedStartTime?: number
): Promise<'unverified' | 'stopped'> {
  const pid = pty.pid;
  const ok = Number.isInteger(pid) && pid > 1 && pid !== deps.selfPid && pid !== deps.selfPgid;
  const first = ok ? deps.stat(pid) : null;
  const own = first !== null && first.ppid === deps.selfPid ? first : null;
  if (expectedStartTime !== undefined && own?.startTime !== expectedStartTime)
    throw new Error('Candidate cleanup required: original PTY identity changed');
  if (!own) {
    deps.warn?.(`PTY pid ${pid} is not a verified child of this console; not signalling it`);
    return 'unverified';
  }
  const still = (): boolean => {
    const now = deps.stat(pid);
    return now !== null && now.startTime === own.startTime && now.ppid === deps.selfPid;
  };
  admitted();
  try {
    if (still()) pty.kill('SIGTERM');
  } catch {
    // Already gone
  }
  await deps.wait([pid]);
  admitted();
  try {
    if (still()) {
      if (own.pgid === pid) deps.kill(-pid, 'SIGKILL');
      else deps.kill(pid, 'SIGKILL');
    }
  } catch {
    // Exited between the check and the signal
  }
  return 'stopped';
}
