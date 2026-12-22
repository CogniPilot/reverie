/**
 * @fileoverview Auto-compact, auto-clear, and auto-resume automation for Session.
 *
 * Monitors token counts and triggers /compact or /clear commands when
 * configurable thresholds are reached. Waits for Claude to be idle
 * before sending commands, with retry logic and mutual exclusion
 * (compact and clear never run simultaneously).
 *
 * Also implements auto-resume on usage limit ("token pause" control):
 * when enabled and Claude stops on a usage-limit message ("5-hour limit
 * reached ∙ resets 8pm" and friends — see usage-limit-patterns.ts), a timer
 * is armed for the parsed reset time plus a safety buffer, then Escape
 * (dismisses the rate-limit options dialog if open) and a "continue" prompt
 * are sent so work resumes automatically. If the session is still limited,
 * the fresh limit message re-arms the scheduler — that retry loop is the
 * safety net for clock skew and parse imprecision.
 *
 * @module session-auto-ops
 */

import { EventEmitter } from 'node:events';
import { nativeOffice } from './owner-auth/native-module.js';
import { detectUsageLimitPause } from './usage-limit-patterns.js';

/** Prompt sent to resume work after the limit resets */
const RESUME_PROMPT = 'continue';

interface ResumeSchedule {
  at: number;
  generation: number;
}

export interface NativeLimitResume {
  enabled: boolean;
  readonly scheduledAt?: number | null;
  readonly followupDelay: number;
  acceptsDetection(): boolean;
  observe(resetAt: number, now: number): ResumeSchedule | null | undefined;
  restore(enabled: boolean, resumeAt: number | undefined, now: number): ResumeSchedule | null | undefined;
  begin(generation: number): boolean;
  isResuming(generation: number): boolean;
  finish(generation: number): number | null | undefined;
  cancel(working: boolean): boolean;
}

type MaintenanceMode = 'compact' | 'clear';

export interface NativeTokenMaintenance {
  readonly prompt: string;
  threshold(mode: MaintenanceMode): number;
  enabled(mode: MaintenanceMode): boolean;
  running(mode: MaintenanceMode): boolean;
  configure(mode: MaintenanceMode, enabled: boolean, threshold?: number, prompt?: string): boolean;
  admit(mode: MaintenanceMode, tokens: number): { generation: number; delay: number } | null | undefined;
  next(generation: number, working: boolean): { command?: string | null; delay?: number | null } | null | undefined;
  cooldown(generation: number): number | null | undefined;
  finish(generation: number): void;
  cancel(): void;
}

/**
 * Callbacks required by SessionAutoOps to interact with the parent Session.
 */
interface AutoOpsCallbacks {
  /** Send a command via the terminal multiplexer */
  writeCommand: (command: string) => Promise<boolean>;
  /** Check if Claude is currently working */
  isWorking: () => boolean;
  /** Check if the session has been stopped */
  isStopped: () => boolean;
  /** Get current total token count (input + output) */
  getTotalTokens: () => number;
  /** Get session ID for logging */
  getSessionId: () => string;
}

/**
 * Events emitted by SessionAutoOps.
 */

/**
 * Manages auto-compact and auto-clear automation for a Session.
 *
 * When enabled, monitors token counts after each update and triggers
 * /compact or /clear commands when thresholds are exceeded. Ensures
 * mutual exclusion between compact and clear operations.
 */
export class SessionAutoOps extends EventEmitter {
  private readonly _maintenance: NativeTokenMaintenance;
  private _maintenanceTimer: NodeJS.Timeout | null = null;

  // Auto-resume (usage-limit pause) state
  private readonly _resume = new (nativeOffice().OfficeLimitResume)();
  private _resumeTimer: NodeJS.Timeout | null = null;

  private readonly callbacks: AutoOpsCallbacks;

  constructor(callbacks: AutoOpsCallbacks, config?: { compactThreshold?: number; clearThreshold?: number }) {
    super();
    this.callbacks = callbacks;
    this._maintenance = new (nativeOffice().OfficeTokenMaintenance)(config?.compactThreshold, config?.clearThreshold);
  }

  get autoCompactThreshold(): number {
    return this._maintenance.threshold('compact');
  }

  get autoCompactEnabled(): boolean {
    return this._maintenance.enabled('compact');
  }

  get autoCompactPrompt(): string {
    return this._maintenance.prompt;
  }

  get isCompacting(): boolean {
    return this._maintenance.running('compact');
  }

  setAutoCompact(enabled: boolean, threshold?: number, prompt?: string): void {
    this.configureMaintenance('compact', enabled, threshold, prompt);
  }

  get autoClearThreshold(): number {
    return this._maintenance.threshold('clear');
  }

  get autoClearEnabled(): boolean {
    return this._maintenance.enabled('clear');
  }

  get isClearing(): boolean {
    return this._maintenance.running('clear');
  }

  setAutoClear(enabled: boolean, threshold?: number): void {
    this.configureMaintenance('clear', enabled, threshold);
  }

  private configureMaintenance(mode: MaintenanceMode, enabled: boolean, threshold?: number, prompt?: string): void {
    if (!this._maintenance.configure(mode, enabled, threshold, prompt)) {
      console.warn(
        `[SessionAutoOps ${this.callbacks.getSessionId()}] Invalid auto-${mode} threshold ${threshold}, using ${this._maintenance.threshold(mode)}`
      );
    }
  }

  // ============================================================================
  // Auto-resume (usage-limit pause) — getters/setters
  // ============================================================================

  get autoResumeEnabled(): boolean {
    return this._resume.enabled;
  }

  /** When the scheduled resume fires (epoch ms), or null when not armed. */
  get autoResumeAt(): number | null {
    return this._resume.scheduledAt ?? null;
  }

  /** True while the session is believed to be paused on a usage limit. */
  get isLimitPaused(): boolean {
    return this.autoResumeAt !== null;
  }

  setAutoResume(enabled: boolean): void {
    this._resume.enabled = enabled;
    if (!enabled) {
      this._cancelAutoResume('disabled');
    }
  }

  /**
   * Restore auto-resume state after a Reverie restart. A persisted pending
   * schedule is re-armed; an overdue one fires shortly after boot (the limit
   * footer won't reprint on its own, so without this the pause would stall).
   */
  restoreAutoResume(enabled: boolean, resumeAt?: number): void {
    const schedule = this._resume.restore(enabled, resumeAt, Date.now());
    if (schedule && resumeAt !== undefined) this._scheduleResume(schedule, resumeAt, 'restored');
  }

  // ============================================================================
  // Auto-resume — detection and scheduling
  // ============================================================================

  /**
   * Scan cleaned terminal output for a usage-limit pause message and (re)arm
   * the resume schedule. Called from the session's throttled parser path.
   */
  processCleanData(cleanData: string): void {
    if (!this._resume.acceptsDetection() || this.callbacks.isStopped()) return;
    const detection = detectUsageLimitPause(cleanData);
    if (!detection) return;

    const schedule = this._resume.observe(detection.resetAt, Date.now());
    if (schedule) this._scheduleResume(schedule, detection.resetAt, detection.matched);
  }

  /**
   * Claude started working — the limit is lifted (or the user resumed
   * manually), so any pending auto-resume is obsolete.
   */
  notifyWorking(): void {
    this._cancelAutoResume('working');
  }

  private _scheduleResume(schedule: ResumeSchedule, resetAt: number, matched: string): void {
    if (this._resumeTimer) clearTimeout(this._resumeTimer);
    const delay = Math.max(schedule.at - Date.now(), 0);
    console.log(
      `[SessionAutoOps ${this.callbacks.getSessionId()}] Usage-limit pause detected ("${matched.slice(0, 60)}"), auto-resume in ${Math.round(delay / 60000)}min`
    );
    this._resumeTimer = setTimeout(() => void this._fireResume(schedule.generation), delay);
    this.emit('limitPauseScheduled', { resetAt, resumeAt: schedule.at, matched });
  }

  private async _fireResume(generation: number): Promise<void> {
    this._resumeTimer = null;
    if (!this._resume.enabled || this.callbacks.isStopped()) return;

    if (this.callbacks.isWorking()) {
      // Session resumed on its own (or via the user) — nothing to do.
      this._cancelAutoResume('working');
      return;
    }

    if (!this._resume.begin(generation)) return;

    // Escape first: dismisses the rate-limit options dialog if Claude opened
    // one (harmless at an idle prompt), then the resume prompt after a beat.
    await this.callbacks.writeCommand('\x1b');
    if (!this._resume.isResuming(generation) || this.callbacks.isStopped()) return;
    this._resumeTimer = setTimeout(() => {
      this._resumeTimer = null;
      if (this.callbacks.isStopped()) return;
      const attempt = this._resume.finish(generation);
      if (attempt == null) return;
      void this.callbacks.writeCommand(`${RESUME_PROMPT}\r`);
      this.emit('limitResume', { attempt });
    }, this._resume.followupDelay);
  }

  private _cancelAutoResume(reason: 'disabled' | 'working' | 'stopped'): void {
    const wasArmed = this._resume.cancel(reason === 'working');
    if (this._resumeTimer) {
      clearTimeout(this._resumeTimer);
      this._resumeTimer = null;
    }
    if (wasArmed && reason !== 'stopped') {
      this.emit('limitResumeCancelled', { reason });
    }
  }

  checkAutoCompact(): void {
    this.checkMaintenance('compact');
  }

  checkAutoClear(): void {
    this.checkMaintenance('clear');
  }

  private checkMaintenance(mode: MaintenanceMode): void {
    if (this.callbacks.isStopped() || !this._maintenance.enabled(mode)) return;
    const tokens = this.callbacks.getTotalTokens();
    const trigger = this._maintenance.admit(mode, tokens);
    if (!trigger) return;
    console.log(`[SessionAutoOps] Auto-${mode} triggered at ${tokens} tokens`);
    this._maintenanceTimer = setTimeout(() => {
      void this.runMaintenance(mode, trigger.generation, tokens);
    }, trigger.delay);
  }

  private async runMaintenance(mode: MaintenanceMode, generation: number, tokens: number): Promise<void> {
    this._maintenanceTimer = null;
    if (this.callbacks.isStopped()) return;
    const step = this._maintenance.next(generation, this.callbacks.isWorking());
    if (!step) return;
    if (step.delay != null) {
      this._maintenanceTimer = setTimeout(() => void this.runMaintenance(mode, generation, tokens), step.delay);
      return;
    }
    if (!step.command) return;

    await this.callbacks.writeCommand(step.command);
    const delay = this._maintenance.cooldown(generation);
    if (!this.callbacks.isStopped() && delay != null) {
      this._maintenanceTimer = setTimeout(() => {
        this._maintenanceTimer = null;
        this._maintenance.finish(generation);
      }, delay);
    }
    const threshold = this._maintenance.threshold(mode);
    if (mode === 'compact') {
      this.emit('autoCompact', { tokens, threshold, prompt: this._maintenance.prompt || undefined });
    } else {
      this.emit('autoClear', { tokens, threshold });
    }
  }

  // ============================================================================
  // Cleanup
  // ============================================================================

  /**
   * Clear all timers and reset state. Called when the session stops.
   */
  destroy(): void {
    this._maintenance.cancel();
    if (this._maintenanceTimer) {
      clearTimeout(this._maintenanceTimer);
      this._maintenanceTimer = null;
    }
    this._cancelAutoResume('stopped');
  }
}
