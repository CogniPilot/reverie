/** Observe session activity and read the native run-summary registry. */
import { nativeOffice } from './owner-auth/native-module.js';
import { FrontRunSummaries } from './rust-front/run-summaries.js';
import { terminalReadsInFront } from './rust-front/terminal-reads.js';
import type { RunSummary, RunSummaryEvent } from './types/run-summary.js';

export interface NativeRunSummary {
  summaryJson(now: number): string;
  recentJson(count: number): string;
  setName(name: string): void;
  recordActivity(active: boolean, now: number): void;
  recordTokens(input: number, output: number, now: number): void;
  recordMaintenance(compact: boolean, tokens: number, threshold: number, now: number): void;
  recordStart(mode: string, directory: string, now: number): void;
  recordError(title: string, details: string | undefined, now: number): void;
  recordHook(event: string, details: string | undefined, metadataJson: string, now: number): void;
}

export interface NativeRunSummaries {
  readonly size: number;
  open(id: string, name: string, now: number, replace: boolean): NativeRunSummary;
  get(id: string): NativeRunSummary | null | undefined;
  ids(): string[];
  finish(id: string, now: number): void;
  clear(): void;
}

export class RunSummaryTracker {
  constructor(private readonly native: NativeRunSummary) {}

  getSummary(): RunSummary {
    return JSON.parse(this.native.summaryJson(Date.now()));
  }

  getRecentEvents(count = 10): RunSummaryEvent[] {
    return JSON.parse(this.native.recentJson(count));
  }

  setSessionName(name: string): void {
    this.native.setName(name);
  }

  recordIdle(): void {
    this.native.recordActivity(false, Date.now());
  }

  recordWorking(): void {
    this.native.recordActivity(true, Date.now());
  }

  recordTokens(input: number, output: number): void {
    this.native.recordTokens(input, output, Date.now());
  }

  recordAutoCompact(tokens: number, threshold: number): void {
    this.native.recordMaintenance(true, tokens, threshold, Date.now());
  }

  recordAutoClear(tokens: number, threshold: number): void {
    this.native.recordMaintenance(false, tokens, threshold, Date.now());
  }

  recordSessionStarted(mode: string, workingDir: string): void {
    this.native.recordStart(mode, workingDir, Date.now());
  }

  recordError(title: string, details?: string): void {
    this.native.recordError(title, details, Date.now());
  }

  recordHookEvent(eventType: string, data: Record<string, unknown>): void {
    const details = data.tool_name ? `Tool: ${data.tool_name}` : undefined;
    this.native.recordHook(eventType, details, JSON.stringify({ eventType, ...data }), Date.now());
  }
}

export class RunSummaries {
  private native?: NativeRunSummaries;

  get size(): number {
    return this.native?.size ?? 0;
  }

  open(id: string, name: string, replace = false): RunSummaryTracker {
    this.native ??= terminalReadsInFront() ? new FrontRunSummaries() : new (nativeOffice().OfficeRunSummaries)();
    return new RunSummaryTracker(this.native.open(id, name, Date.now(), replace));
  }

  get(id: string): RunSummaryTracker | undefined {
    const summary = this.native?.get(id);
    return summary ? new RunSummaryTracker(summary) : undefined;
  }

  has(id: string): boolean {
    return this.native?.get(id) != null;
  }

  finish(id: string): void {
    this.native?.finish(id, Date.now());
  }

  clear(): void {
    this.native?.clear();
  }

  *entries(): IterableIterator<[string, RunSummaryTracker]> {
    for (const id of this.native?.ids() ?? []) {
      const tracker = this.get(id);
      if (tracker) yield [id, tracker];
    }
  }
}
