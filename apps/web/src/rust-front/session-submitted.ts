/** Asynchronous observations of user writes; no input receipt awaits optional naming. */
import { documentCallAsync, units, textFromUnits, type AsyncDocumentWire } from './document-transfer.js';

function prompts(value: unknown): string[] {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid submitted prompts');
  const row = value as Record<string, unknown>;
  if (row.kind !== 'submitted' || !Array.isArray(row.prompts)) throw new Error('Invalid submitted prompts');
  return row.prompts.map(textFromUnits);
}

export class FrontSubmittedPromptTracker {
  private queued: Promise<unknown> = Promise.resolve();
  private gap = false;
  constructor(private readonly handle: () => number, private readonly send?: AsyncDocumentWire) {}
  feed(input: string): Promise<string[]> {
    const reply = this.queued.then(async () => {
      try {
        if (!this.send) throw new Error('Office submitted-prompt observations are unavailable');
        const result = await documentCallAsync('sessionPane', {
          handle: this.handle(), action: { kind: 'feedSubmitted', input: units(input), gap: this.gap },
        }, this.send, prompts);
        this.gap = false;
        return result;
      } catch {
        if (!this.gap) console.warn('[terminal] Submitted-prompt observation was interrupted; the uncertain draft will be discarded.');
        this.gap = true;
        return [];
      }
    });
    this.queued = reply;
    return reply;
  }
}
