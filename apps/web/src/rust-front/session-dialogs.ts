/** Dialog evidence and timer authority stay on the existing front session subject. */
import type { nativeOffice, NativePaneDeadline } from '../owner-auth/native-module.js';
import { documentCall, units } from './document-transfer.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';

export type DialogWatch = InstanceType<ReturnType<typeof nativeOffice>['OfficePaneDialogWatch']>;
export type DialogAwaiter = (handle: number, deadline: number, delayMs: number) => Promise<boolean>;
// terminal_lane_v1::session_dialogs::CAPTURE_UNITS includes the owner's overflow sentinel.
const CAPTURE_UNITS = 1_048_577;
function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid session dialog reply');
  return value as Record<string, unknown>;
}
function counter(value: unknown): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 1) throw new Error('Invalid session dialog identity');
  return value;
}

export class FrontPaneDialogs implements DialogWatch {
  // This accessor also retains the original subject until every view has gone.
  constructor(private readonly handle: () => number, private readonly wait?: DialogAwaiter) {}

  private call<T>(kind: string, fields: Record<string, unknown>, validate: (reply: Record<string, unknown>) => T): T {
    return documentCall('sessionDialogs', { handle: this.handle(), action: { kind, ...fields } }, (reply) => validate(object(reply)));
  }
  private deadline(value: unknown): NativePaneDeadline | null {
    if (value === null) return null;
    const row = object(value), id = counter(row.id), delayMs = counter(row.delayMs);
    let listened = false;
    const handle = this.handle;
    const wait = this.wait;
    return { id, delayMs, listen(onElapsed) {
      if (listened) return;
      if (!wait) throw new TerminalLaneFault(503, 'Office dialog deadlines are unavailable');
      listened = true;
      void wait(handle(), id, delayMs).then((elapsed) => {
        if (elapsed) onElapsed();
      }).catch((error: unknown) => { console.warn('[terminal] Dialog deadline could not be confirmed.', error); });
    } };
  }
  private changed(kind: string, fields: Record<string, unknown> = {}): boolean {
    return this.call(kind, fields, (reply) => {
      if (reply.kind !== 'changed' || typeof reply.value !== 'boolean') throw new Error('Invalid session dialog change');
      return reply.value;
    });
  }
  private done(kind: string): void {
    this.call(kind, {}, (reply) => {
      if (reply.kind !== 'done') throw new Error('Invalid session dialog acknowledgement');
    });
  }
  get footer(): string | null {
    return this.call('footer', {}, (reply) => {
      if (reply.kind !== 'footer') throw new Error('Invalid session dialog footer');
      if (reply.units === null) return null;
      if (!Array.isArray(reply.units) || reply.units.some((unit) => !Number.isInteger(unit) || unit < 0 || unit > 65535))
        throw new Error('Invalid session dialog text');
      const parts: string[] = [];
      for (let offset = 0; offset < reply.units.length; offset += 4096) parts.push(String.fromCharCode(...reply.units.slice(offset, offset + 4096)));
      return parts.join('');
    });
  }
  private schedule(kind: string): NativePaneDeadline | null {
    return this.call(kind, {}, (reply) => {
      if (reply.kind !== 'scheduled') throw new Error('Invalid session dialog schedule');
      return this.deadline(reply.next);
    });
  }
  scheduleScan(): NativePaneDeadline | null { return this.schedule('scheduleScan'); }
  scheduleAfterInput(): NativePaneDeadline | null { return this.schedule('scheduleAfterInput'); }
  poll(id: number, working: boolean): { next: NativePaneDeadline | null; capture: number | null } | null {
    return this.call('poll', { id, working }, (reply) => {
      if (reply.kind !== 'polled') throw new Error('Invalid session dialog poll');
      if (reply.poll === null) return null;
      const poll = object(reply.poll);
      return { next: this.deadline(poll.next), capture: poll.capture === null ? null : counter(poll.capture) };
    });
  }
  beginCapture(): number | null {
    return this.call('beginCapture', {}, (reply) => {
      if (reply.kind !== 'capture') throw new Error('Invalid session dialog capture');
      return reply.id === null ? null : counter(reply.id);
    });
  }
  completeCapture(id: number, screen: string | undefined, working: boolean): boolean {
    return this.changed('completeCapture', { id, screen: screen === undefined ? null : units(screen.slice(0, CAPTURE_UNITS)), working });
  }
  noteWorking(): boolean { return this.changed('noteWorking'); }
  discardCapture(): void { this.done('discardCapture'); }
  stop(): void { this.done('stop'); }
}
