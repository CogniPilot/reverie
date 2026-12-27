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
 * Parses JSONL entries: user/assistant messages, tool_use/tool_result blocks, progress events.
 * Tracks per-agent: status, token counts, model, description, tool call count, liveness (PID).
 *
 * @dependencies Native subagent sources and roster, CleanupManager, KeyedDebouncer
 * @consumedby web/server (SSE broadcast), session (subagent-session correlation)
 * @emits subagent:discovered, subagent:updated, subagent:tool_call, subagent:tool_result,
 *   subagent:progress, subagent:message, subagent:completed
 *
 * @module subagent-watcher
 */

import { EventEmitter } from 'node:events';
import { homedir } from 'node:os';
import { join, basename, dirname } from 'node:path';
import { CleanupManager, KeyedDebouncer } from './utils/index.js';
import {
  nativeOffice,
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
const IDLE_TIMEOUT_MS = 30000; // Consider agent idle after 30s of no activity
const POLL_INTERVAL_MS = 1000; // Base poll interval (lightweight checks)
const FULL_SCAN_EVERY_N_POLLS = 5; // Full directory traversal every 5th poll (5s)
const LIVENESS_CHECK_MS = 10000; // Check if subagent processes are still alive every 10s
const FILE_ALIVE_THRESHOLD_MS = 30000; // File mtime within 30s = agent alive (primary check)
const STARTUP_MAX_FILE_AGE_MS = 4 * 60 * 60 * 1000; // Only load files modified in last 4 hours on startup

// Internal Claude Code agent patterns to filter out (not real user-initiated subagents)
const INTERNAL_AGENT_PATTERNS = [
  /^\[?SUGGESTION MODE/i, // Claude Code's internal suggestion mode
  /^Suggest what user might/i, // Suggestion mode prompt variant
  /aprompt/i, // Internal prompt agent (anywhere in string)
  /^a\s?prompt/i, // Variants of internal prompt agent
  /^prompt$/i, // Just "prompt"
];

// Minimum description length - very short descriptions are likely internal or malformed
const MIN_DESCRIPTION_LENGTH = 5;

// Display/preview length constants
const TEXT_PREVIEW_LENGTH = 200; // Length for text previews in tool results
const USER_TEXT_PREVIEW_LENGTH = 80; // Length for user message previews
const SMART_TITLE_MAX_LENGTH = 45; // Max length for smart title extraction
const MESSAGE_TEXT_LIMIT = 500; // Max length for message text content
const COMMAND_DISPLAY_LENGTH = 60; // Max length for command display
const INPUT_TRUNCATE_LENGTH = 100; // Max length for input value truncation
const FILE_CONTENT_DEBOUNCE_MS = 100; // Debounce delay for file content updates

interface TranscriptSource {
  agent: string;
  session: string;
  generation: number;
  position: number;
}

type TranscriptRead = Omit<TranscriptSource, 'position'> & { path: string };
type TranscriptReadResult = { position: number; more: boolean };
type ReadTranscript = (
  path: string,
  position: number,
  record: (line: string) => void
) => Promise<TranscriptReadResult>;

const readTranscriptBatch: ReadTranscript = async (path, position, record) => {
  const batch = await nativeOffice().officeReadSubagentTranscript(path, position);
  for (const line of batch.lines) record(line);
  return { position: batch.position, more: batch.more };
};

interface SubagentTranscriptViews {
  history(path: string, limit?: number): Promise<string>;
  parentDescriptions(path: string): Promise<Array<{ agent: string; description: string }>>;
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
  retired: NativeSubagentRow[];
}

function publicSubagent({ generation: _generation, ...info }: NativeSubagentRow): SubagentInfo {
  return info;
}

interface NativeAgentStop {
  readonly sessionId?: string | null;
  close(): void;
}

export interface NativeSubagentSources {
  stopAgent(id: string): NativeAgentStop | null | undefined;
  stopSessionAgents(project: string, session: string): NativeAgentStop | null | undefined;
  admitAgentStop(stop: NativeAgentStop, pids: number[]): boolean;
  finishAgentStop(stop: NativeAgentStop, exited: number[]): NativeSubagentRow[] | null | undefined;
  readonly watched: number;
  readonly positions: number;
  watch(directory: string): boolean;
  unwatch(directory: string): void;
  source(path: string): TranscriptSource | null | undefined;
  current(path: string, generation: number): boolean;
  beginRead(path: string, generation: number): { ticket: number; position: number } | null | undefined;
  finishRead(path: string, generation: number, ticket: number, position?: number): boolean | null | undefined;
  recordToolCall(path: string, generation: number, id: string, name: string, now: number): void;
  takeToolCall(path: string, generation: number, id: string): string | null | undefined;
  readonly pendingToolCalls: number;
  readonly agentCount: number;
  agent(id: string): NativeSubagentRow | null | undefined;
  agents(): NativeSubagentRow[];
  registerAgent(request: SubagentRegistration): RegisteredSubagent | null | undefined;
  removeAgent(id: string, generation: number): NativeSubagentRow | null | undefined;
  pruneAgents(now: number): NativeSubagentRow[];
  agentActive(id: string, generation: number): boolean;
  completeAgent(id: string, generation: number): NativeSubagentRow | null | undefined;
  observeAgentPid(id: string, generation: number, pid: number): void;
  observeAgentFile(id: string, generation: number, now: number, size: number): NativeSubagentRow | null | undefined;
  idleAgent(id: string, generation: number): void;
  describeAgent(id: string, generation: number, description: string): NativeSubagentRow | null | undefined;
  observeAgentModel(id: string, generation: number, model: string): NativeSubagentRow | null | undefined;
  observeAgentUsage(id: string, generation: number, input?: number, output?: number): void;
  countAgentEntry(id: string, generation: number): void;
  countAgentToolCall(id: string, generation: number): void;
  clear(): void;
}

// ========== SubagentWatcher Class ==========

export class SubagentWatcher extends EventEmitter {
  private nativeSources?: NativeSubagentSources;
  private dirWatchers = new Map<string, NativeSubagentDirectoryWatch>();
  // Per-file debouncer for directory watcher (replaces per-file FSWatchers)
  private fileDeb = new KeyedDebouncer(FILE_CONTENT_DEBOUNCE_MS);
  private idleDeb = new KeyedDebouncer(IDLE_TIMEOUT_MS);
  private cleanup = new CleanupManager();
  private _isRunning = false;
  private directoryScan?: symbol;
  // Guard to prevent concurrent liveness checks (prevents duplicate completed events)
  private _isCheckingLiveness = false;
  // Counter for throttling full directory scans (only scan every FULL_SCAN_EVERY_N_POLLS)
  private _pollCount = 0;
  // Short-lived cache for parsed parent transcript descriptions (TTL: 5s)
  // Key: "{projectHash}/{sessionId}", Value: { descriptions: Map<agentId, description>, timestamp }
  private parentDescriptionCache = new Map<string, { descriptions: Map<string, string>; timestamp: number }>();
  private get sources(): NativeSubagentSources {
    return this.nativeSources ??= new (nativeOffice().OfficeSubagentSources)();
  }

  constructor(
    private readonly discoverDirectories: (root: string) => Promise<SubagentDirectory[]> =
      (root) => nativeOffice().officeDiscoverSubagentDirectories(root),
    private readonly readTranscript: ReadTranscript = readTranscriptBatch,
    private readonly transcriptViews: SubagentTranscriptViews = {
      history: (path, limit) => nativeOffice().officeReadSubagentHistory(path, limit),
      parentDescriptions: (path) => nativeOffice().officeReadSubagentParentDescriptions(path),
      files: (path) => nativeOffice().officeListSubagentFiles(path),
      file: (path, view) => nativeOffice().officeInspectSubagentFile(path, view),
      exists: (path) => nativeOffice().officeInspectSubagentFile(path, 'facts').then(() => true, () => false),
    },
    private readonly scanProcesses: (sessions: string[]) => Promise<NativeSubagentProcess[]> =
      (sessions) => nativeOffice().officeScanSubagentProcesses(sessions),
    private readonly watchDirectory: (
      path: string, listener: (change: NativeSubagentDirectoryChange) => void
    ) => NativeSubagentDirectoryWatch = (path, listener) => nativeOffice().officeWatchSubagentDirectory(path, listener)
  ) {
    super();
    this.setMaxListeners(50);
  }

  /**
   * Check if a description matches internal Claude Code agent patterns.
   * These are not real user-initiated subagents and should be filtered out.
   * Also filters out very short descriptions that are likely internal or malformed.
   */
  private isInternalAgent(description: string | undefined): boolean {
    if (!description) return false;
    // Filter out very short descriptions (likely internal or malformed)
    if (description.length < MIN_DESCRIPTION_LENGTH) return true;
    return INTERNAL_AGENT_PATTERNS.some((pattern) => pattern.test(description));
  }

  private markSubagentAsCompleted(info: NativeSubagentRow): void {
    const row = this.sources.completeAgent(info.agentId, info.generation);
    if (row) this.emit('subagent:completed', publicSubagent(row));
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

  /**
   * Process a tool_result content block: look up pending tool call, emit tool_result event.
   */
  private emitToolResult(
    content: { tool_use_id: string; content?: string | Array<{ type: string; text?: string }>; is_error?: boolean },
    scope: TranscriptRead,
    timestamp: string
  ): void {
    const resultContent = this.extractToolResultContent(content.content);
    const toolName = this.sources.takeToolCall(scope.path, scope.generation, content.tool_use_id) ?? undefined;

    const toolResult: SubagentToolResult = {
      agentId: scope.agent,
      sessionId: scope.session,
      timestamp,
      toolUseId: content.tool_use_id,
      tool: toolName,
      preview: resultContent.substring(0, MESSAGE_TEXT_LIMIT),
      contentLength: resultContent.length,
      isError: content.is_error || false,
    };
    this.emit('subagent:tool_result', toolResult);
  }

  // ========== Public API ==========

  /**
   * Start watching for subagent activity
   */
  start(): void {
    if (this._isRunning) return;
    this._isRunning = true;

    // Initial scan (always runs immediately)
    this._pollCount = 0;
    this.scanForSubagents().catch((err) => this.emit('subagent:error', err as Error));

    // Periodic scan for new subagent directories
    // Full directory traversal only every FULL_SCAN_EVERY_N_POLLS polls (~5s)
    // Native subscriptions handle known directories between full scans.
    this.cleanup.setInterval(
      () => {
        this._pollCount++;
        if (this._pollCount % FULL_SCAN_EVERY_N_POLLS === 0) {
          this.scanForSubagents().catch((err) => this.emit('subagent:error', err as Error));
        }
      },
      POLL_INTERVAL_MS,
      { description: 'subagent directory poll' }
    );

    // Periodic liveness check for active subagents
    this.startLivenessChecker();
  }

  /**
   * Start periodic liveness checker
   * Detects when subagent processes have exited but status is still active/idle.
   *
   * Use recent transcript writes first and batch the remaining process observations.
   */
  private startLivenessChecker(): void {
    this.cleanup.setInterval(
      async () => {
        // Guard: prevent concurrent liveness checks (avoids duplicate completed events)
        if (this._isCheckingLiveness) return;
        this._isCheckingLiveness = true;

        try {
          const needsFullScan: NativeSubagentRow[] = [];

          for (const info of this.sources.agents()) {
            if (info.status !== 'active' && info.status !== 'idle') continue;
            if (!(await this.checkSubagentFileAlive(info))) needsFullScan.push(info);
          }

          if (needsFullScan.length > 0) {
            await this.withProcesses(needsFullScan.map(info => info.sessionId), (processes) => {
              for (const info of needsFullScan) {
                if (!this.agentStillActive(info)) continue;
                const current = processes.find((process) => process.matches(info.sessionId));
                if (current) this.sources.observeAgentPid(info.agentId, info.generation, current.pid);
                else this.markSubagentAsCompleted(info);
              }
            });
          }

          // Retire agents and pending tool calls that exceeded native retention.
          this.cleanupStaleAgents();
        } finally {
          this._isCheckingLiveness = false;
        }
      },
      LIVENESS_CHECK_MS,
      { description: 'subagent liveness check' }
    );
  }

  private agentStillActive(info: NativeSubagentRow): boolean {
    return this.sources.agentActive(info.agentId, info.generation);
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
   * Check if a subagent's transcript file was recently modified.
   * Primary liveness signal — transcript files are written to continuously while agent is active.
   */
  private async checkSubagentFileAlive(info: SubagentInfo): Promise<boolean> {
    try {
      const file = await this.transcriptViews.file(info.filePath, 'facts');
      return Date.now() - file.modifiedAt < FILE_ALIVE_THRESHOLD_MS;
    } catch {
      return false;
    }
  }

  /**
   * Check if the watcher is currently running
   */
  isRunning(): boolean {
    return this._isRunning;
  }

  /**
   * Stop watching and clean up all state
   */
  stop(): void {
    this._isRunning = false;
    this.directoryScan = undefined;

    // Dispose poll and liveness intervals, then re-create for potential restart
    this.cleanup.dispose();
    this.cleanup = new CleanupManager();

    // Clear file debouncers
    this.fileDeb.dispose();
    this.nativeSources?.clear();

    for (const watcher of this.dirWatchers.values()) {
      watcher.close();
    }
    this.dirWatchers.clear();

    this.idleDeb.dispose();

    // Clear all state for clean restart
    this.parentDescriptionCache.clear();
    this._pollCount = 0;
  }

  private cleanupStaleAgents(): number {
    const retired = this.sources.pruneAgents(Date.now());
    for (const row of retired) this.cancelAgentCallbacks(row);
    return retired.length;
  }

  private removeAgent(info: NativeSubagentRow): void {
    const retired = this.sources.removeAgent(info.agentId, info.generation);
    if (retired) this.cancelAgentCallbacks(retired);
  }

  private cancelAgentCallbacks(info: NativeSubagentRow): void {
    this.fileDeb.cancelKey(info.filePath);
    this.idleDeb.cancelKey(info.agentId);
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
      fileDebouncerCount: this.fileDeb.size,
      dirWatcherCount: this.dirWatchers.size,
      idleTimerCount: this.idleDeb.size,
      pendingToolCallsCount: this.sources.pendingToolCalls,
      knownDirsCount: this.sources.watched,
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
      return JSON.parse(await this.transcriptViews.history(info.filePath, limit)) as SubagentTranscriptEntry[];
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

  /**
   * Extract a smart, concise title from a task prompt
   * Aims for ~40-50 chars that convey what the agent is doing
   */
  private extractSmartTitle(text: string): string {
    const MAX_LEN = SMART_TITLE_MAX_LENGTH;

    // Get first line/sentence
    const title = text.split('\n')[0].trim();

    // If already short enough, use it
    if (title.length <= MAX_LEN) {
      return title.replace(/[.!?,\s]+$/, '');
    }

    // Remove common filler phrases to condense
    const fillers = [
      /^(please |i need you to |i want you to |can you |could you )/i,
      / (the|a|an) /gi,
      / (in|at|on|to|for|of|with|from|by) the /gi,
      / (including|related to|regarding|about) /gi,
      /[""]/g,
      / +/g, // multiple spaces to single
    ];

    let condensed = title;
    for (const filler of fillers) {
      condensed = condensed.replace(filler, (match) => {
        // Keep single space for word boundaries
        if (match.trim() === '') return ' ';
        if (/^(the|a|an)$/i.test(match.trim())) return ' ';
        if (/including|related to|regarding|about/i.test(match)) return ': ';
        return ' ';
      });
    }
    condensed = condensed.replace(/ +/g, ' ').trim();

    // If condensed version is short enough, use it
    if (condensed.length <= MAX_LEN) {
      return condensed.replace(/[.!?,:\s]+$/, '');
    }

    // Try to cut at a natural boundary (colon, dash, comma)
    const boundaryMatch = condensed.substring(0, MAX_LEN + 5).match(/^(.{20,}?)[:\-,]/);
    if (boundaryMatch && boundaryMatch[1].length <= MAX_LEN) {
      return boundaryMatch[1].trim();
    }

    // Last resort: truncate at word boundary
    const truncated = condensed.substring(0, MAX_LEN);
    const lastSpace = truncated.lastIndexOf(' ');
    if (lastSpace > 20) {
      return truncated.substring(0, lastSpace).replace(/[.!?,:\s]+$/, '');
    }

    return truncated.replace(/[.!?,:\s]+$/, '');
  }

  private async _resolveDescription(
    projectHash: string,
    sessionId: string,
    agentId: string,
    filePath: string,
    fallbackText?: string
  ): Promise<string | undefined> {
    // First try parent transcript (most reliable)
    const fromParent = await this.extractDescriptionFromParentTranscript(projectHash, sessionId, agentId);
    if (fromParent) return fromParent;

    // Fallback: inline text (from processEntry) or file extraction
    if (fallbackText) {
      return this.extractSmartTitle(fallbackText);
    }
    return this.extractDescriptionFromFile(filePath);
  }

  /**
   * Extract the short description from the parent session's transcript.
   * This is the most reliable method because it reads the actual Task tool result
   * that spawned this agent, which contains the description directly.
   *
   * The parent transcript contains a 'user' entry with toolUseResult that has:
   * - agentId: the spawned agent's ID
   * - description: the Task description parameter
   *
   * We look for this format:
   * { "type": "user", "toolUseResult": { "agentId": "xxx", "description": "..." } }
   */
  private async extractDescriptionFromParentTranscript(
    projectHash: string,
    sessionId: string,
    agentId: string
  ): Promise<string | undefined> {
    const cacheKey = `${projectHash}/${sessionId}`;
    const CACHE_TTL_MS = 5000;

    // Check cache first (covers burst of simultaneous agent discoveries)
    const cached = this.parentDescriptionCache.get(cacheKey);
    if (cached && Date.now() - cached.timestamp < CACHE_TTL_MS) {
      return cached.descriptions.get(agentId);
    }

    try {
      const transcriptPath = join(CLAUDE_PROJECTS_DIR, projectHash, `${sessionId}.jsonl`);
      const found = await this.transcriptViews.parentDescriptions(transcriptPath);
      const descriptions = new Map(found.map(({ agent, description }) => [agent, description]));
      this.parentDescriptionCache.set(cacheKey, { descriptions, timestamp: Date.now() });
      return descriptions.get(agentId);
    } catch {
      // Failed to read transcript
    }
    return undefined;
  }

  /**
   * Read the first user text selected by the native transcript view.
   */
  private async extractDescriptionFromFile(filePath: string): Promise<string | undefined> {
    try {
      const { text } = await this.transcriptViews.file(filePath, 'opening');
      return text ? this.extractSmartTitle(text) : undefined;
    } catch {
      return undefined;
    }
  }

  /** Attach to the flat and workflow directories selected by the native scan. */
  private async scanForSubagents(): Promise<void> {
    if (!this._isRunning || this.directoryScan) return;
    const scan = this.directoryScan = Symbol();
    try {
      for (const source of await this.discoverDirectories(CLAUDE_PROJECTS_DIR)) {
        if (this.directoryScan !== scan) return;
        await this.watchSubagentDir(source, scan);
      }
    } finally {
      if (this.directoryScan === scan) this.directoryScan = undefined;
    }
  }

  /**
   * Subscribe before listing, so a transcript created during discovery is observed.
   */
  private async watchSubagentDir(source: SubagentDirectory, scan: symbol): Promise<void> {
    const { path } = source;
    if (this.directoryScan !== scan || !this.sources.watch(path)) return;

    let watcher: NativeSubagentDirectoryWatch | undefined;
    const current = () => watcher !== undefined && this.dirWatchers.get(path) === watcher;
    const close = () => {
      this.dirWatchers.delete(path);
      this.sources.unwatch(path);
      watcher?.close();
    };
    try {
      watcher = this.watchDirectory(path, (change) => {
        if (!current()) return;
        if (change.error || change.rescan) {
          close();
          if (change.error) this.emit('subagent:error', new Error(change.error));
          return;
        }
        for (const file of change.files) this.queueDirectoryChange(source, file, current);
      });
      this.dirWatchers.set(path, watcher);

      for (const file of await this.transcriptViews.files(path)) {
        if (!current() || this.directoryScan !== scan) return;
        const kind = nativeOffice().officeSubagentFile(file);
        if (!kind) continue;
        const filePath = join(path, file);
        if (kind.metadata) {
          await this.registerAgentMeta(filePath, source, current, true);
        } else if (this.sources.source(filePath)) {
          await this.handleFileChange(filePath);
        } else {
          await this.registerAgentFile(filePath, source, current, true);
        }
      }
    } catch {
      if (current() || watcher === undefined) close();
    }
  }

  private queueDirectoryChange(source: SubagentDirectory, file: string, current: () => boolean): void {
    const kind = nativeOffice().officeSubagentFile(file);
    if (!kind) return;
    const path = join(source.path, file);
    this.fileDeb.schedule(path, () => {
      if (!current()) return;
      if (kind.metadata) {
        if (!this.sources.source(path)) this.registerAgentMeta(path, source, current).catch(() => {});
      } else if (this.sources.source(path)) {
        this.handleFileChange(path).catch(() => {});
      } else {
        this.registerAgentFile(path, source, current).catch(() => {});
      }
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
    await this.tailFile({ path: filePath, agent: agentId, session: context.session, generation: context.generation });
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
      const description = await this._resolveDescription(info.projectHash, info.sessionId, agentId, filePath);
      if (!this.sources.current(filePath, context.generation)) return;
      if (this.updateObservedDescription(info, description)) return;
    }
    this.resetIdleTimer(info);
  }

  /**
   * Register a specific agent transcript file (discovery + initial read).
   * Does NOT create a per-file watcher — the directory watcher handles changes.
   * @param filePath Path to the agent transcript file
   * @param directory Original Claude project and session directory
   * @param current Whether that directory subscription is still installed
   * @param isInitialScan If true, skip files older than STARTUP_MAX_FILE_AGE_MS
   */
  private async registerAgentFile(
    filePath: string,
    directory: SubagentDirectory,
    current: () => boolean,
    isInitialScan: boolean = false
  ): Promise<void> {
    const { project: projectHash, session: sessionId } = directory;
    if (this.sources.source(filePath)) return;
    const source = nativeOffice().officeSubagentFile(basename(filePath));
    if (!source || source.metadata) return;
    const agentId = source.id;

    // Initial info - handle race condition where file may be deleted between discovery and stat
    let fileStat;
    try {
      fileStat = await this.transcriptViews.file(filePath, 'facts');
    } catch {
      // File was deleted between discovery and stat - skip this agent
      return;
    }

    // On initial scan, skip old files to avoid loading stale historical data
    if (isInitialScan) {
      const fileAge = Date.now() - fileStat.modifiedAt;
      if (fileAge > STARTUP_MAX_FILE_AGE_MS) {
        return; // Skip old files on startup
      }
    }

    // Extract description - prefer reading from parent transcript (most reliable)
    const description = await this._resolveDescription(projectHash, sessionId, agentId, filePath);

    // Skip internal Claude Code agents (e.g., suggestion mode) - not real subagents
    if (this.isInternalAgent(description)) {
      return;
    }

    const info: SubagentRegistration = {
      agentId,
      sessionId,
      projectHash,
      filePath,
      startedAt: new Date(fileStat.bornAt).toISOString(),
      lastActivityAt: fileStat.modifiedAt,
      fileSize: fileStat.size,
      description,
      metadata: false,
    };

    if (!current()) return;
    const registered = this.sources.registerAgent(info);
    if (!registered) return;
    this.publishRegistration(registered);

    // Read existing content
    this.tailFile({ path: filePath, agent: agentId, session: sessionId, generation: registered.row.generation })
      .catch((err) => {
        // Log but don't throw - non-critical background operation
        console.warn(`[SubagentWatcher] Failed to read initial content for ${agentId}:`, err);
      });
  }

  /**
   * Register a subagent discovered via its `agent-{id}.meta.json` sidecar.
   *
   * As of the 2026-06 Claude Code format change, TUI Task subagents write the
   * `agent-{id}.meta.json` sidecar (`{ agentType, description, toolUseId }`) at
   * spawn, a beat *before* the `agent-{id}.jsonl` transcript appears in the same
   * dir. The legacy `.jsonl`-only discovery saw nothing in that window ("0
   * tracked"); this surfaces the agent from the sidecar immediately. The
   * transcript then lands within ~1s at the standard path and grows incrementally
   * (empirically verified — it is fully tailable, NOT a dead end), so:
   *   - if the `.jsonl` already exists, defer to registerAgentFile (richer); else
   *   - register meta-only now, and when the sibling `.jsonl` arrives the dir
   *     watcher routes it to registerAgentFile, which detects the prior meta-only
   *     entry and *upgrades* it in place (re-points filePath, starts tailing).
   *
   * Edge case: if the transcript never materializes (e.g. an agent that dies
   * before writing one), the agent stays meta-only — no live feed, status ages
   * out via the idle timer / stale cleanup.
   */
  private async registerAgentMeta(
    metaPath: string,
    directory: SubagentDirectory,
    current: () => boolean,
    isInitialScan: boolean = false
  ): Promise<void> {
    const { project: projectHash, session: sessionId } = directory;
    if (this.sources.source(metaPath)) return;
    const source = nativeOffice().officeSubagentFile(basename(metaPath));
    if (!source?.metadata) return;
    const agentId = source.id;
    if (this.sources.agent(agentId)) return;

    // Prefer a real transcript if one was written alongside the sidecar.
    const jsonlPath = join(dirname(metaPath), `agent-${agentId}.jsonl`);
    if (await this.transcriptViews.exists(jsonlPath)) {
      await this.registerAgentFile(jsonlPath, directory, current, isInitialScan);
      return;
    }

    let fileStat;
    try {
      fileStat = await this.transcriptViews.file(metaPath, 'sidecar');
    } catch {
      return; // deleted between discovery and stat
    }
    if (isInitialScan && Date.now() - fileStat.modifiedAt > STARTUP_MAX_FILE_AGE_MS) {
      return; // skip stale historical agents on startup
    }

    const description = fileStat.text ?? undefined;
    if (this.isInternalAgent(description)) return;

    const info: SubagentRegistration = {
      agentId,
      sessionId,
      projectHash,
      filePath: metaPath,
      startedAt: new Date(fileStat.bornAt).toISOString(),
      lastActivityAt: fileStat.modifiedAt,
      fileSize: fileStat.size,
      description,
      metadata: true,
    };

    if (!current()) return;
    const registered = this.sources.registerAgent(info);
    if (registered) this.publishRegistration(registered);
  }

  private publishRegistration({ row, updated, retired }: RegisteredSubagent): void {
    for (const previous of retired) this.cancelAgentCallbacks(previous);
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
        batch = await this.readTranscript(path, claim.position, (line) => this.publishTranscriptLine(scope, line));
      } finally {
        const changed = this.sources.finishRead(path, generation, claim.ticket, batch?.position);
        again = changed != null && (changed || batch?.more === true);
      }
    } while (again);
  }

  private publishTranscriptLine(scope: TranscriptRead, line: string): void {
    if (!this.sources.current(scope.path, scope.generation)) return;
    try {
      const entry = JSON.parse(line) as SubagentTranscriptEntry;
      void this.processEntry(entry, scope).catch(() => {});
      this.sources.countAgentEntry(scope.agent, scope.generation);
    } catch {
      // The native cursor advances over malformed complete records.
    }
  }

  /**
   * Process a transcript entry and emit appropriate events
   */
  private async processEntry(entry: SubagentTranscriptEntry, scope: TranscriptRead): Promise<void> {
    const { agent: agentId, session: sessionId, generation } = scope;
    const info = this.sources.agent(agentId);
    if (!info || info.generation !== generation) return;
    if (entry.type === 'assistant' && typeof entry.message?.model === 'string') {
      const updated = this.sources.observeAgentModel(agentId, generation, entry.message.model);
      if (updated) this.emit('subagent:updated', publicSubagent(updated));
    }
    const usage = entry.message?.usage;
    if (usage) this.sources.observeAgentUsage(agentId, generation, usage.input_tokens, usage.output_tokens);
    if (await this._processDescription(entry, scope, info)) return;

    if (!this.sources.current(scope.path, scope.generation)) return;
    if (entry.type === 'progress' && entry.data) {
      const progress: SubagentProgress = {
        agentId,
        sessionId,
        timestamp: entry.timestamp,
        progressType: entry.data.type,
        query: entry.data.query,
        resultCount: entry.data.resultCount,
        hookEvent: entry.data.hookEvent,
        hookName:
          entry.data.hookName ||
          (entry.data.hookEvent && entry.data.tool_name
            ? `${entry.data.hookEvent}:${entry.data.tool_name}`
            : undefined),
      };
      this.emit('subagent:progress', progress);
    } else if (entry.type === 'assistant' && entry.message?.content) {
      this._processAssistantContent(entry, scope);
    } else if (entry.type === 'user' && entry.message?.content) {
      this._processUserContent(entry, scope);
    }
  }

  private updateObservedDescription(agent: NativeSubagentRow, description: string | undefined): boolean {
    if (!description) return false;
    if (this.isInternalAgent(description)) {
      this.removeAgent(agent);
      return true;
    }
    const updated = this.sources.describeAgent(agent.agentId, agent.generation, description);
    if (updated) this.emit('subagent:updated', publicSubagent(updated));
    return false;
  }

  private async _processDescription(
    entry: SubagentTranscriptEntry,
    scope: TranscriptRead,
    agent: NativeSubagentRow
  ): Promise<boolean> {
    if (agent.description || entry.type !== 'user' || !entry.message?.content) return false;

    const fallbackText = this.extractFirstTextContent(entry.message.content);
    const description = await this._resolveDescription(
      agent.projectHash,
      agent.sessionId,
      scope.agent,
      agent.filePath,
      fallbackText
    );
    if (!this.sources.current(scope.path, scope.generation)) return true;
    return this.updateObservedDescription(agent, description);
  }

  private _processAssistantContent(entry: SubagentTranscriptEntry, scope: TranscriptRead): void {
    const { agent: agentId, session: sessionId } = scope;
    const messageContent = entry.message!.content;
    if (typeof messageContent === 'string') {
      const text = messageContent.trim();
      if (text.length > 0) {
        const message: SubagentMessage = {
          agentId,
          sessionId,
          timestamp: entry.timestamp,
          role: 'assistant',
          text: text.substring(0, MESSAGE_TEXT_LIMIT),
        };
        this.emit('subagent:message', message);
      }
    } else {
      for (const content of messageContent) {
        if (!this.sources.current(scope.path, scope.generation)) return;
        if (content.type === 'tool_use' && content.name) {
          if (typeof content.id === 'string' && content.id && typeof content.name === 'string') {
            this.sources.recordToolCall(scope.path, scope.generation, content.id, content.name, Date.now());
          }

          const toolCall: SubagentToolCall = {
            agentId,
            sessionId,
            timestamp: entry.timestamp,
            tool: content.name,
            input: this.getTruncatedInput(content.name, content.input || {}),
            toolUseId: content.id,
            fullInput: content.input || {},
          };
          this.emit('subagent:tool_call', toolCall);

          this.sources.countAgentToolCall(agentId, scope.generation);
        } else if (content.type === 'tool_result' && typeof content.tool_use_id === 'string' && content.tool_use_id) {
          this.emitToolResult(
            { tool_use_id: content.tool_use_id, content: content.content, is_error: content.is_error },
            scope,
            entry.timestamp
          );
        } else if (content.type === 'text' && content.text) {
          const text = content.text.trim();
          if (text.length > 0) {
            const message: SubagentMessage = {
              agentId,
              sessionId,
              timestamp: entry.timestamp,
              role: 'assistant',
              text: text.substring(0, MESSAGE_TEXT_LIMIT),
            };
            this.emit('subagent:message', message);
          }
        }
      }
    }
  }

  private _processUserContent(entry: SubagentTranscriptEntry, scope: TranscriptRead): void {
    const { agent: agentId, session: sessionId } = scope;
    const messageContent = entry.message!.content;
    if (typeof messageContent === 'string') {
      const userText = messageContent.trim();
      if (userText.length > 0 && userText.length < 500) {
        const message: SubagentMessage = {
          agentId,
          sessionId,
          timestamp: entry.timestamp,
          role: 'user',
          text: userText,
        };
        this.emit('subagent:message', message);
      }
    } else {
      // Check for tool_result blocks in user messages (common pattern)
      for (const content of messageContent) {
        if (!this.sources.current(scope.path, scope.generation)) return;
        if (content.type === 'tool_result' && typeof content.tool_use_id === 'string' && content.tool_use_id) {
          this.emitToolResult(
            { tool_use_id: content.tool_use_id, content: content.content, is_error: content.is_error },
            scope,
            entry.timestamp
          );
        } else if (content.type === 'text' && content.text) {
          const userText = content.text.trim();
          if (userText.length > 0 && userText.length < 500) {
            const message: SubagentMessage = {
              agentId,
              sessionId,
              timestamp: entry.timestamp,
              role: 'user',
              text: userText,
            };
            this.emit('subagent:message', message);
          }
        }
      }
    }
  }

  /**
   * Extract text content from tool_result content field
   */
  private extractToolResultContent(content: string | Array<{ type: string; text?: string }> | undefined): string {
    if (!content) return '';
    if (typeof content === 'string') return content;
    if (Array.isArray(content)) {
      return content
        .filter((c) => c.type === 'text' && c.text)
        .map((c) => c.text)
        .join('\n');
    }
    return '';
  }

  /**
   * Get truncated input for display (keeps primary param, truncates large content)
   */
  private getTruncatedInput(_tool: string, input: Record<string, unknown>): Record<string, unknown> {
    const truncated: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(input)) {
      if (typeof value === 'string' && value.length > INPUT_TRUNCATE_LENGTH) {
        // Keep short preview of long strings
        truncated[key] = value.substring(0, INPUT_TRUNCATE_LENGTH) + '...';
      } else {
        truncated[key] = value;
      }
    }
    return truncated;
  }

  /**
   * Reset idle timer for an agent
   */
  private resetIdleTimer({ agentId, generation }: NativeSubagentRow): void {
    if (!this.sources.agentActive(agentId, generation)) return;
    this.idleDeb.schedule(agentId, () => this.sources.idleAgent(agentId, generation));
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
