/** Forward native Claude background-task events through the console. */
import { EventEmitter } from 'node:events';
import { nativeOffice } from './owner-auth/native-module.js';

/**
 * Content block for tool_use messages from Claude.
 * Emitted when Claude invokes a tool.
 */
interface ClaudeToolUseBlock {
  type: 'tool_use';
  /** Unique identifier for this tool invocation */
  id: string;
  /** Name of the tool being invoked */
  name: string;
  /** Parameters passed to the tool */
  input?: {
    description?: string;
    prompt?: string;
    subagent_type?: string;
    [key: string]: unknown;
  };
}

/**
 * Content block for tool_result messages from Claude.
 * Emitted when a tool completes execution.
 */
interface ClaudeToolResultBlock {
  type: 'tool_result';
  /** ID of the tool_use this result corresponds to */
  tool_use_id: string;
  /** Whether the tool execution resulted in an error */
  is_error?: boolean;
  /** Result content (string or structured data) */
  content?: string | unknown;
}

/**
 * Union type for content blocks we care about.
 */
type ClaudeContentBlock = ClaudeToolUseBlock | ClaudeToolResultBlock | { type: string };

/**
 * Claude JSON message structure.
 * This is the format Claude Code outputs for streaming events.
 */
interface ClaudeMessage {
  message?: {
    content?: ClaudeContentBlock[];
  };
}

/**
 * Represents a background task spawned by Claude Code.
 *
 * Tasks form a tree structure where a parent task can spawn child tasks.
 * This enables tracking of nested agent invocations.
 */
export interface BackgroundTask {
  /** Unique task identifier (usually the tool_use ID from Claude) */
  id: string;

  /** Parent task ID if this is a nested task, null for root tasks */
  parentId: string | null;

  /** Human-readable description of what the task is doing */
  description: string;

  /** Type of subagent (e.g., 'explore', 'bash', 'general-purpose') */
  subagentType: string;

  /** Current execution status */
  status: 'running' | 'completed' | 'failed';

  /** Timestamp when task was created (milliseconds since epoch) */
  startTime: number;

  /** Timestamp when task finished (milliseconds since epoch) */
  endTime?: number;

  /** Output/result from the task execution */
  output?: string;

  /** IDs of child tasks spawned by this task */
  children: string[];
}

type TaskStats = { total: number; running: number; completed: number; failed: number };

export interface NativeBackgroundTasks {
  start(request: { id: string; description?: string; prompt?: string; agent?: string; now: number }): BackgroundTask;
  finish(id: string, now: number, failed: boolean, output?: string): BackgroundTask | undefined | null;
  terminal(text: string, now: number): BackgroundTask[];
  get(id: string): BackgroundTask | undefined | null;
  has(id: string): boolean;
  rows(rootsOnly: boolean, includeOutput: boolean): BackgroundTask[];
  stats(): TaskStats;
  clear(): void;
}

export class TaskTracker extends EventEmitter {
  private readonly tasks = new (nativeOffice().OfficeBackgroundTasks)();

  processMessage(msg: ClaudeMessage | null | undefined): void {
    for (const block of msg?.message?.content ?? []) {
      if (block.type === 'tool_use' && (block as ClaudeToolUseBlock).name === 'Task') {
        const { id, input } = block as ClaudeToolUseBlock;
        this.emitTask(this.tasks.start({
          id, description: input?.description, prompt: input?.prompt,
          agent: input?.subagent_type, now: Date.now(),
        }));
      } else if (block.type === 'tool_result') {
        const { tool_use_id: id, content, is_error: failed } = block as ClaudeToolResultBlock;
        if (typeof id !== 'string' || !this.tasks.has(id)) continue;
        const output = typeof content === 'string' ? content : JSON.stringify(content);
        const task = this.tasks.finish(id, Date.now(), Boolean(failed), output);
        if (task) this.emitTask(task);
      }
    }
  }

  processTerminalOutput(data: string): void {
    for (const task of this.tasks.terminal(data, Date.now())) this.emitTask(task);
  }

  private emitTask(task: BackgroundTask): void {
    switch (task.status) {
      case 'running':
        this.emit('taskCreated', task);
        break;
      case 'completed':
        this.emit('taskCompleted', task);
        break;
      case 'failed':
        this.emit('taskFailed', task, task.output || 'Unknown error');
        break;
    }
  }

  getTaskTree(): BackgroundTask[] {
    return this.tasks.rows(true, true);
  }

  getTaskTreeLight(): Omit<BackgroundTask, 'output'>[] {
    return this.tasks.rows(true, false);
  }

  getAllTasks(): Map<string, BackgroundTask> {
    return new Map(this.tasks.rows(false, true).map((task) => [task.id, task]));
  }

  getTask(id: string): BackgroundTask | undefined {
    return this.tasks.get(id) ?? undefined;
  }

  getRunningCount(): number {
    return this.tasks.stats().running;
  }

  getStats(): TaskStats {
    return this.tasks.stats();
  }

  clear(): void {
    this.tasks.clear();
  }

  destroy(): void {
    this.clear();
    this.removeAllListeners();
  }
}
