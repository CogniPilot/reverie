/** Publish native file-viewing Bash observations through the console. */
import { EventEmitter } from 'node:events';
import { nativeOffice } from './owner-auth/native-module.js';
import type { ActiveBashTool } from './types.js';
import { CleanupManager, Debouncer } from './utils/index.js';

const EVENT_DEBOUNCE_MS = 50;

interface BashToolParserEvents {
  toolStart: [tool: ActiveBashTool];
  toolEnd: [tool: ActiveBashTool];
  toolsUpdate: [tools: ActiveBashTool[]];
}

interface BashToolParserConfig {
  sessionId: string;
  enabled?: boolean;
  workingDir?: string;
}

type Tool = Omit<ActiveBashTool, 'sessionId'>;
type TrackedPath = { raw: string; normalized: string };

export interface NativeBashObserver {
  workingDir: string;
  feed(data: string, clean: boolean, now: number): { tool: Tool; expiresInMs?: number }[];
  normalize(path: string): string;
  inside(path: string): boolean;
  equivalent(left: string, right: string): boolean;
  deduplicate(paths: string[]): string[];
  tracks(path: string): boolean;
  tracked(): TrackedPath[];
  tools(): Tool[];
  remove(id: string): void;
  clear(): void;
}

export class BashToolParser extends EventEmitter<BashToolParserEvents> {
  readonly sessionId: string;
  private readonly observer: NativeBashObserver;
  private readonly cleanup = new CleanupManager();
  private readonly update = new Debouncer(EVENT_DEBOUNCE_MS);
  private _enabled: boolean;
  private destroyed = false;

  constructor(config: BashToolParserConfig) {
    super();
    this.sessionId = config.sessionId;
    this._enabled = config.enabled ?? true;
    this.observer = new (nativeOffice().OfficeBashObserver)(
      config.workingDir || process.cwd(), process.env.HOME || '/home/user',
    );
  }

  get enabled(): boolean {
    return this._enabled;
  }

  get activeTools(): ActiveBashTool[] {
    return this.observer.tools().map((tool) => this.project(tool));
  }

  get workingDir(): string {
    return this.observer.workingDir;
  }

  setWorkingDir(workingDir: string): void {
    this.observer.workingDir = workingDir;
  }

  normalizePath(path: string): string {
    return this.observer.normalize(path);
  }

  isPathInWorkingDir(path: string): boolean {
    return this.observer.inside(path);
  }

  pathsAreEquivalent(left: string, right: string): boolean {
    return this.observer.equivalent(left, right);
  }

  deduplicatePaths(paths: string[]): string[] {
    return this.observer.deduplicate(paths);
  }

  isFilePathTracked(path: string): boolean {
    return this.observer.tracks(path);
  }

  getTrackedPaths(): TrackedPath[] {
    return this.observer.tracked();
  }

  enable(): void {
    this._enabled = true;
  }

  disable(): void {
    this._enabled = false;
  }

  reset(): void {
    this.observer.clear();
    this.emit('toolsUpdate', this.activeTools);
  }

  processTerminalData(data: string): void {
    this.feed(data, false);
  }

  processCleanData(data: string): void {
    this.feed(data, true);
  }

  private feed(data: string, clean: boolean): void {
    if (!this._enabled || this.destroyed) return;
    for (const { tool, expiresInMs } of this.observer.feed(data, clean, Date.now())) {
      this.emit(tool.status === 'completed' ? 'toolEnd' : 'toolStart', this.project(tool));
      this.scheduleUpdate();
      if (expiresInMs !== undefined) {
        this.cleanup.setTimeout(() => {
          this.observer.remove(tool.id);
          this.scheduleUpdate();
        }, expiresInMs, { description: 'Bash tool expiry' });
      }
    }
  }

  private project(tool: Tool): ActiveBashTool {
    return { ...tool, sessionId: this.sessionId };
  }

  private scheduleUpdate(): void {
    this.update.schedule(() => this.emit('toolsUpdate', this.activeTools));
  }

  destroy(): void {
    this.destroyed = true;
    this.update.dispose();
    this.cleanup.dispose();
    this.observer.clear();
    this.removeAllListeners();
  }
}
