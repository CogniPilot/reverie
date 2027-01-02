/** Stable handles to the front's single run-summary owner. No summary state is cached here. */
import type { NativeRunSummaries, NativeRunSummary } from '../run-summary.js';
import { scalar, summaryComplete, summaryField, summaryHandle, units } from './summary-transfer.js';

const retained = new FinalizationRegistry<{ kind: 'owner' | 'run'; id: number }>((held) => {
  try {
    summaryComplete(
      held.kind === 'owner'
        ? { registry: { kind: 'release', owner: held.id } }
        : { run: { handle: held.id, request: { kind: 'release' } } }
    );
  } catch {
    /* Lane loss cannot authorize changing another original handle. */
  }
});

class FrontRunSummary implements NativeRunSummary {
  constructor(private readonly id: number) {
    retained.register(this, { kind: 'run', id });
  }

  private request(kind: string, fields: Record<string, unknown> = {}) {
    return { run: { handle: this.id, request: { kind, ...fields } } };
  }

  private json(kind: string, fields: Record<string, unknown>): string {
    const value = summaryField(this.request(kind, fields), 'json');
    if (typeof value !== 'string') throw new Error('Invalid run-summary JSON');
    return value;
  }

  summaryJson(now: number): string {
    return this.json('summary', { now: scalar(now) });
  }
  recentJson(count: number): string {
    return this.json('recent', { count: count >>> 0 });
  }
  setName(name: string): void {
    summaryComplete(this.request('name', { name: units(name) }));
  }
  recordActivity(active: boolean, now: number): void {
    summaryComplete(this.request('activity', { active, now: scalar(now) }));
  }
  recordTokens(input: number, output: number, now: number): void {
    summaryComplete(this.request('tokens', { input: scalar(input), output: scalar(output), now: scalar(now) }));
  }
  recordMaintenance(compact: boolean, tokens: number, threshold: number, now: number): void {
    summaryComplete(
      this.request('maintenance', { compact, tokens: scalar(tokens), threshold: scalar(threshold), now: scalar(now) })
    );
  }
  recordStart(mode: string, directory: string, now: number): void {
    summaryComplete(this.request('start', { mode: units(mode), directory: units(directory), now: scalar(now) }));
  }
  recordError(title: string, details: string | undefined, now: number): void {
    summaryComplete(
      this.request('error', {
        title: units(title),
        details: details === undefined ? null : units(details),
        now: scalar(now),
      })
    );
  }
  recordHook(event: string, details: string | undefined, metadata: string, now: number): void {
    summaryComplete(
      this.request('hook', {
        event: units(event),
        details: details === undefined ? null : units(details),
        metadata,
        now: scalar(now),
      })
    );
  }
}

export class FrontRunSummaries implements NativeRunSummaries {
  private readonly id: number;
  constructor() {
    this.id = summaryHandle(summaryField({ registry: { kind: 'create' } }, 'registry'));
    retained.register(this, { kind: 'owner', id: this.id });
  }

  private request(kind: string, fields: Record<string, unknown> = {}) {
    return { registry: { kind, owner: this.id, ...fields } };
  }

  get size(): number {
    const size = summaryField(this.request('size'), 'size');
    if (typeof size !== 'number' || !Number.isInteger(size) || size < 0) throw new Error('Invalid run-summary size');
    return size;
  }

  open(id: string, name: string, now: number, replace: boolean): NativeRunSummary {
    return new FrontRunSummary(
      summaryHandle(
        summaryField(this.request('open', { id: units(id), name: units(name), now: scalar(now), replace }), 'run')
      )
    );
  }

  get(id: string): NativeRunSummary | undefined {
    const handle = summaryField(this.request('get', { id: units(id) }), 'run');
    return handle === null ? undefined : new FrontRunSummary(summaryHandle(handle));
  }

  ids(): string[] {
    const ids = summaryField(this.request('ids'), 'ids');
    if (
      !Array.isArray(ids) ||
      ids.some((id) => !Array.isArray(id) || id.some((unit) => !Number.isInteger(unit) || unit < 0 || unit > 65535))
    ) {
      throw new Error('Invalid run-summary identities');
    }
    return ids.map((id) => {
      const parts: string[] = [];
      for (let i = 0; i < id.length; i += 4096) parts.push(String.fromCharCode(...id.slice(i, i + 4096)));
      return parts.join('');
    });
  }

  finish(id: string, now: number): void {
    summaryComplete(this.request('finish', { id: units(id), now: scalar(now) }));
  }
  clear(): void {
    summaryComplete(this.request('clear'));
  }
}
