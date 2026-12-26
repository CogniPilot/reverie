/**
 * Session-owned maintenance and auto-resume on usage limit.
 *
 * Exercises native deadlines with a fixed wall clock and mocked terminal writes.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { setTimeout as sleep } from 'node:timers/promises';
import type { NativeResumeSchedule } from '../src/owner-auth/native-module.js';
import { sessionTerminal } from './helpers/session-terminal.js';
import { Session } from '../src/session.js';

const BUFFER_MS = 2 * 60_000;
const NATIVE_RESUME_TIMEOUT = { timeout: 8_000 };
const NATIVE_FOLLOWUP_TIMEOUT = { timeout: 2_000 };

function limitLine(resetInMs: number): string {
  // Raw API epoch form gives exact control over the parsed reset time
  const epoch = Math.floor((Date.now() + resetInMs) / 1000);
  return `Claude AI usage limit reached|${epoch}`;
}

interface AutomationFixture {
  _processExpensiveParsers(data: string): void;
  _markWorking(): void;
  _scheduleLimitResume(schedule: NativeResumeSchedule): void;
  _checkTokenMaintenance(): void;
  parseTokensFromStatusLine(data: string): void;
  readonly _isStopped: boolean;
}

describe('Native session automation', () => {
  let ops: Session;
  let writeCommand: ReturnType<typeof vi.fn>;
  let working: boolean;
  let stopped: boolean;
  let isWorking: () => boolean;
  let isStopped: () => boolean;
  let fixture: AutomationFixture;

  beforeEach(() => {
    // Whole-second clock: limitLine() floors to epoch seconds, and a fractional
    // start time would shift the fire point by up to 999ms (flaky assertions)
    vi.spyOn(Date, 'now').mockReturnValue(Math.floor(Date.now() / 1000) * 1000);
    writeCommand = vi.fn(async () => true);
    working = false;
    stopped = false;
    isWorking = vi.fn(() => working);
    isStopped = vi.fn(() => stopped);
    ops = new Session({ id: 'test-session', workingDir: '/tmp', mode: 'claude' });
    fixture = ops as unknown as AutomationFixture;
    vi.spyOn(ops, 'isWorking', 'get').mockImplementation(isWorking);
    vi.spyOn(fixture, '_isStopped', 'get').mockImplementation(isStopped);
    vi.spyOn(ops, 'writeViaMux').mockImplementation((command, options) => {
      if (options?.admitted?.() === false || options?.effectAdmitted?.() === false) return Promise.resolve(false);
      return writeCommand(command);
    });
  });

  afterEach(() => {
    sessionTerminal(ops).stopAutomation();
    vi.restoreAllMocks();
  });

  function restoreAutoResume(at?: number): void {
    const schedule = sessionTerminal(ops).restoreResume(true, at, Date.now());
    if (schedule) fixture._scheduleLimitResume(schedule);
  }

  function restoreOverdue(): void {
    restoreAutoResume(Date.now() - 60_000);
  }

  it('defers maintenance while working and reserves the terminal through cooldown', async () => {
    const compact = vi.fn();
    ops.on('autoCompact', compact);
    ops.setAutoCompact(true, 1000, 'keep context');
    ops.setAutoClear(true, 1000);

    working = true;
    fixture.parseTokensFromStatusLine('1500 tokens');
    await vi.waitFor(() => expect(isWorking).toHaveBeenCalled(), { timeout: 2_500 });
    expect(writeCommand).not.toHaveBeenCalled();
    expect(sessionTerminal(ops).maintenanceSettings('clear').running).toBe(false);

    working = false;
    await vi.waitFor(() => expect(compact).toHaveBeenCalled(), { timeout: 3_500 });
    expect(writeCommand).toHaveBeenCalledExactlyOnceWith('/compact keep context\r');
    expect(compact).toHaveBeenCalledExactlyOnceWith({ tokens: 1500, threshold: 1000, prompt: 'keep context' });
    ops.setAutoCompact(false);
    fixture._checkTokenMaintenance();
    expect(sessionTerminal(ops).maintenanceSettings('clear').running).toBe(false);
    await vi.waitFor(() => expect(sessionTerminal(ops).maintenanceSettings('compact').running).toBe(false), { timeout: 12_000 });

    fixture._checkTokenMaintenance();
    await vi.waitFor(() => expect(writeCommand).toHaveBeenLastCalledWith('/clear\r'), { timeout: 2_500 });
  });

  it('retires a pending maintenance write when the session is destroyed', async () => {
    const compact = vi.fn();
    ops.on('autoCompact', compact);
    let acknowledge!: (confirmed: boolean) => void;
    writeCommand.mockImplementationOnce(() => new Promise<boolean>((resolve) => { acknowledge = resolve; }));
    ops.setAutoCompact(true, 1000);
    fixture.parseTokensFromStatusLine('1500 tokens');
    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledExactlyOnceWith('/compact\r'), { timeout: 2_500 });

    sessionTerminal(ops).stopAutomation();
    acknowledge(true);
    await sleep(75);
    expect(compact).not.toHaveBeenCalled();
    expect(sessionTerminal(ops).maintenanceSettings('compact').running).toBe(false);
  });

  it('does nothing when disabled', () => {
    fixture._processExpensiveParsers(limitLine(60 * 60_000));
    expect(ops.isLimitPaused).toBe(false);
    expect(ops.autoResumeAt).toBeNull();
  });

  it('arms a schedule at reset time + buffer when enabled', () => {
    ops.setAutoResume(true);
    const scheduled = vi.fn();
    ops.on('limitPauseScheduled', scheduled);

    fixture._processExpensiveParsers(limitLine(60 * 60_000)); // resets in 1h

    expect(ops.isLimitPaused).toBe(true);
    expect(ops.autoResumeAt).not.toBeNull();
    const expected = Date.now() + 60 * 60_000 + BUFFER_MS;
    expect(Math.abs(ops.autoResumeAt! - expected)).toBeLessThan(2000);
    expect(scheduled).toHaveBeenCalledTimes(1);
  });

  it('dedups repeated footer redraws of the same limit message', () => {
    ops.setAutoResume(true);
    const scheduled = vi.fn();
    ops.on('limitPauseScheduled', scheduled);

    const line = limitLine(30 * 60_000);
    fixture._processExpensiveParsers(line);
    fixture._processExpensiveParsers(line);
    fixture._processExpensiveParsers(line);

    expect(scheduled).toHaveBeenCalledTimes(1);
  });

  it('reschedules when an EARLIER reset time appears', () => {
    ops.setAutoResume(true);
    const scheduled = vi.fn();
    ops.on('limitPauseScheduled', scheduled);

    fixture._processExpensiveParsers(limitLine(60 * 60_000));
    const firstAt = ops.autoResumeAt!;
    fixture._processExpensiveParsers(limitLine(10 * 60_000));

    expect(scheduled).toHaveBeenCalledTimes(2);
    expect(ops.autoResumeAt!).toBeLessThan(firstAt);
  });

  it('keeps the schedule when a LATER/stale time appears', () => {
    ops.setAutoResume(true);
    fixture._processExpensiveParsers(limitLine(10 * 60_000));
    const firstAt = ops.autoResumeAt!;
    fixture._processExpensiveParsers(limitLine(60 * 60_000)); // later → ignored
    fixture._processExpensiveParsers(limitLine(-5 * 60_000)); // overdue → never preempts
    expect(ops.autoResumeAt).toBe(firstAt);
  });

  it('fires Escape then the continue prompt for an overdue restored schedule', async () => {
    const resumed = vi.fn();
    ops.on('limitResume', resumed);
    let finishEscape!: (sent: boolean) => void;
    let finishContinue!: (sent: boolean) => void;
    writeCommand.mockImplementationOnce(() => new Promise<boolean>((resolve) => {
      finishEscape = resolve;
    })).mockImplementationOnce(() => new Promise<boolean>((resolve) => {
      finishContinue = resolve;
    }));

    restoreOverdue();
    expect(ops.isLimitPaused).toBe(true);
    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledWith('\x1b'), NATIVE_RESUME_TIMEOUT);
    expect(resumed).not.toHaveBeenCalled();
    finishEscape(true);

    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledWith('continue\r'), NATIVE_FOLLOWUP_TIMEOUT);
    expect(resumed).not.toHaveBeenCalled();
    finishContinue(true);
    await vi.waitFor(() => expect(resumed).toHaveBeenCalledExactlyOnceWith({ attempt: 1 }));
    expect(ops.isLimitPaused).toBe(false);
    expect(ops.autoResumeAt).toBeNull();
  });

  it('does not send continue after a refused Escape write', async () => {
    const resumed = vi.fn();
    const cancelled = vi.fn();
    ops.on('limitResume', resumed);
    ops.on('limitResumeCancelled', cancelled);
    writeCommand.mockResolvedValueOnce(false);
    restoreOverdue();
    await vi.waitFor(() => expect(cancelled).toHaveBeenCalledExactlyOnceWith({ reason: 'input-not-confirmed' }), NATIVE_RESUME_TIMEOUT);
    await sleep(750);
    expect(writeCommand).toHaveBeenCalledExactlyOnceWith('\x1b');
    expect(resumed).not.toHaveBeenCalled();
  });

  it('ignores stale-footer re-detections while the resume is in flight', async () => {
    restoreOverdue();
    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledWith('\x1b'), NATIVE_RESUME_TIMEOUT);

    // Esc sent; before the continue fires, the stale footer redraws
    fixture._processExpensiveParsers(limitLine(-1000));
    expect(ops.isLimitPaused).toBe(false); // not re-armed mid-resume

    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledWith('continue\r'), NATIVE_FOLLOWUP_TIMEOUT);
  });

  it('does not send continue when disabled while Escape is still being written', async () => {
    let finishEscape!: (sent: boolean) => void;
    writeCommand.mockImplementationOnce(() => new Promise<boolean>((resolve) => {
      finishEscape = resolve;
    }));
    restoreOverdue();
    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledWith('\x1b'), NATIVE_RESUME_TIMEOUT);

    ops.setAutoResume(false);
    finishEscape(true);
    await sleep(750);
    expect(writeCommand).toHaveBeenCalledTimes(1);
  });

  it('retires the follow-up when the pane changes while Escape is in flight', async () => {
    let finishEscape!: (sent: boolean) => void;
    writeCommand.mockImplementationOnce(() => new Promise<boolean>((resolve) => {
      finishEscape = resolve;
    }));
    const resumed = vi.fn();
    ops.on('limitResume', resumed);
    restoreOverdue();
    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledExactlyOnceWith('\x1b'), NATIVE_RESUME_TIMEOUT);
    Object.assign(ops, { _muxSession: { muxName: 'reverie-replacement', pid: 51 } });
    finishEscape(true);
    await sleep(750);
    expect(writeCommand).toHaveBeenCalledTimes(1);
    expect(resumed).not.toHaveBeenCalled();
    expect(ops.isLimitPaused).toBe(false);

    fixture._processExpensiveParsers(limitLine(10 * 60_000));
    expect(ops.isLimitPaused).toBe(true);
  });

  it('re-arms a retry when still limited after a resume attempt', async () => {
    restoreOverdue();
    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledWith('continue\r'), NATIVE_RESUME_TIMEOUT);

    // The submit echoes a fresh limit line with an already-past reset → retry path
    const scheduled = vi.fn();
    ops.on('limitPauseScheduled', scheduled);
    fixture._processExpensiveParsers(limitLine(-1000));
    expect(scheduled).toHaveBeenCalledTimes(1);
    expect(ops.isLimitPaused).toBe(true);
    // Retry fires within RESUME_RETRY_MS (5 min)
    expect(ops.autoResumeAt! - Date.now()).toBeLessThanOrEqual(5 * 60_000 + 1000);
  });

  it('ignores acknowledgment from a continue write after a new limit schedule', async () => {
    const resumed = vi.fn();
    const cancelled = vi.fn();
    ops.on('limitResume', resumed);
    ops.on('limitResumeCancelled', cancelled);
    let confirm!: (sent: boolean) => void;
    writeCommand.mockResolvedValueOnce(true).mockImplementationOnce(() => new Promise<boolean>((resolve) => {
      confirm = resolve;
    }));

    restoreOverdue();
    await vi.waitFor(() => expect(writeCommand).toHaveBeenCalledWith('continue\r'), NATIVE_RESUME_TIMEOUT);

    fixture._processExpensiveParsers(limitLine(-1000));
    const resumeAt = ops.autoResumeAt;
    expect(resumeAt).not.toBeNull();
    confirm(true);
    await sleep(75);

    expect(ops.autoResumeAt).toBe(resumeAt);
    expect(resumed).not.toHaveBeenCalled();
    expect(cancelled).not.toHaveBeenCalled();
  });

  it('skips the resume when Claude is already working at fire time', async () => {
    const cancelled = vi.fn();
    ops.on('limitResumeCancelled', cancelled);

    restoreOverdue();
    working = true;
    await vi.waitFor(() => expect(cancelled).toHaveBeenCalledWith({ reason: 'working' }), NATIVE_RESUME_TIMEOUT);

    expect(writeCommand).not.toHaveBeenCalled();
    expect(ops.isLimitPaused).toBe(false);
  });

  it('cancels the pending schedule when Claude starts working', () => {
    ops.setAutoResume(true);
    const cancelled = vi.fn();
    ops.on('limitResumeCancelled', cancelled);

    fixture._processExpensiveParsers(limitLine(10 * 60_000));
    expect(ops.isLimitPaused).toBe(true);

    fixture._markWorking();
    expect(ops.isLimitPaused).toBe(false);
    expect(ops.autoResumeAt).toBeNull();
    expect(cancelled).toHaveBeenCalledWith({ reason: 'working' });
  });

  it('notifyWorking is a no-op when nothing is armed', () => {
    ops.setAutoResume(true);
    const cancelled = vi.fn();
    ops.on('limitResumeCancelled', cancelled);
    fixture._markWorking();
    expect(cancelled).not.toHaveBeenCalled();
  });

  it('disabling cancels the pending schedule', () => {
    ops.setAutoResume(true);
    fixture._processExpensiveParsers(limitLine(10 * 60_000));

    ops.setAutoResume(false);
    expect(ops.isLimitPaused).toBe(false);
    expect(ops.autoResumeAt).toBeNull();

    // and detection stays off
    fixture._processExpensiveParsers(limitLine(10 * 60_000));
    expect(ops.isLimitPaused).toBe(false);
  });

  it('destroy clears timers without emitting', () => {
    ops.setAutoResume(true);
    const cancelled = vi.fn();
    ops.on('limitResumeCancelled', cancelled);
    fixture._processExpensiveParsers(limitLine(10 * 60_000));

    sessionTerminal(ops).stopAutomation();
    expect(ops.isLimitPaused).toBe(false);
    expect(cancelled).not.toHaveBeenCalled();

    expect(writeCommand).not.toHaveBeenCalled();
  });

  it('does not fire after the session stops', async () => {
    restoreOverdue();
    stopped = true;
    await vi.waitFor(() => expect(isStopped).toHaveBeenCalled(), NATIVE_RESUME_TIMEOUT);
    expect(writeCommand).not.toHaveBeenCalled();
  });

  describe('Session wiring (terminal output → detection → events)', () => {
    it('detects a limit message flowing through the expensive-parser path', () => {
      const session = new Session({ workingDir: '/tmp' }); // mode 'claude'
      const scheduled = vi.fn();
      session.on('limitPauseScheduled', scheduled);
      session.setAutoResume(true);

      // Same choke-point the claude-mode PTY handler uses (throttled batch)
      (session as unknown as { _processExpensiveParsers(d: string): void })._processExpensiveParsers(
        '5-hour limit reached ∙ resets 8pm'
      );

      expect(session.isLimitPaused).toBe(true);
      expect(session.autoResumeAt).not.toBeNull();
      expect(scheduled).toHaveBeenCalledTimes(1);
      expect(session.toState().autoResumeEnabled).toBe(true);
      expect(session.toState().autoResumeAt).toBe(session.autoResumeAt!);
      session.setAutoResume(false); // clears the armed timer
    });

    it('catches an already-displayed limit message when enabling mid-pause', () => {
      const session = new Session({ workingDir: '/tmp' });
      // limit footer already on screen before the user finds the checkbox
      (session as unknown as { _terminalBuffer: { append(d: string): void } })._terminalBuffer.append(
        '\x1b[33m5-hour limit reached ∙ resets 8pm\x1b[0m'
      );
      session.setAutoResume(true);
      expect(session.isLimitPaused).toBe(true);
      session.setAutoResume(false);
    });

    it('ignores stale scrollback (past reset time) when enabling', () => {
      const session = new Session({ workingDir: '/tmp' });
      const pastEpoch = Math.floor(Date.now() / 1000) - 3600;
      (session as unknown as { _terminalBuffer: { append(d: string): void } })._terminalBuffer.append(
        `Claude AI usage limit reached|${pastEpoch}`
      );
      session.setAutoResume(true);
      expect(session.isLimitPaused).toBe(false);
      session.setAutoResume(false);
    });

    it('stays inert when the checkbox is disabled (default)', () => {
      const session = new Session({ workingDir: '/tmp' });
      (session as unknown as { _processExpensiveParsers(d: string): void })._processExpensiveParsers(
        '5-hour limit reached ∙ resets 8pm'
      );
      expect(session.isLimitPaused).toBe(false);
      expect(session.toState().autoResumeEnabled).toBe(false);
    });
  });

  describe('restoreAutoResume (recovery after Reverie restart)', () => {
    it('re-arms a future schedule', () => {
      restoreAutoResume(Date.now() + 30 * 60_000);
      expect(ops.autoResumeEnabled).toBe(true);
      expect(ops.isLimitPaused).toBe(true);
      expect(ops.autoResumeAt! - Date.now()).toBeGreaterThan(29 * 60_000);
    });

    it('enables without arming when no schedule was persisted', () => {
      restoreAutoResume();
      expect(ops.autoResumeEnabled).toBe(true);
      expect(ops.isLimitPaused).toBe(false);
      expect(ops.autoResumeAt).toBeNull();
    });
  });
});
