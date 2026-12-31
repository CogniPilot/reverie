import { setImmediate } from 'node:timers/promises';
import { nativeOffice, type TerminalStartupWatch } from '../owner-auth/native-module.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';
import { terminalReads, terminalReadsInFront, type TerminalReads } from './terminal-reads.js';

const partUnits = 12 * 1024;
const maxLiveWriteUnits = 8 * 1024 * 1024;

function recordingRequest<T>(lane: TerminalReads, request: object): T {
  const reply = lane.request({ recording: { request } }) as { recording?: { outcome?: T } };
  const answer = reply.recording?.outcome;
  if (answer === undefined) throw new TerminalLaneFault(503, 'Terminal recording is unavailable');
  return answer;
}

const releaseRecording = new FinalizationRegistry<{ lane: TerminalReads; id: number }>(({ lane, id }) => {
  if (lane !== terminalReads()) return;
  try {
    recordingRequest(lane, { close: { id } });
  } catch {
    // The console and its terminal owner share a lifetime. A closed lane needs no release.
  }
});

/** The console holds a handle to the front's recording for one Session object. */
export class FrontTerminalRecording {
  readonly #lane = terminalReads();
  readonly #maxUnits: number;
  readonly #trimUnits: number;
  #id?: number;
  #reportedFailure = false;

  constructor(maxUnits: number, trimUnits: number) {
    this.#maxUnits = Math.max(1, maxUnits >>> 0);
    this.#trimUnits = trimUnits >>> 0;
  }

  #open(): number {
    if (this.#id !== undefined) return this.#id;
    const { opened } = recordingRequest<{ opened: { id: number } }>(this.#lane, {
      open: { maxUnits: this.#maxUnits, trimUnits: this.#trimUnits },
    });
    this.#id = opened.id;
    releaseRecording.register(this, { lane: this.#lane, id: opened.id });
    return opened.id;
  }

  displayHandle(): number {
    return this.#open();
  }

  selectDisplay(): number {
    const id = this.#open();
    return recordingRequest<{ display: { id: number } }>(this.#lane, { selectDisplay: { id } }).display.id;
  }

  prepareDisplay(): number {
    const id = this.#open();
    return recordingRequest<{ preparedDisplay: { id: number } }>(this.#lane, { prepareDisplay: { id } }).preparedDisplay.id;
  }

  revokeDisplay(): void {
    if (this.#id !== undefined) recordingRequest(this.#lane, { revokeDisplay: { id: this.#id } });
  }

  #size(id: number): { length: number; revision: number } {
    return recordingRequest<{ size: { length: number; revision: number } }>(this.#lane, { size: { id } }).size;
  }

  get length(): number {
    return this.#id === undefined ? 0 : this.#size(this.#id).length;
  }

  get value(): string {
    return this.tail(this.#maxUnits);
  }

  tail(units: number): string {
    const id = this.#id;
    if (id === undefined) return '';
    const { length, revision } = this.#size(id);
    const parts: string[] = [];
    for (let offset = Math.max(0, length - units); offset < length; offset += partUnits) {
      const reply = recordingRequest<{ read: { part: string } }>(this.#lane, {
        read: { id, offset, limit: partUnits, revision },
      });
      parts.push(Buffer.from(reply.read.part, 'base64').toString('utf16le'));
    }
    return parts.join('');
  }

  async snapshot(): Promise<string> {
    const snapshot = this.openSnapshot();
    if (!snapshot) return '';
    const parts: string[] = [];
    try {
      for (let offset = 0; offset < snapshot.length; offset += partUnits) {
        const reply = recordingRequest<{ read: { part: string } }>(this.#lane, {
          readSnapshot: { id: snapshot.id, offset },
        });
        parts.push(Buffer.from(reply.read.part, 'base64').toString('utf16le'));
        if (parts.length % 8 === 0) await setImmediate();
      }
      return parts.join('');
    } finally {
      this.#closeSnapshot(snapshot.id);
    }
  }

  // Only the front consumes a handed-off handle. Keep ownership here until
  // the original session read has survived capture.
  handoffSnapshot(current: () => boolean): number | 'empty' | 'stale' {
    const snapshot = this.openSnapshot();
    let admitted = false;
    try {
      admitted = current();
      return admitted ? snapshot?.id ?? 'empty' : 'stale';
    } finally {
      if (snapshot && !admitted) this.#closeSnapshot(snapshot.id);
    }
  }

  #closeSnapshot(id: number): void {
    try {
      recordingRequest(this.#lane, { closeSnapshot: { id } });
    } catch {
      // The owner bounds snapshots even if the lane disappears before release.
    }
  }

  openSnapshot(): { id: number; length: number } | undefined {
    if (this.#id === undefined) return undefined;
    return recordingRequest<{ snapshot: { id: number; length: number } }>(this.#lane, {
      snapshot: { id: this.#id },
    }).snapshot;
  }

  append(text: string): void {
    if (text) this.#write(text, false);
  }

  appendOutput(text: string): void {
    if (text) this.#write(text, false, text.length <= maxLiveWriteUnits);
  }

  replace(text: string): void {
    if (text) this.#write(text, true);
    else this.clear();
  }

  watchClaudeStartup(wait: (recording: number, attempt: number) => Promise<boolean>): TerminalStartupWatch {
    const id = this.#open();
    const reply = recordingRequest<{ claudeStartupArmed: { attempt: number } }>(this.#lane, {
      armClaudeStartup: { id },
    });
    const { attempt } = reply.claudeStartupArmed;
    let canceled = false;
    const cancel = () => {
      if (canceled) return;
      canceled = true;
      try {
        recordingRequest(this.#lane, { cancelClaudeStartup: { id, attempt } });
      } catch (error) {
        if (!(error instanceof TerminalLaneFault)) throw error;
        // The owner bounds the attempt even when cancellation cannot reach it.
      }
    };
    return {
      cancel,
      wait: () => wait(id, attempt).catch((error) => {
        cancel();
        if (error instanceof TerminalLaneFault) return false;
        throw error;
      }),
    };
  }

  clear(): void {
    if (this.#id === undefined) return;
    recordingRequest(this.#lane, { clear: { id: this.#id } });
  }

  #write(text: string, replace: boolean, live = false): void {
    try {
      const id = this.#open();
      // The extra unit preserves the distinction between exactly full and oversized writes.
      const recorded = live ? text : text.slice(-this.#maxUnits - 1);
      for (let offset = 0; offset < recorded.length; offset += partUnits) {
        const part = Buffer.from(recorded.slice(offset, offset + partUnits), 'utf16le').toString('base64');
        recordingRequest(this.#lane, { write: { id, offset, total: recorded.length, replace, ...(live ? { live } : {}), part } });
      }
      this.#reportedFailure = false;
    } catch (error) {
      // A recording fault must not interrupt the session's ongoing PTY activity.
      if (!(error instanceof TerminalLaneFault)) throw error;
      if (!this.#reportedFailure) console.warn('[terminal] Recording write could not be confirmed.');
      this.#reportedFailure = true;
    }
  }
}

/** The direct console and isolated Session fixtures have no paired owner. */
export function terminalRecording(maxUnits: number, trimUnits: number) {
  return terminalReadsInFront()
    ? new FrontTerminalRecording(maxUnits, trimUnits)
    : new (nativeOffice().OfficeTerminalBuffer)(maxUnits, trimUnits);
}

/** Stage a large pane capture on the front without a large private HTTP body. */
export async function stageReplayCapture(text: string, current: () => boolean): Promise<number | undefined> {
  if (!text || !terminalReadsInFront() || !current()) return undefined;
  const lane = terminalReads();
  const { opened: { id } } = recordingRequest<{ opened: { id: number } }>(lane, {
    open: { maxUnits: text.length, trimUnits: 0 },
  });
  try {
    for (let offset = 0; offset < text.length; offset += partUnits) {
      if (offset && offset % (8 * partUnits) === 0) {
        await setImmediate();
        if (!current()) return undefined;
      }
      const part = Buffer.from(text.slice(offset, offset + partUnits), 'utf16le').toString('base64');
      recordingRequest(lane, { write: { id, offset, total: text.length, replace: true, part } });
    }
    return recordingRequest<{ snapshot: { id: number } }>(lane, { snapshot: { id } }).snapshot.id;
  } finally {
    recordingRequest(lane, { close: { id } });
  }
}
