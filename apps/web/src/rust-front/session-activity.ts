/** Clock and activity observations belong to the front. This client retains only their handle. */
import { nativeOffice, type NativeSessionClock, type NativePaneActivity } from '../owner-auth/native-module.js';
import { terminalReads, terminalReadsInFront } from './terminal-reads.js';
import { numberFromWire, scalar } from './wire-number.js';
import { FrontPaneActivity, type PaneWaiters } from './session-pane.js';
import { FrontSubmittedPromptTracker } from './session-submitted.js';
import { FrontPaneDialogs, type DialogWatch, type DialogAwaiter } from './session-dialogs.js';

export type ActivityStreak = InstanceType<ReturnType<typeof nativeOffice>['OfficeActivityStreak']>;
export interface SubmittedPromptTracker { feed(input: string): string[] | Promise<string[]> }
let nextHandle = 0;

function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid session activity reply');
  return value as Record<string, unknown>;
}

function call(handle: number, kind: string, fields: Record<string, unknown> = {}): Record<string, unknown> {
  const reply = object(terminalReads().request({ sessionActivity: { request: { kind, handle, ...fields } } }));
  return object(object(reply.sessionActivity).outcome);
}

function release(handle: number): void {
  try {
    call(handle, 'release');
  } catch {
    // A lost lane cannot authorize replacing or replaying this subject.
  }
}
const retained = new FinalizationRegistry<number>(release);

export class FrontSessionActivity implements NativeSessionClock, ActivityStreak {
  private readonly handle: number;
  private paneView?: FrontPaneActivity;
  private submittedView?: FrontSubmittedPromptTracker;

  constructor(now: number, restored?: number, private readonly waitDialog?: DialogAwaiter, private readonly paneWaiters?: PaneWaiters) {
    if (nextHandle === Number.MAX_SAFE_INTEGER) throw new Error('Session activity handles exhausted');
    this.handle = ++nextHandle;
    try {
      if (call(this.handle, 'create', { now: scalar(now), restored: restored === undefined ? null : scalar(restored) }).kind !== 'created')
        throw new Error('Invalid session activity creation');
    } catch (error) {
      // The identity was known before sending Create, even if its answer never arrived.
      release(this.handle);
      throw error;
    }
    retained.register(this, this.handle);
  }

  private snapshot(): Record<string, unknown> {
    const row = call(this.handle, 'read');
    if (row.kind !== 'snapshot') throw new Error('Invalid session activity snapshot');
    return row;
  }

  get observedAt(): number { return numberFromWire(this.snapshot().observedAt); }
  get publishedAt(): number { return numberFromWire(this.snapshot().publishedAt); }
  get outputAt(): number | null {
    const value = this.snapshot().outputAt;
    return value === null ? null : numberFromWire(value);
  }

  private done(kind: string, fields: Record<string, unknown> = {}): void {
    if (call(this.handle, kind, fields).kind !== 'done') throw new Error('Invalid session activity acknowledgement');
  }
  private flag(kind: string, fields: Record<string, unknown>): boolean {
    const row = call(this.handle, kind, fields);
    if (row.kind !== 'flag' || typeof row.value !== 'boolean') throw new Error('Invalid session activity flag');
    return row.value;
  }
  recordActivity(now: number, explicitAction: boolean): void {
    this.done('activity', { now: scalar(now), explicit: explicitAction });
  }
  recordOutput(now: number): void { this.done('output', { now: scalar(now) }); }
  record(now: number): boolean { return this.flag('recordStreak', { now: scalar(now) }); }
  canMarkWorking(lastActivityAt: number, now: number, working?: boolean): boolean {
    return this.flag('canMarkWorking', { lastActivityAt: scalar(lastActivityAt), now: scalar(now), working: working ?? null });
  }
  clear(): void { this.done('clearStreak'); }
  pane(): FrontPaneActivity { return this.paneView ??= new FrontPaneActivity(() => this.handle, this.paneWaiters); }
  submitted(): FrontSubmittedPromptTracker { return this.submittedView ??= new FrontSubmittedPromptTracker(() => this.handle, this.paneWaiters?.document); }
  dialogs(): DialogWatch { return new FrontPaneDialogs(() => this.handle, this.waitDialog); }
}

export function sessionActivity(now: number, restored?: number, wait?: DialogAwaiter, paneWaiters?: PaneWaiters): { clock: NativeSessionClock; streak: ActivityStreak; dialog: DialogWatch; pane: NativePaneActivity; submitted: SubmittedPromptTracker } {
  if (terminalReadsInFront()) {
    const owner = new FrontSessionActivity(now, restored, wait, paneWaiters);
    const pane = owner.pane();
    return { clock: owner, streak: owner, dialog: owner.dialogs(), pane, submitted: owner.submitted() };
  }
  return {
    clock: new (nativeOffice().OfficeSessionClock)(now, restored),
    streak: new (nativeOffice().OfficeActivityStreak)(),
    dialog: new (nativeOffice().OfficePaneDialogWatch)(),
    pane: new (nativeOffice().OfficePaneActivity)(),
    submitted: new (nativeOffice().OfficeSubmittedPromptTracker)(),
  };
}
