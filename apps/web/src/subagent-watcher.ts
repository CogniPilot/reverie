/**
 * @fileoverview Subagent Watcher - Real-time monitoring of Claude Code background agents.
 *
 * Watches `~/.claude/projects/{project}/{session}/subagents/agent-{id}.jsonl` files
 * and emits structured events for tool calls, progress, messages, and tool results.
 * Also detects Agent Teams teammates (distinguished by `<teammate-message>` in description).
 *
 * Key exports:
 * - `SubagentWatcher` class — singleton watcher, extends EventEmitter
 * - `subagentWatcher` — pre-instantiated singleton instance
 * - `SubagentInfo`, `SubagentToolCall`, `SubagentProgress`, `SubagentMessage`,
 *   `SubagentToolResult`, `SubagentTranscriptEntry` — data interfaces
 * - `SubagentEvents` — typed event map
 *
 * Watched patterns: `~/.claude/projects/{project}/{session}/subagents/agent-{id}.jsonl`
 *   plus the `agent-{id}.meta.json` discovery sidecar (2026-06 format) and nested
 *   workflow agents under `subagents/workflows/{workflowId}/agent-{id}.jsonl`.
 * Relays ordered messages, tool calls, results and progress from the native transcript reader.
 * Tracks per-agent: status, token counts, model, description, tool call count, liveness (PID).
 *
 * @dependencies Native subagent monitor, sources and roster
 * @consumedby web/server (SSE broadcast), session (subagent-session correlation)
 * @emits subagent:discovered, subagent:updated, subagent:tool_call, subagent:tool_result,
 *   subagent:progress, subagent:message, subagent:completed
 *
 * @module subagent-watcher
 */

import { EventEmitter } from 'node:events';
import { homedir } from 'node:os';
import { join } from 'node:path';
import {
  nativeOffice,
  type NativePaneDeadline,
  type NativeSubagentDirectoryChange,
  type NativeSubagentDirectoryWatch,
  type NativeSubagentFileObservation,
  type NativeSubagentFileView,
  type NativeSubagentProcess,
} from './owner-auth/native-module.js';

// ========== Types ==========

export interface SubagentInfo {
  agentId: string;
  sessionId: string;
  projectHash: string;
  filePath: string;
  startedAt: string;
  lastActivityAt: number;
  status: 'active' | 'idle' | 'completed';
  toolCallCount: number;
  entryCount: number;
  fileSize: number;
  description?: string; // Task description from first user message
  model?: string; // Full model name (e.g., "claude-sonnet-4-20250514")
  modelShort?: 'haiku' | 'sonnet' | 'opus'; // Short model identifier
  totalInputTokens?: number; // Running total of input tokens
  totalOutputTokens?: number; // Running total of output tokens
  pid?: number; // Last observed process ID
}

export interface SubagentToolCall {
  agentId: string;
  sessionId: string;
  timestamp: string;
  tool: string;
  input: Record<string, unknown>;
  toolUseId?: string; // For linking to tool_result
  fullInput: Record<string, unknown>; // Complete input object (input is truncated for display)
}

export interface SubagentProgress {
  agentId: string;
  sessionId: string;
  timestamp: string;
  progressType: 'query_update' | 'search_results_received' | string;
  query?: string;
  resultCount?: number;
  hookEvent?: string; // e.g., "PostToolUse"
  hookName?: string; // e.g., "PostToolUse:Read"
}

export interface SubagentMessage {
  agentId: string;
  sessionId: string;
  timestamp: string;
  role: 'user' | 'assistant';
  text: string;
}

export interface SubagentTranscriptEntry {
  type: 'user' | 'assistant' | 'progress';
  timestamp: string;
  agentId: string;
  sessionId: string;
  message?: {
    role: string;
    model?: string; // Model used for this message (e.g., "claude-sonnet-4-20250514")
    usage?: {
      input_tokens?: number;
      output_tokens?: number;
    };
    content:
      | string
      | Array<{
          type: 'text' | 'tool_use' | 'tool_result';
          text?: string;
          name?: string;
          id?: string; // tool_use_id for tool_use blocks
          tool_use_id?: string; // tool_use_id for tool_result blocks
          input?: Record<string, unknown>;
          content?: string | Array<{ type: string; text?: string }>; // tool_result content
          is_error?: boolean; // For tool_result errors
        }>;
  };
  data?: {
    type: string;
    query?: string;
    resultCount?: number;
    hookEvent?: string; // e.g., "PostToolUse"
    hookName?: string; // e.g., "PostToolUse:Read"
    tool_name?: string; // Tool name for hook events
  };
}

export interface SubagentToolResult {
  agentId: string;
  sessionId: string;
  timestamp: string;
  toolUseId: string;
  tool?: string; // Tool name (looked up from pending)
  preview: string; // First 500 chars of result
  contentLength: number; // Total length of result
  isError: boolean; // Whether result is an error
}

// ========== Constants ==========

const CLAUDE_PROJECTS_DIR = join(homedir(), '.claude/projects');

// Display/preview length constants
const TEXT_PREVIEW_LENGTH = 200; // Length for text previews in tool results
const USER_TEXT_PREVIEW_LENGTH = 80; // Length for user message previews
const COMMAND_DISPLAY_LENGTH = 60; // Max length for command display

interface TranscriptSource {
  agent: string;
  session: string;
  generation: number;
  position: number;
}

type TranscriptRead = { path: string; generation: number };
type TranscriptReadResult = { position: number; more: boolean };

export interface NativeSubagentBatch extends Readonly<TranscriptReadResult> {
  readonly transcriptBatch: unique symbol;
}

export interface NativeSubagentReadClaim {
  readonly position: number;
  parseLine(line: string): NativeSubagentBatch | null | undefined;
}

interface NativeSubagentPublication {
  agentId: string;
  sessionId: string;
  timestamp?: string;
  openingTitle?: string;
  update?: NativeSubagentRow;
  events: Array<{
    event: 'subagent:tool_call' | 'subagent:tool_result' | 'subagent:message' | 'subagent:progress';
    body: string;
    tool?: string;
  }>;
}

type ReadTranscript = (
  path: string,
  claim: NativeSubagentReadClaim,
  publish: (batch: NativeSubagentBatch) => Promise<void>
) => Promise<TranscriptReadResult>;

const readTranscriptBatch: ReadTranscript = async (_path, claim, publish) => {
  const batch = await nativeOffice().officeReadSubagentTranscript(claim);
  await publish(batch);
  return batch;
};

interface SubagentTranscriptViews {
  history(path: string, limit?: number): Promise<string>;
  parentPath(project: string, session: string): string | undefined;
  files(path: string): Promise<string[]>;
  file(path: string, view: NativeSubagentFileView): Promise<NativeSubagentFileObservation>;
  exists(path: string): Promise<boolean>;
}

export interface SubagentDirectory {
  path: string;
  project: string;
  session: string;
}

interface NativeSubagentRow extends SubagentInfo {
  generation: number;
}

type SubagentRegistration = Pick<SubagentInfo,
  'agentId' | 'sessionId' | 'projectHash' | 'filePath' | 'startedAt' | 'lastActivityAt' | 'fileSize' | 'description'
> & { metadata: boolean };

interface RegisteredSubagent {
  row: NativeSubagentRow;
  updated: boolean;
}

function publicSubagent({ generation: _generation, ...info }: NativeSubagentRow): SubagentInfo {
  return info;
}

interface NativeAgentStop {
  readonly sessionId?: string | null;
  close(): void;
}

interface MonitorPass {
  readonly current: boolean;
  close(): void;
}

interface MonitorRun {
  listen(directories: () => void, liveness: () => void): void;
  scan(): MonitorPass | null | undefined;
  check(): MonitorPass | null | undefined;
}

interface MonitorClock {
  subscribe(run: MonitorRun, directories: () => void, liveness: () => void): void;
  listen(deadline: NativePaneDeadline, elapsed: () => void): void;
}

const nativeClock: MonitorClock = {
  subscribe: (run, directories, liveness) => run.listen(directories, liveness),
  listen: (deadline, elapsed) => deadline.listen(elapsed),
};

interface ProcessCheck {
  readonly processCheck: unique symbol;
  readonly sessionId?: string | null;
}

interface FileCheck {
  readonly path?: string | null;
  checkProcess(now: number, modified?: number): ProcessCheck | null | undefined;
}

interface DirectoryRegistry {
  readonly watched: number;
  watchDirectory(path: string, listener: (change: NativeSubagentDirectoryChange) => void): NativeSubagentDirectoryWatch | null | undefined;
  unwatchDirectory(watch: NativeSubagentDirectoryWatch): void;
  clear(): void;
}

export interface NativeSubagentSources extends DirectoryRegistry {
  readonly running: boolean;
  startMonitor(): MonitorRun | null | undefined;
  livenessChecks(pass: MonitorPass): FileCheck[];
  settleLiveness(check: ProcessCheck, pid?: number): NativeSubagentRow | null | undefined;
  stopAgent(id: string): NativeAgentStop | null | undefined;
  stopSessionAgents(project: string, session: string): NativeAgentStop | null | undefined;
  admitAgentStop(stop: NativeAgentStop, pids: number[]): boolean;
  finishAgentStop(stop: NativeAgentStop, exited: number[]): NativeSubagentRow[] | null | undefined;
  readonly positions: number;
  admitDiscovery(initial: boolean, modified: number, now: number): boolean;
  parentDescription(path: string, agent: string): Promise<string | null | undefined> | null | undefined;
  source(path: string): TranscriptSource | null | undefined;
  current(path: string, generation: number): boolean;
  beginRead(path: string, generation: number): NativeSubagentReadClaim | null | undefined;
  finishRead(claim: NativeSubagentReadClaim, position?: number): boolean | null | undefined;
  observeEntry(batch: NativeSubagentBatch, now: number): NativeSubagentPublication | null | undefined;
  readonly pendingToolCalls: number;
  readonly agentCount: number;
  agent(id: string): NativeSubagentRow | null | undefined;
  agents(): NativeSubagentRow[];
  registerAgent(request: SubagentRegistration): RegisteredSubagent | null | undefined;
  removeAgent(id: string, generation: number): void;
  pruneAgents(now: number): number;
  readonly pendingFiles: number;
  readonly pendingIdle: number;
  scheduleChange(path: string): NativePaneDeadline | null | undefined;
  takeChange(path: string, ticket: number): boolean;
  scheduleIdle(id: string, generation: number): NativePaneDeadline | null | undefined;
  finishIdle(id: string, generation: number, ticket: number): void;
  observeAgentFile(id: string, generation: number, now: number, size: number): NativeSubagentRow | null | undefined;
  describeAgent(id: string, generation: number, description: string): NativeSubagentRow | null | undefined;
}

// ========== SubagentWatcher Class ==========

export class SubagentWatcher extends EventEmitter {
  private nativeSources?: NativeSubagentSources;
  private get directories(): DirectoryRegistry {
    return this.directoryRegistry ?? this.sources;
  }

  private get sources(): NativeSubagentSources {
    return this.nativeSources ??= new (nativeOffice().OfficeSubagentSources)();
  }

  constructor(
    private readonly discoverDirectories: (root: string) => Promise<SubagentDirectory[]> =
      (root) => nativeOffice().officeDiscoverSubagentDirectories(root),
    private readonly readTranscript: ReadTranscript = readTranscriptBatch,
    private readonly transcriptViews: SubagentTranscriptViews = {
      history: (path, limit) => nativeOffice().officeReadSubagentHistory(path, limit),
      parentPath: (project, session) => join(CLAUDE_PROJECTS_DIR, project, `${session}.jsonl`),
      files: (path) => nativeOffice().officeListSubagentFiles(path),
      file: (path, view) => nativeOffice().officeInspectSubagentFile(path, view),
      exists: (path) => nativeOffice().officeInspectSubagentFile(path, 'facts').then(() => true, () => false),
    },
    private readonly scanProcesses: (sessions: string[]) => Promise<NativeSubagentProcess[]> =
      (sessions) => nativeOffice().officeScanSubagentProcesses(sessions),
    private readonly directoryRegistry?: DirectoryRegistry,
    private readonly clock: MonitorClock = nativeClock
  ) {
    super();
    this.setMaxListeners(50);
  }

  /**
   * Extract text from message content, handling both string and array formats.
   * For array content, returns the text from the first 'text' block.
   */
  private extractFirstTextContent(
    content: string | Array<{ type: string; text?: string }> | undefined
  ): string | undefined {
    if (!content) return undefined;
    if (typeof content === 'string') {
      const trimmed = content.trim();
      return trimmed.length > 0 ? trimmed : undefined;
    }
    if (Array.isArray(content)) {
      const firstContent = content[0];
      if (firstContent?.type === 'text' && firstContent.text) {
        const trimmed = firstContent.text.trim();
        return trimmed.length > 0 ? trimmed : undefined;
      }
    }
    return undefined;
  }

  // ========== Public API ==========

  /**
   * Start watching for subagent activity
   */
  start(): void {
    const run = this.sources.startMonitor();
    if (!run) return;
    const scan = () => this.observe(run.scan(), pass => this.scanForSubagents(pass));
    const check = () => this.observe(run.check(), pass => this.checkLiveness(pass));
    try {
      this.clock.subscribe(run, scan, check);
    } catch (error) {
      this.stop();
      throw error;
    }
    scan();
  }

  private observe(pass: MonitorPass | null | undefined, read: (pass: MonitorPass) => Promise<void>): void {
    if (!pass) return;
    void read(pass).catch(error => {
      if (pass.current) this.emit('subagent:error', error);
    }).finally(() => pass.close());
  }

  private async checkLiveness(pass: MonitorPass): Promise<void> {
    const pending: { session: string; check: ProcessCheck }[] = [];
    for (const file of this.sources.livenessChecks(pass)) {
      if (!pass.current) return;
      const path = file.path;
      if (!path) continue;
      const facts = await this.transcriptViews.file(path, 'facts').catch(() => undefined);
      if (!pass.current) return;
      const check = file.checkProcess(Date.now(), facts?.modifiedAt);
      const session = check?.sessionId;
      if (check && session) pending.push({ session, check });
    }
    if (pass.current && pending.length) {
      await this.withProcesses(pending.map(item => item.session), processes => {
        for (const { session, check } of pending) {
          if (!pass.current) return;
          const process = processes.find(entry => entry.matches(session));
          const row = this.sources.settleLiveness(check, process?.pid);
          if (row) this.emit('subagent:completed', publicSubagent(row));
        }
      });
    }
    if (pass.current) this.cleanupStaleAgents();
  }

  private async withProcesses<T>(
    sessions: string[],
    use: (processes: NativeSubagentProcess[]) => T | Promise<T>
  ): Promise<T | undefined> {
    const processes = await this.scanProcesses([...new Set(sessions)]).catch(() => undefined);
    if (!processes) return undefined;
    try {
      return await use(processes);
    } finally {
      for (const process of processes) process.close();
    }
  }

  /**
   * Check if the watcher is currently running
   */
  isRunning(): boolean {
    return this.nativeSources?.running ?? false;
  }

  /**
   * Stop watching and clean up all state
   */
  stop(): void {
    this.nativeSources?.clear();
    this.directoryRegistry?.clear();
  }

  private cleanupStaleAgents(): number {
    return this.sources.pruneAgents(Date.now());
  }

  private removeAgent(info: NativeSubagentRow): void {
    this.sources.removeAgent(info.agentId, info.generation);
  }

  /**
   * Manually trigger cleanup of stale agents.
   * Returns number of agents removed.
   */
  cleanupNow(): number {
    return this.cleanupStaleAgents();
  }

  /**
   * Clear all tracked agents (for manual reset).
   * Returns number of agents cleared.
   */
  clearAll(): number {
    const rows = this.sources.agents();
    for (const row of rows) this.removeAgent(row);
    return rows.length;
  }

  /**
   * Get all known subagents
   */
  getSubagents(): SubagentInfo[] {
    return this.sources.agents().map(publicSubagent);
  }

  /**
   * Get subagents for a specific Reverie session
   * Maps Reverie working directory to Claude's project hash
   */
  getSubagentsForSession(workingDir: string): SubagentInfo[] {
    const projectHash = this.getProjectHash(workingDir);
    return this.sources.agents().filter((info) => info.projectHash === projectHash).map(publicSubagent);
  }

  /**
   * Get a specific subagent's info
   */
  getSubagent(agentId: string): SubagentInfo | undefined {
    const row = this.sources.agent(agentId);
    return row ? publicSubagent(row) : undefined;
  }

  /**
   * Update a subagent's description.
   * Used to set the short description from TaskTracker when available.
   */
  updateDescription(agentId: string, description: string): boolean {
    const current = this.sources.agent(agentId);
    const row = current && this.sources.describeAgent(agentId, current.generation, description);
    if (!row) return false;
    this.emit('subagent:updated', publicSubagent(row));
    return true;
  }

  /**
   * Find sessions whose working directory matches a project hash.
   * Returns the project hash for a given working directory.
   */
  getProjectHashForDir(workingDir: string): string {
    return this.getProjectHash(workingDir);
  }

  /**
   * Get internal statistics for memory monitoring.
   * Returns counts of internal Maps and resources.
   */
  getStats(): {
    agentCount: number;
    fileDebouncerCount: number;
    dirWatcherCount: number;
    idleTimerCount: number;
    pendingToolCallsCount: number;
    knownDirsCount: number;
    filePositionsCount: number;
  } {
    return {
      agentCount: this.sources.agentCount,
      fileDebouncerCount: this.sources.pendingFiles,
      dirWatcherCount: this.directories.watched,
      idleTimerCount: this.sources.pendingIdle,
      pendingToolCallsCount: this.sources.pendingToolCalls,
      knownDirsCount: this.directories.watched,
      filePositionsCount: this.sources.positions,
    };
  }

  /**
   * Get recent subagents (modified within specified minutes)
   */
  getRecentSubagents(minutes: number = 60): SubagentInfo[] {
    const cutoff = Date.now() - minutes * 60 * 1000;
    return this.sources.agents()
      .filter((info) => info.lastActivityAt > cutoff)
      .sort((a, b) => b.lastActivityAt - a.lastActivityAt)
      .map(publicSubagent);
  }

  /**
   * Stop a subagent by its agent ID.
   */
  async killSubagent(agentId: string): Promise<boolean> {
    return this.stopSubagents(this.sources.stopAgent(agentId));
  }

  /**
   * Stop the subagents of the selected session in a shared working directory.
   */
  async killSubagentsForSession(workingDir: string, sessionId: string, requireCurrent: () => void): Promise<void> {
    requireCurrent();
    const project = this.getProjectHash(workingDir);
    await this.stopSubagents(this.sources.stopSessionAgents(project, sessionId), requireCurrent);
  }

  private async stopSubagents(
    stop: NativeAgentStop | null | undefined,
    requireCurrent?: () => void
  ): Promise<boolean> {
    if (!stop) return false;
    try {
      const session = stop.sessionId;
      if (!session) return false;
      const confirmed = await this.withProcesses([session], async processes => {
        const selected = processes.filter(process => process.matches(session));
        requireCurrent?.();
        if (!this.sources.admitAgentStop(stop, selected.map(process => process.pid))) return false;

        const exited = await this.stopProcesses(selected, session, requireCurrent);
        requireCurrent?.();
        const rows = this.sources.finishAgentStop(stop, exited);
        if (!rows) return false;
        for (const row of rows) {
          requireCurrent?.();
          const current = this.sources.agent(row.agentId);
          if (current?.generation !== row.generation || current.status !== 'completed') return false;
          this.emit('subagent:completed', publicSubagent(row));
        }
        return true;
      });
      return confirmed === true;
    } finally {
      stop.close();
    }
  }

  /** Dispatch on the admitted turn. Hold the reservation until every issued
   * stop settles, even if admission is revoked partway through dispatch. */
  private async stopProcesses(
    selected: NativeSubagentProcess[],
    session: string,
    requireCurrent?: () => void
  ): Promise<number[]> {
    const issued: Promise<boolean>[] = [];
    try {
      for (const process of selected) {
        requireCurrent?.();
        issued.push(process.terminate(session));
      }
    } catch (error) {
      await Promise.allSettled(issued);
      throw error;
    }
    const exits = await Promise.allSettled(issued);
    return selected.flatMap((process, index) => {
      const result = exits[index];
      return result?.status === 'fulfilled' && result.value === true ? [process.pid] : [];
    });
  }

  /**
   * Get transcript for a subagent (optionally limited to last N entries)
   */
  async getTranscript(agentId: string, limit?: number): Promise<SubagentTranscriptEntry[]> {
    const info = this.sources.agent(agentId);
    if (!info) return [];

    try {
      const history = await this.transcriptViews.history(info.filePath, limit);
      if (!this.sources.current(info.filePath, info.generation)) return [];
      return JSON.parse(history) as SubagentTranscriptEntry[];
    } catch {
      return [];
    }
  }

  /**
   * Format transcript entries for display
   */
  formatTranscript(entries: SubagentTranscriptEntry[]): string[] {
    const lines: string[] = [];

    for (const entry of entries) {
      if (entry.type === 'progress' && entry.data) {
        lines.push(this.formatProgress(entry));
      } else if (entry.type === 'assistant' && entry.message?.content) {
        // Handle both string and array content formats
        if (typeof entry.message.content === 'string') {
          const text = entry.message.content.trim();
          if (text.length > 0) {
            const preview = text.length > TEXT_PREVIEW_LENGTH ? text.substring(0, TEXT_PREVIEW_LENGTH) + '...' : text;
            lines.push(`${this.formatTime(entry.timestamp)} 💬 ${preview.replace(/\n/g, ' ')}`);
          }
        } else {
          for (const content of entry.message.content) {
            if (content.type === 'tool_use' && content.name) {
              lines.push(this.formatToolCall(entry.timestamp, content.name, content.input || {}));
            } else if (content.type === 'text' && content.text) {
              const text = content.text.trim();
              if (text.length > 0) {
                const preview =
                  text.length > TEXT_PREVIEW_LENGTH ? text.substring(0, TEXT_PREVIEW_LENGTH) + '...' : text;
                lines.push(`${this.formatTime(entry.timestamp)} 💬 ${preview.replace(/\n/g, ' ')}`);
              }
            }
          }
        }
      } else if (entry.type === 'user' && entry.message?.content) {
        // Handle both string and array content formats
        const text = this.extractFirstTextContent(entry.message.content);
        if (text && text.length < 100 && !text.includes('{')) {
          lines.push(`${this.formatTime(entry.timestamp)} 📥 User: ${text.substring(0, USER_TEXT_PREVIEW_LENGTH)}`);
        }
      }
    }

    return lines;
  }

  // ========== Private Methods ==========

  /**
   * Convert working directory to Claude's project hash format
   */
  private getProjectHash(workingDir: string): string {
    return workingDir.replace(/\//g, '-');
  }

  private async resolveDescription(
    { projectHash, sessionId, agentId, filePath }: Pick<SubagentRegistration, 'projectHash' | 'sessionId' | 'agentId' | 'filePath'>,
    current: () => boolean,
    openingTitle?: string
  ): Promise<string | undefined> {
    const path = this.transcriptViews.parentPath(projectHash, sessionId);
    const parent = path && await this.sources.parentDescription(path, agentId);
    if (!current()) return;
    if (parent) return parent;
    if (openingTitle !== undefined) return openingTitle;
    try {
      const { text } = await this.transcriptViews.file(filePath, 'opening');
      return text ? nativeOffice().officeSubagentPromptTitle(text) : undefined;
    } catch {
      return undefined;
    }
  }

  /** Attach to the flat and workflow directories selected by the native scan. */
  private async scanForSubagents(scan: MonitorPass): Promise<void> {
    for (const source of await this.discoverDirectories(CLAUDE_PROJECTS_DIR)) {
      if (!scan.current) return;
      await this.watchSubagentDir(source, scan);
    }
  }

  /**
   * Subscribe before listing, so a transcript created during discovery is observed.
   */
  private async watchSubagentDir(source: SubagentDirectory, scan: MonitorPass): Promise<void> {
    const { path } = source;
    if (!scan.current) return;
    const registry = this.directories;
    let watch: NativeSubagentDirectoryWatch | null | undefined;
    const current = () => watch?.current === true;
    try {
      watch = registry.watchDirectory(path, (change) => {
        if (!watch?.current) return;
        if (change.error || change.rescan) {
          registry.unwatchDirectory(watch);
          if (change.error) this.emit('subagent:error', new Error(change.error));
          return;
        }
        for (const file of change.files) this.queueDirectoryChange(source, file, current);
      });
      if (!watch) return;

      for (const file of await this.transcriptViews.files(path)) {
        if (!current() || !scan.current) return;
        await this.observeFile(source, file, current, true);
      }
    } catch {
      if (watch) registry.unwatchDirectory(watch);
    }
  }

  private queueDirectoryChange(source: SubagentDirectory, file: string, current: () => boolean): void {
    if (!nativeOffice().officeSubagentFile(file)) return;
    const path = join(source.path, file);
    const deadline = this.sources.scheduleChange(path);
    if (!deadline) return;
    this.clock.listen(deadline, () => {
      if (!this.sources.takeChange(path, deadline.id) || !current()) return;
      this.observeFile(source, file, current, false).catch(() => {});
    });
  }

  /**
   * Handle a file content change for an already-registered agent file.
   * Tails from last known position, updates info, retries description if missing.
   */
  private async handleFileChange(filePath: string): Promise<void> {
    const context = this.sources.source(filePath);
    if (!context) return;

    const agentId = context.agent;
    await this.tailFile({ path: filePath, generation: context.generation });
    if (!this.sources.current(filePath, context.generation)) return;

    let info = this.sources.agent(agentId);
    if (!info || info.generation !== context.generation) return;
    try {
      const newStat = await this.transcriptViews.file(filePath, 'facts');
      const updated = this.sources.observeAgentFile(agentId, context.generation, Date.now(), newStat.size);
      if (!updated) return;
      info = updated;
    } catch {
      if (!this.sources.current(filePath, context.generation)) return;
    }

    if (!info.description) {
      const description = await this.resolveDescription(info, () => this.sources.current(filePath, context.generation));
      if (!this.sources.current(filePath, context.generation)) return;
      if (this.updateObservedDescription(info, description)) return;
    }
    this.resetIdleTimer(info);
  }

  /** Sidecars can appear first. Prefer their sibling transcript when it already exists. */
  private async observeFile(
    directory: SubagentDirectory, file: string, current: () => boolean, initial: boolean
  ): Promise<void> {
    const source = nativeOffice().officeSubagentFile(file);
    if (!source) return;
    const { project: projectHash, session: sessionId } = directory;
    const { id: agentId, metadata } = source;
    const filePath = join(directory.path, file);
    if (this.sources.source(filePath)) {
      if (!metadata) await this.handleFileChange(filePath);
      return;
    }
    if (metadata) {
      if (this.sources.agent(agentId)) return;
      const sibling = `agent-${agentId}.jsonl`;
      const exists = await this.transcriptViews.exists(join(directory.path, sibling));
      if (!current()) return;
      if (exists) return this.observeFile(directory, sibling, current, initial);
    }

    let facts;
    try {
      facts = await this.transcriptViews.file(filePath, metadata ? 'sidecar' : 'facts');
    } catch {
      return; // Removed between discovery and inspection.
    }
    if (!current() || !this.sources.admitDiscovery(initial, facts.modifiedAt, Date.now())) return;
    const subject = { agentId, sessionId, projectHash, filePath };
    const description = metadata ? facts.text ?? undefined : await this.resolveDescription(subject, current);
    if (!current()) return;
    const registered = this.sources.registerAgent({
      ...subject,
      metadata,
      startedAt: new Date(facts.bornAt).toISOString(),
      lastActivityAt: facts.modifiedAt,
      fileSize: facts.size,
      description,
    });
    if (!registered) return;
    this.publishRegistration(registered);
    if (metadata || !current()) return;
    this.tailFile({ path: filePath, generation: registered.row.generation })
      .catch((err) => {
        console.warn(`[SubagentWatcher] Failed to read initial content for ${agentId}:`, err);
      });
  }

  private publishRegistration({ row, updated }: RegisteredSubagent): void {
    this.resetIdleTimer(row);
    this.emit(updated ? 'subagent:updated' : 'subagent:discovered', publicSubagent(row));
  }

  private async tailFile(scope: TranscriptRead): Promise<void> {
    const { path, generation } = scope;
    let again: boolean;
    do {
      const claim = this.sources.beginRead(path, generation);
      if (!claim) return;
      let batch: TranscriptReadResult | undefined;
      try {
        batch = await this.readTranscript(path, claim, (entries) => this.publishTranscriptBatch(scope, entries));
      } finally {
        const changed = this.sources.finishRead(claim, batch?.position);
        again = changed != null && (changed || batch?.more === true);
      }
    } while (again);
  }

  private async publishTranscriptBatch(scope: TranscriptRead, batch: NativeSubagentBatch): Promise<void> {
    // A description lookup may suspend. Drain this reader in order, rechecking
    // registration after each lookup and any listener that can retire the agent.
    for (;;) {
      const next = this.sources.observeEntry(batch, Date.now());
      if (!next) return;
      try {
        if (next.update) this.emit('subagent:updated', publicSubagent(next.update));
        if (next.openingTitle !== undefined && await this.resolveOpening(scope, next)) return;
        const { agentId, sessionId, timestamp } = next;
        for (const { event, body, tool } of next.events) {
          if (!this.sources.current(scope.path, scope.generation)) return;
          const payload = JSON.parse(body);
          if (tool !== undefined) payload.tool = tool;
          this.emit(event, { ...payload, agentId, sessionId, timestamp });
        }
      } catch {
        // A failed listener must not force a replay of previously delivered entries.
      }
    }
  }

  private async resolveOpening(scope: TranscriptRead, entry: NativeSubagentPublication): Promise<boolean> {
    const agent = this.sources.agent(entry.agentId);
    if (!agent || agent.generation !== scope.generation) return true;
    const description = await this.resolveDescription(
      agent, () => this.sources.current(scope.path, scope.generation), entry.openingTitle
    );
    return !this.sources.current(scope.path, scope.generation) || this.updateObservedDescription(agent, description);
  }

  private updateObservedDescription(agent: NativeSubagentRow, description: string | undefined): boolean {
    if (!description) return false;
    const updated = this.sources.describeAgent(agent.agentId, agent.generation, description);
    if (!updated) return true;
    this.emit('subagent:updated', publicSubagent(updated));
    return false;
  }

  /**
   * Reset idle timer for an agent
   */
  private resetIdleTimer({ agentId, generation }: NativeSubagentRow): void {
    const deadline = this.sources.scheduleIdle(agentId, generation);
    if (deadline) this.clock.listen(deadline, () => this.sources.finishIdle(agentId, generation, deadline.id));
  }

  /**
   * Format a tool call for display
   */
  private formatToolCall(timestamp: string, name: string, input: Record<string, unknown>): string {
    const icons: Record<string, string> = {
      WebSearch: '🔍',
      WebFetch: '🌐',
      Read: '📖',
      Write: '📝',
      Edit: '✏️',
      Bash: '💻',
      Glob: '📁',
      Grep: '🔎',
      Task: '🤖',
    };

    const icon = icons[name] || '🔧';
    let details = '';

    if (name === 'WebSearch' && input.query) {
      details = `"${input.query}"`;
    } else if (name === 'WebFetch' && input.url) {
      details = input.url as string;
    } else if (name === 'Read' && input.file_path) {
      details = input.file_path as string;
    } else if ((name === 'Write' || name === 'Edit') && input.file_path) {
      details = input.file_path as string;
    } else if (name === 'Bash' && input.command) {
      const cmd = input.command as string;
      details = cmd.length > COMMAND_DISPLAY_LENGTH ? cmd.substring(0, COMMAND_DISPLAY_LENGTH) + '...' : cmd;
    } else if (name === 'Glob' && input.pattern) {
      details = input.pattern as string;
    } else if (name === 'Grep' && input.pattern) {
      details = input.pattern as string;
    } else if (name === 'Task' && input.description) {
      details = input.description as string;
    }

    return `${this.formatTime(timestamp)} ${icon} ${name}: ${details}`;
  }

  /**
   * Format a progress event for display
   */
  private formatProgress(entry: SubagentTranscriptEntry): string {
    const data = entry.data!;
    if (data.type === 'query_update') {
      return `${this.formatTime(entry.timestamp)} ⟳ Searching: "${data.query}"`;
    } else if (data.type === 'search_results_received') {
      return `${this.formatTime(entry.timestamp)} ✓ Got ${data.resultCount} results`;
    }
    return `${this.formatTime(entry.timestamp)} Progress: ${data.type}`;
  }

  /**
   * Format timestamp for display
   */
  private formatTime(timestamp: string): string {
    return new Date(timestamp).toLocaleTimeString();
  }
}

// Export singleton instance
export const subagentWatcher = new SubagentWatcher();
