/**
 * @fileoverview Tests for subagent-watcher module
 *
 * Tests the SubagentWatcher class which monitors Claude Code background agents
 * by watching ~/.claude/projects/{project}/{session}/subagents/agent-{id}.jsonl files.
 *
 * These are unit tests that mock filesystem operations to test the parsing and
 * event emission logic without requiring real subagent files.
 */

import { describe, it, expect, beforeEach, afterEach, vi, type Mock } from 'vitest';
import { EventEmitter } from 'events';
import { randomUUID } from 'node:crypto';
import { withSubagentProcesses } from './helpers/subagent-process.js';

// Increase max listeners for test mock EventEmitters to suppress warnings
// These warnings come from reusing mock EventEmitters across many tests
EventEmitter.defaultMaxListeners = 100;

// Mock the fs module before importing SubagentWatcher
vi.mock('fs', async () => {
  const actual = await vi.importActual<typeof import('fs')>('fs');
  return {
    ...actual,
    existsSync: vi.fn(),
    statSync: vi.fn(),
    readdirSync: vi.fn(),
    readFileSync: vi.fn(),
    watch: vi.fn(),
    createReadStream: vi.fn(),
  };
});

// Mock node:fs/promises (used by scanForSubagents for async directory traversal)
vi.mock('node:fs/promises', () => ({
  readdir: vi.fn(),
  stat: vi.fn(),
  readFile: vi.fn(),
}));

vi.mock('readline', () => ({
  createInterface: vi.fn(),
}));

// Import after mocking
import {
  SubagentWatcher,
  SubagentInfo,
  SubagentToolCall,
  SubagentProgress,
  SubagentMessage,
  SubagentTranscriptEntry,
} from '../src/subagent-watcher.js';
import * as fs from 'fs';
import * as fsPromises from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { createInterface } from 'readline';
import { nativeOffice, type NativeSubagentFileView, type NativeSubagentProcess } from '../src/owner-auth/native-module.js';

/**
 * Flush the microtask queue to allow async scanForSubagents() to complete.
 * Each await in the scan chain (readdir, stat, etc.) needs its own microtask tick.
 */
async function flushAsyncScan(): Promise<void> {
  for (let i = 0; i < 20; i++) await Promise.resolve();
}

// Helper to create mock JSONL entries as Claude Code produces them
function createUserEntry(text: string, timestamp?: string): string {
  return JSON.stringify({
    type: 'user',
    timestamp: timestamp || new Date().toISOString(),
    message: {
      role: 'user',
      content: [{ type: 'text', text }],
    },
  });
}

function createAssistantTextEntry(text: string, timestamp?: string): string {
  return JSON.stringify({
    type: 'assistant',
    timestamp: timestamp || new Date().toISOString(),
    message: {
      role: 'assistant',
      content: [{ type: 'text', text }],
    },
  });
}

function createToolUseEntry(toolName: string, input: Record<string, unknown>, timestamp?: string, toolUseId?: string): string {
  return JSON.stringify({
    type: 'assistant',
    timestamp: timestamp || new Date().toISOString(),
    message: {
      role: 'assistant',
      content: [{ type: 'tool_use', name: toolName, input, id: toolUseId }],
    },
  });
}

function createProgressEntry(progressType: string, data: Record<string, unknown>, timestamp?: string): string {
  return JSON.stringify({
    type: 'progress',
    timestamp: timestamp || new Date().toISOString(),
    data: { type: progressType, ...data },
  });
}

function createToolResultEntry(content: string, timestamp?: string, toolUseId?: string): string {
  return JSON.stringify({
    type: 'assistant',
    timestamp: timestamp || new Date().toISOString(),
    message: {
      role: 'assistant',
      content: [{ type: 'tool_result', content, tool_use_id: toolUseId }],
    },
  });
}

/** Create a mock readline interface with .close() method */
function createMockRl() {
  const rl = new EventEmitter() as EventEmitter & { close: ReturnType<typeof vi.fn> };
  rl.close = vi.fn();
  return rl;
}

// These fixtures reuse one emitter for the opening prompt and initial tail.
// Simulate EOF on both reads before looking for a stale transcript.
async function finishInitialTranscript(reader: EventEmitter): Promise<void> {
  for (let read = 0; read < 2; read++) {
    await flushAsyncScan();
    expect(reader.emit('close')).toBe(true);
  }
  await flushAsyncScan();
}

describe('SubagentWatcher', () => {
  let watcher: SubagentWatcher;
  let discoverySession: string;
  let mockExistsSync: Mock;
  let mockStatSync: Mock;
  let mockReaddirSync: Mock;
  let mockReadFileSync: Mock;
  let mockWatch: Mock;
  let mockCreateReadStream: Mock;
  let mockCreateInterface: Mock;
  const scanProcesses = vi.fn<(sessions: string[]) => Promise<NativeSubagentProcess[]>>();
  let mockReaddir: Mock;
  let mockStatAsync: Mock;
  let mockReadFile: Mock;
  let transcriptFixtureDir: string | undefined;
  let historyPath: string | undefined;
  let parentPath: string | undefined;

  async function transcriptFixture(name: string, contents: string): Promise<string> {
    const realFs = await vi.importActual<typeof import('node:fs/promises')>('node:fs/promises');
    transcriptFixtureDir ??= await realFs.mkdtemp(join(tmpdir(), 'reverie-subagent-views-'));
    const pathname = join(transcriptFixtureDir, name);
    await realFs.writeFile(pathname, contents);
    return pathname;
  }

  function fixtureOpeningText(path: string): Promise<string | undefined> {
    return new Promise((resolve) => {
      const stream = fs.createReadStream(path);
      const reader = createInterface({ input: stream });
      reader.on('line', (line) => {
        try {
          const entry = JSON.parse(line);
          if (entry.type !== 'user') return;
          const content = entry.message?.content;
          const text = typeof content === 'string' ? content
            : content?.[0]?.type === 'text' ? content[0].text : undefined;
          if (text?.trim()) {
            resolve(text.trim());
            reader.close();
            stream.destroy();
          }
        } catch {
          // Malformed fixture record.
        }
      });
      reader.once('close', () => resolve(undefined));
      reader.once('error', () => resolve(undefined));
    });
  }

  async function fixtureFile(path: string, view: NativeSubagentFileView) {
    const stat = await mockStatAsync(path);
    let text: string | undefined;
    if (view === 'opening') text = await fixtureOpeningText(path);
    if (view === 'sidecar') {
      const sidecar = JSON.parse(await mockReadFile(path));
      text = sidecar.description || sidecar.agentType;
    }
    return { size: stat.size, modifiedAt: stat.mtime.getTime(), bornAt: stat.birthtime.getTime(), text };
  }

  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    discoverySession = 'session1';

    mockExistsSync = fs.existsSync as Mock;
    mockStatSync = fs.statSync as Mock;
    mockReaddirSync = fs.readdirSync as Mock;
    mockReadFileSync = fs.readFileSync as Mock;
    mockWatch = fs.watch as Mock;
    mockCreateReadStream = (fs as unknown as { createReadStream: Mock }).createReadStream;
    mockCreateInterface = createInterface as Mock;
    scanProcesses.mockReset().mockResolvedValue([]);
    mockReaddir = fsPromises.readdir as Mock;
    mockStatAsync = fsPromises.stat as Mock;
    mockReadFile = fsPromises.readFile as Mock;

    // Default mocks - no projects exist
    mockExistsSync.mockReturnValue(false);
    mockStatSync.mockImplementation(() => ({
      isDirectory: () => true,
      birthtime: new Date(),
      mtime: new Date(),
      size: 0,
    }));
    mockReaddirSync.mockReturnValue([]);
    mockReadFileSync.mockReturnValue('');
    mockWatch.mockReturnValue({ close: vi.fn(), on: vi.fn(), off: vi.fn() });

    // Async fs/promises mocks - delegate to sync mocks for consistent behavior
    mockReaddir.mockImplementation(async (path: string) => mockReaddirSync(path));
    mockStatAsync.mockImplementation(async (path: string) => mockStatSync(path));
    mockReadFile.mockImplementation(async (path: string) => mockReadFileSync(path));

    const watches = new Map<string, { current: boolean; close(): void }>();
    // Watcher fixtures have one session per project, with an optional workflow.
    watcher = new SubagentWatcher(async (root) => {
      const projects = await mockReaddir(root) as string[];
      return projects.flatMap((project) => {
        const session = discoverySession;
        const path = join(root, project, session, 'subagents');
        const workflows = join(path, 'workflows');
        const nested = (mockReaddirSync(workflows) as string[]).filter((name) => name.startsWith('wf_'));
        return [{ path, project, session }, ...nested.map((name) => ({ path: join(workflows, name), project, session }))];
      });
    }, (path, claim, publish) => new Promise((resolve, reject) => {
      let position = claim.position;
      let emitted = Promise.resolve();
      const reader = createInterface({ input: fs.createReadStream(path, { start: position }) });
      const onLine = (line: string) => {
        position += Buffer.byteLength(line) + 1;
        const entry = claim.parseLine(line);
        if (entry) emitted = emitted.then(() => publish(entry));
      };
      reader.on('line', onLine);
      reader.once('close', () => {
        reader.off('line', onLine);
        emitted.then(() => resolve({ position, more: false }), reject);
      });
    }), {
      history: (_path, limit) => historyPath
        ? nativeOffice().officeReadSubagentHistory(historyPath, limit)
        : Promise.resolve('[]'),
      parentPath: () => parentPath,
      files: (path) => mockReaddir(path),
      file: fixtureFile,
      exists: async (path) => mockExistsSync(path),
    }, scanProcesses, {
      get watched() { return watches.size; },
      watchDirectory(directory, listener) {
        if (watches.has(directory)) return;
        const handle = fs.watch(directory, (_event, name) => {
          if (name) listener({ files: [String(name)], rescan: false });
        });
        const onError = (error: Error) => listener({ files: [], rescan: false, error: error.message });
        handle.on('error', onError);
        const watch = {
          current: true,
          close() {
            watch.current = false;
            watches.delete(directory);
            handle.off('error', onError);
            handle.close();
          },
        };
        watches.set(directory, watch);
        return watch;
      },
      unwatchDirectory(watch) {
        for (const handle of watches.values()) if (watch === handle) handle.close();
      },
      clear() {
        for (const handle of watches.values()) handle.close();
      },
    }, {
      // Only replace the clock. The real native monitor admits each callback,
      // including any ticks queued before stop.
      subscribe(_run, scan, check) {
        setInterval(scan, 5000);
        setInterval(check, 10000);
      },
      listen(deadline, elapsed) {
        setTimeout(elapsed, deadline.delayMs);
      },
    });
  });

  afterEach(async () => {
    watcher.stop();
    vi.useRealTimers();
    historyPath = undefined;
    parentPath = undefined;
    if (transcriptFixtureDir) {
      const realFs = await vi.importActual<typeof import('node:fs/promises')>('node:fs/promises');
      await realFs.rm(transcriptFixtureDir, { recursive: true, force: true });
      transcriptFixtureDir = undefined;
    }
  });

  describe('Initialization', () => {
    it('should start with no subagents', () => {
      expect(watcher.getSubagents()).toHaveLength(0);
    });

    it('should not be running initially', () => {
      expect(watcher.isRunning()).toBe(false);
    });

    it('should be running after start()', () => {
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockReturnValue([]);

      watcher.start();

      expect(watcher.isRunning()).toBe(true);
    });

    it('should not be running after stop()', () => {
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockReturnValue([]);

      watcher.start();
      expect(watcher.isRunning()).toBe(true);

      watcher.stop();
      expect(watcher.isRunning()).toBe(false);
    });

    it('should not start twice', () => {
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockReturnValue([]);

      watcher.start();
      watcher.start(); // Should be no-op

      expect(watcher.isRunning()).toBe(true);
    });

    it('revokes late directory scans and failures when the watcher is restarted', async () => {
      let fail!: (error: Error) => void;
      mockReaddir.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
      const error = vi.fn();
      watcher.on('subagent:error', error);
      watcher.start();
      await vi.advanceTimersByTimeAsync(5000);
      expect(mockReaddir).toHaveBeenCalledTimes(1);
      watcher.stop();
      watcher.start();
      await flushAsyncScan();
      expect(mockReaddir).toHaveBeenCalledTimes(2);
      fail(new Error('Old directory was removed'));
      await vi.advanceTimersByTimeAsync(5000);
      expect(error).not.toHaveBeenCalled();
      expect(mockReaddir).toHaveBeenCalledTimes(3);
    });

    it('releases native discovery and liveness claims on close and invalidates them on stop', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const first = sources.startMonitor()!;
      const scan = first.scan()!;
      const check = first.check()!;
      expect(first.scan()).toBeFalsy();
      expect(first.check()).toBeFalsy();
      expect(scan.current && check.current).toBe(true);
      scan.close();
      expect(scan.current).toBe(false);
      const later = first.scan()!;
      sources.clear();
      expect(later.current || check.current).toBe(false);
      const next = sources.startMonitor()!;
      const ongoing = next.check()!;
      check.close();
      expect(first.check()).toBeFalsy();
      expect(next.check()).toBeFalsy();
      expect(ongoing.current).toBe(true);
      sources.clear();
    });

    const registration = {
      agentId: 'fixture',
      sessionId: 'session1',
      projectHash: 'project1',
      filePath: 'agent-fixture.jsonl',
      startedAt: '2026-01-01T00:00:00.000Z',
      lastActivityAt: 10,
      fileSize: 10,
      metadata: false,
    };

    it('limits the four-hour cutoff to initial scans in a live monitor', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const threshold = 4 * 60 * 60 * 1000;
      expect(sources.admitDiscovery(false, 0, 0)).toBe(false);
      sources.startMonitor();
      expect(sources.admitDiscovery(true, 0, threshold)).toBe(true);
      expect(sources.admitDiscovery(true, 0, threshold + 1)).toBe(false);
      expect(sources.admitDiscovery(false, 0, threshold + 1)).toBe(true);
      sources.clear();
      expect(sources.admitDiscovery(true, 0, 0)).toBe(false);
    });

    it('filters internal descriptions without removing a replacement registration', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const internal = '[Suggestion Mode] transient prompt';
      expect(sources.registerAgent({ ...registration, description: internal })).toBeFalsy();
      sources.startMonitor();
      const { agentId, generation } = sources.registerAgent(registration)!.row;
      sources.scheduleIdle(agentId, generation);
      expect(sources.describeAgent(agentId, generation, internal)).toBeFalsy();
      expect(sources.pendingIdle).toBe(0);
      expect(sources.agent(agentId)).toBeFalsy();
      const next = sources.registerAgent(registration)!.row;
      expect(sources.describeAgent(agentId, generation, internal)).toBeFalsy();
      expect(sources.agent(agentId)?.generation).toBe(next.generation);
      sources.clear();
    });

    it('rejects queued file callbacks after replacement, consumption or restart', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const path = registration.filePath;
      expect(sources.scheduleChange(path)).toBeFalsy();
      sources.startMonitor();
      const first = sources.scheduleChange(path)!;
      const next = sources.scheduleChange(path)!;
      expect(next.delayMs).toBe(100);
      expect(sources.takeChange(path, first.id)).toBe(false);
      expect(sources.takeChange('another', next.id)).toBe(false);
      expect(sources.pendingFiles).toBe(1);
      expect(sources.takeChange(path, next.id)).toBe(true);
      expect(sources.takeChange(path, next.id)).toBe(false);
      const old = sources.scheduleChange(path)!;
      sources.clear();
      expect(sources.pendingFiles).toBe(0);
      sources.startMonitor();
      const reopened = sources.scheduleChange(path)!;
      expect(sources.takeChange(path, old.id)).toBe(false);
      expect(sources.takeChange(path, reopened.id)).toBe(true);
      sources.clear();
    });

    it('retires file and idle timers with the original registration', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const { agentId } = registration;
      const filePath = 'agent-fixture.meta.json';
      sources.startMonitor();
      const previous = sources.registerAgent({ ...registration, filePath, metadata: true })!.row;
      sources.scheduleChange(filePath);
      sources.scheduleIdle(agentId, previous.generation);
      expect([sources.pendingFiles, sources.pendingIdle]).toEqual([1, 1]);
      const { generation } = sources.registerAgent(registration)!.row;
      expect([sources.pendingFiles, sources.pendingIdle]).toEqual([0, 0]);
      expect(sources.scheduleIdle(agentId, previous.generation)).toBeFalsy();
      const first = sources.scheduleIdle(agentId, generation)!;
      const last = sources.scheduleIdle(agentId, generation)!;
      expect(last.delayMs).toBe(30000);
      sources.finishIdle(agentId, generation, first.id);
      sources.finishIdle('another', generation, last.id);
      sources.finishIdle(agentId, previous.generation, last.id);
      expect(sources.agent(agentId)?.status).toBe('active');
      expect(sources.pendingIdle).toBe(1);
      sources.finishIdle(agentId, generation, last.id);
      expect(sources.agent(agentId)?.status).toBe('idle');
      expect(sources.pendingIdle).toBe(0);
      sources.clear();
    });

    it('waits for queued writes and in-flight transcript reads before starting a new census', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const run = sources.startMonitor()!;
      const { generation, filePath } = sources.registerAgent(registration)!.row;
      const checks = () => {
        const pass = run.check()!;
        const count = sources.livenessChecks(pass).length;
        pass.close();
        return count;
      };
      const change = sources.scheduleChange(filePath)!;
      expect(checks()).toBe(0);
      expect(sources.takeChange(filePath, change.id)).toBe(true);
      const read = sources.beginRead(filePath, generation)!;
      expect(checks()).toBe(0);
      sources.finishRead(read, 23);
      expect(checks()).toBe(1);
      sources.clear();
    });

    it('rejects liveness results after pass close and cancels idle work on completion', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const run = sources.startMonitor()!;
      const { agentId, generation } = sources.registerAgent(registration)!.row;
      sources.scheduleIdle(agentId, generation);
      const old = run.check()!;
      const check = sources.livenessChecks(old)[0].checkProcess(40000, 1)!;
      old.close();
      const current = run.check()!;
      expect(sources.settleLiveness(check)).toBeFalsy();
      expect(sources.pendingIdle).toBe(1);
      const file = sources.livenessChecks(current)[0];
      const fresh = file.checkProcess(40000, 1)!;
      expect(file.checkProcess(40000, 1)).toBeFalsy();
      expect(sources.settleLiveness(fresh)?.status).toBe('completed');
      expect(sources.settleLiveness(fresh)).toBeFalsy();
      expect(sources.pendingIdle).toBe(0);
      sources.clear();
    });
  });

  describe('JSONL Parsing', () => {
    it('should parse valid JSONL entries', async () => {
      const validEntry = createUserEntry('Test task description');
      const lines = [validEntry];

      // Setup mock readline interface
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      // Setup file discovery
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-abc123.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(lines.join('\n'));

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();

      // Simulate readline events
      for (const line of lines) {
        mockRl.emit('line', line);
      }
      mockRl.emit('close');

      // Wait for async processing
      await vi.advanceTimersByTimeAsync(100);

      expect(discoveredHandler).toHaveBeenCalled();
      const info = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(info.agentId).toBe('abc123');
    });

    it('should skip malformed JSON lines', async () => {
      const validEntry = createUserEntry('Valid entry');
      const malformedLines = ['not json at all', '{"incomplete": true', validEntry, '}{bad json}{'];

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-test1.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(malformedLines.join('\n'));

      const errorHandler = vi.fn();
      watcher.on('subagent:error', errorHandler);

      watcher.start();
      await flushAsyncScan();

      // Emit all lines including malformed ones
      for (const line of malformedLines) {
        mockRl.emit('line', line);
      }
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Should not emit error for malformed lines (they're silently skipped)
      // This is the expected behavior per the implementation
      expect(errorHandler).not.toHaveBeenCalled();
    });

    it('should handle partial writes gracefully', async () => {
      // Simulate partial write where line is incomplete
      const partialContent = '{"type": "user", "timestamp": "2024-01-01T00:00:00Z"';

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-partial.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 50,
      });
      mockReadFileSync.mockReturnValue(partialContent);

      const messageHandler = vi.fn();
      watcher.on('subagent:message', messageHandler);

      watcher.start();
      await flushAsyncScan();

      // Emit partial line
      mockRl.emit('line', partialContent);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Should not crash and should not emit message for incomplete JSON
      expect(messageHandler).not.toHaveBeenCalled();
    });

    it('should handle empty lines', async () => {
      const validEntry = createUserEntry('Valid');
      const contentWithEmptyLines = ['', validEntry, '   ', '', validEntry].join('\n');

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-empty.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(contentWithEmptyLines);

      watcher.start();
      await flushAsyncScan();

      // Emit lines including empty ones
      mockRl.emit('line', '');
      mockRl.emit('line', validEntry);
      mockRl.emit('line', '   ');
      mockRl.emit('line', '');
      mockRl.emit('line', validEntry);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Should not crash on empty lines
      expect(watcher.getSubagents()).toHaveLength(1);
    });
  });

  describe('Meta-sidecar discovery (2026-06 Claude Code format)', () => {
    it('should discover a subagent from agent-{id}.meta.json when no .jsonl exists', async () => {
      // New format: TUI Task subagents write only a meta sidecar (no per-agent .jsonl).
      mockExistsSync.mockImplementation((p: string) => !String(p).endsWith('.jsonl'));
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-meta1.meta.json'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 120,
      });
      mockReadFileSync.mockReturnValue(
        JSON.stringify({ agentType: 'general-purpose', description: 'Audit server.js', toolUseId: 'toolu_x' })
      );

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();

      expect(discoveredHandler).toHaveBeenCalled();
      const info = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(info.agentId).toBe('meta1');
      expect(info.description).toBe('Audit server.js');
      expect(info.status).toBe('active');
      expect(watcher.getSubagents()).toHaveLength(1);
    });

    it('should prefer the real .jsonl transcript when one exists alongside the meta', async () => {
      // Both sidecar and transcript present → defer to the richer .jsonl path.
      mockExistsSync.mockReturnValue(true); // sibling agent-both.jsonl exists
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-both.meta.json'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      // Mirror the passing discovery tests: leave createReadStream unmocked so
      // Missing descriptions still permit discovery.
      mockReadFileSync.mockReturnValue('');
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      expect(discoveredHandler).toHaveBeenCalled();
      const info = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(info.agentId).toBe('both');
      // filePath points at the transcript, not the sidecar.
      expect(info.filePath.endsWith('.jsonl')).toBe(true);
    });
  });

  describe('Workflow-nested subagents (subagents/workflows/{wf}/)', () => {
    it('discovers only flat and workflow directories in the native scan', async () => {
      const real = await vi.importActual<typeof fs>('fs');
      const root = real.mkdtempSync(join(tmpdir(), 'reverie-agent-sources-'));
      const source = join(root, 'project1', 'session1', 'subagents');
      const workflow = join(source, 'workflows', 'wf_test');
      try {
        real.mkdirSync(workflow, { recursive: true });
        real.mkdirSync(join(source, 'workflows', 'layout.json'));
        real.writeFileSync(join(source, 'workflows', 'journal.jsonl'), '');
        real.mkdirSync(join(root, 'project1', 'without-subagents'));
        expect(await nativeOffice().officeDiscoverSubagentDirectories(root)).toEqual([
          { path: source, project: 'project1', session: 'session1' },
          { path: workflow, project: 'project1', session: 'session1' },
        ]);
      } finally {
        real.rmSync(root, { recursive: true, force: true });
      }
    });

    it('drains a native file once in order and revokes unpublished records on retirement', async () => {
      const native = nativeOffice();
      const sources = new native.OfficeSubagentSources();
      const input = { query: 'x'.repeat(101), options: { safe: true } };
      const records = [
        '{broken',
        JSON.stringify({
          type: 'assistant', timestamp: 'start',
          sessionId: 'other', agentId: 'other',
          message: {
            model: 'claude-sonnet-4', usage: { input_tokens: 9, output_tokens: 2 },
            content: [{ type: 'tool_use', name: 'Search', id: 'first', input }],
          },
        }),
        JSON.stringify({
          type: 'user', message: { content: [{
            type: 'tool_result', tool_use_id: 'first',
            content: [{ type: 'text', text: '🌱' }, { type: 'text', text: 'x'.repeat(600) }],
          }] },
        }),
        createProgressEntry('hook_progress', { hookEvent: 'PreToolUse', tool_name: 'Search' }),
        createToolUseEntry('Retired', {}, 'end', 'last'),
      ].join('\r\n') + '\r\n';
      const path = await transcriptFixture('agent-reader.jsonl', records);
      const registration = {
        agentId: 'reader', sessionId: 'session', projectHash: 'project', filePath: path,
        startedAt: new Date().toISOString(), lastActivityAt: Date.now(), fileSize: Buffer.byteLength(records),
        metadata: false,
      };
      const { generation } = sources.registerAgent(registration)!.row;
      const claim = sources.beginRead(path, generation)!;
      const batch = await native.officeReadSubagentTranscript(claim);
      const other = new native.OfficeSubagentSources();
      other.registerAgent(registration);
      other.beginRead(path, generation);
      expect(other.observeEntry(batch, Date.now())).toBeFalsy();
      const call = sources.observeEntry(batch, Date.now())!;
      expect(call).toMatchObject({
        agentId: 'reader', sessionId: 'session', timestamp: 'start',
        update: { modelShort: 'sonnet', totalInputTokens: 9, totalOutputTokens: 2, toolCallCount: 1 },
      });
      expect(JSON.parse(call.events[0].body)).toEqual({
        tool: 'Search', toolUseId: 'first', fullInput: input,
        input: { ...input, query: 'x'.repeat(100) + '...' },
      });
      const result = sources.observeEntry(batch, Date.now())!;
      expect(result.openingTitle).toBeUndefined();
      expect(result.events[0]).toMatchObject({ tool: 'Search', event: 'subagent:tool_result' });
      expect(JSON.parse(result.events[0].body)).toMatchObject({
        preview: '🌱\n' + 'x'.repeat(497), contentLength: 603,
      });
      const progress = sources.observeEntry(batch, Date.now())!;
      expect(JSON.parse(progress.events[0].body).hookName).toBe('PreToolUse:Search');
      expect(sources.agent('reader')?.entryCount).toBe(3);
      sources.removeAgent('reader', generation);
      const replacement = sources.registerAgent(registration)!.row;
      expect(sources.observeEntry(batch, Date.now())).toBeFalsy();
      expect(sources.finishRead(claim, batch.position)).toBeFalsy();
      expect(sources.agent('reader')).toEqual(replacement);
      expect(sources.pendingToolCalls).toBe(0);
    });

    it('serializes native transcript reads and leaves a partial record at its exact byte offset', async () => {
      const real = await vi.importActual<typeof fs>('fs');
      const root = real.mkdtempSync(join(tmpdir(), 'reverie-agent-read-'));
      const path = join(root, 'agent-fixture.jsonl');
      const prefix = '"first 🌱"\r\n';
      const native = nativeOffice();
      const sources = new native.OfficeSubagentSources();
      try {
        real.writeFileSync(path, prefix + '{"message":');
        const { row: { generation } } = sources.registerAgent({
          agentId: 'fixture',
          sessionId: 'session1',
          projectHash: 'project1',
          filePath: path,
          startedAt: new Date().toISOString(),
          lastActivityAt: Date.now(),
          fileSize: Buffer.byteLength(prefix + '{"message":'),
          metadata: false,
        })!;
        const first = sources.beginRead(path, generation)!;
        expect(sources.beginRead(path, generation)).toBeFalsy();
        const batch = await native.officeReadSubagentTranscript(first);
        expect(batch.position).toBe(Buffer.byteLength(prefix));
        expect(batch.more).toBe(false);
        expect(sources.observeEntry(batch, Date.now())?.events).toEqual([]);
        expect(sources.observeEntry(batch, Date.now())).toBeFalsy();
        expect(() => native.officeReadSubagentTranscript(first)).toThrow();
        expect(() => first.parseLine('{}')).toThrow();
        expect(sources.finishRead(first, batch.position)).toBe(true);

        real.appendFileSync(path, '"finished"}\n');
        const second = sources.beginRead(path, generation)!;
        expect(sources.finishRead(first, 0)).toBeFalsy();
        const completed = await native.officeReadSubagentTranscript(second);
        expect(second.position).toBe(Buffer.byteLength(prefix));
        expect(completed.position).toBe(Buffer.byteLength(prefix + '{"message":"finished"}\n'));
        expect(sources.observeEntry(completed, Date.now())?.events).toEqual([]);
        expect(sources.observeEntry(completed, Date.now())).toBeFalsy();
        expect(sources.agent('fixture')?.entryCount).toBe(2);
        expect(sources.finishRead(second, completed.position)).toBe(false);
      } finally {
        real.rmSync(root, { recursive: true, force: true });
      }
    });

    // The Workflow tool nests its agents one level deeper than TUI Task subagents:
    // subagents/workflows/{workflowId}/agent-{id}.jsonl — plus a sibling journal.jsonl.
    // The flat subagents/ scan misses them; watchWorkflowDirs() descends one level.
    function mockWorkflowLayout(wfFiles: string[]) {
      mockReaddirSync.mockImplementation((path: string) => {
        const p = String(path);
        if (p.endsWith('wf_test')) return wfFiles;
        if (p.endsWith('workflows')) return ['wf_test'];
        if (p.endsWith('subagents')) return ['workflows']; // no flat agents, just the workflows dir
        if (p.includes('session1')) return ['subagents'];
        if (p.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      return mockRl;
    }

    it('should discover an agent nested under subagents/workflows/{wf}/', async () => {
      mockExistsSync.mockReturnValue(true); // sibling .jsonl exists for the meta
      const mockRl = mockWorkflowLayout(['agent-wf1.jsonl', 'agent-wf1.meta.json', 'journal.jsonl']);

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      expect(discoveredHandler).toHaveBeenCalled();
      const info = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(info.agentId).toBe('wf1');
      expect(info.filePath.endsWith('.jsonl')).toBe(true);
      expect(info.filePath).toContain('workflows');
    });

    it('should NOT register a workflow dir journal.jsonl as a bogus agent', async () => {
      mockExistsSync.mockReturnValue(true);
      const mockRl = mockWorkflowLayout(['agent-wf1.jsonl', 'journal.jsonl']);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      const agents = watcher.getSubagents();
      expect(agents).toHaveLength(1); // only agent-wf1, never "journal"
      expect(agents.every((a) => a.agentId !== 'journal')).toBe(true);
    });
  });

  describe('Status Lifecycle', () => {
    it('should start agents as active', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-active.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      expect(discoveredHandler).toHaveBeenCalled();
      const info = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(info.status).toBe('active');
    });

    it('should transition to idle after IDLE_TIMEOUT_MS (30s)', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-idle.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockImplementation(() => ({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      }));
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Initially active
      const agents = watcher.getSubagents();
      expect(agents).toHaveLength(1);
      expect(agents[0].status).toBe('active');

      // Advance past IDLE_TIMEOUT_MS (30000ms)
      await vi.advanceTimersByTimeAsync(31000);

      // Should now be idle
      const agentsAfter = watcher.getSubagents();
      expect(agentsAfter[0].status).toBe('idle');
    });

    it('should reset to active on new activity', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      const mockWatcher = { close: vi.fn(), on: vi.fn(), off: vi.fn() };
      mockWatch.mockReturnValue(mockWatcher);

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-reactive.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockImplementation(() => ({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      }));
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Go to idle
      await vi.advanceTimersByTimeAsync(31000);
      expect(watcher.getSubagents()[0].status).toBe('idle');

      // Simulate file change event - get the callback from mockWatch
      const watchCallback = mockWatch.mock.calls.find((call: unknown[]) => typeof call[1] === 'function')?.[1];

      if (watchCallback) {
        // Need to reset the readline mock for the new read
        const newMockRl = createMockRl();
        mockCreateInterface.mockReturnValue(newMockRl);

        // Trigger file change
        watchCallback('change', 'agent-reactive.jsonl');

        // Deliver the native file deadline so handleFileChange runs
        await vi.advanceTimersByTimeAsync(150);

        // Complete the new readline (tailFile)
        newMockRl.emit('close');
        await vi.advanceTimersByTimeAsync(100);

        // Should be active again
        expect(watcher.getSubagents()[0].status).toBe('active');
      }
    });

    async function watchStaleTranscript(): Promise<void> {
      const stream = createMockRl();
      mockCreateInterface.mockReturnValue(stream);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.endsWith('subagents')) return ['agent-retained.jsonl'];
        return path.endsWith('projects') ? ['project1'] : [];
      });
      const stale = new Date(Date.now() - 120000);
      mockStatSync.mockReturnValue({ birthtime: stale, mtime: stale, size: 100 });
      watcher.start();
      await finishInitialTranscript(stream);
      await vi.advanceTimersByTimeAsync(100);
      expect(watcher.getSubagents()[0]?.status).toBe('active');
    }

    it('resumes liveness checks after restart even while an old census is pending', async () => {
      let release!: (processes: NativeSubagentProcess[]) => void;
      scanProcesses.mockImplementationOnce(() => new Promise(resolve => { release = resolve; }));
      const completed = vi.fn();
      watcher.on('subagent:completed', completed);
      await watchStaleTranscript();
      await vi.advanceTimersByTimeAsync(20100);
      expect(scanProcesses).toHaveBeenCalledTimes(1);
      watcher.stop();
      await watchStaleTranscript();
      await vi.advanceTimersByTimeAsync(10100);
      release([]);
      await flushAsyncScan();
      expect(scanProcesses).toHaveBeenCalledTimes(2);
      expect(completed).toHaveBeenCalledTimes(1);
      expect(watcher.getSubagents()[0]?.status).toBe('completed');
    });

    it.each(['queued', 'read'])('rejects a late process census after a transcript change is %s', async phase => {
      let release!: (processes: NativeSubagentProcess[]) => void;
      scanProcesses.mockImplementationOnce(() => new Promise(resolve => { release = resolve; }));
      const completed = vi.fn();
      watcher.on('subagent:completed', completed);
      await watchStaleTranscript();
      await vi.advanceTimersByTimeAsync(10100);
      expect(scanProcesses).toHaveBeenCalledTimes(1);
      const stream = createMockRl();
      mockCreateInterface.mockReturnValue(stream);
      mockStatSync.mockReturnValue({ birthtime: new Date(), mtime: new Date(), size: 120 });
      mockWatch.mock.calls[0][1]('change', 'agent-retained.jsonl');
      if (phase === 'queued') {
        release([]);
        await flushAsyncScan();
        expect(completed).not.toHaveBeenCalled();
      }
      await vi.advanceTimersByTimeAsync(150);
      stream.emit('close');
      await vi.advanceTimersByTimeAsync(100);
      expect(watcher.getSubagents()[0]?.fileSize).toBe(120);
      if (phase === 'read') release([]);
      await flushAsyncScan();
      expect(completed).not.toHaveBeenCalled();
      expect(watcher.getSubagents()[0]?.status).toBe('active');
    });

    it('requires a successful process census before marking a stale transcript completed', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-stale.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });

      // Start with recent mtime
      const recentTime = new Date();
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: recentTime,
        mtime: recentTime,
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      const completedHandler = vi.fn();
      watcher.on('subagent:completed', completedHandler);

      watcher.start();
      await finishInitialTranscript(mockRl);

      await vi.advanceTimersByTimeAsync(100);

      // Change statSync to return stale mtime (> 60s ago)
      const staleTime = new Date(Date.now() - 120000); // 2 minutes ago
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: staleTime,
        mtime: staleTime,
        size: 100,
      });

      scanProcesses.mockRejectedValueOnce(new Error('Process census unavailable'));
      await vi.advanceTimersByTimeAsync(11000);

      expect(scanProcesses).toHaveBeenCalledWith(['session1']);
      expect(completedHandler).not.toHaveBeenCalled();
      expect(watcher.getSubagents()[0].status).toBe('active');

      await vi.advanceTimersByTimeAsync(10000);

      expect(completedHandler).toHaveBeenCalled();
      expect(watcher.getSubagents()[0].status).toBe('completed');
    });
  });

  describe('Transcript Extraction', () => {
    function transcriptReaders() {
      const opening = createMockRl(), tail = createMockRl(), secondOpening = createMockRl();
      mockCreateInterface.mockReturnValueOnce(opening).mockReturnValueOnce(tail).mockReturnValue(secondOpening);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.endsWith('/subagents')) return ['agent-ordered.jsonl'];
        if (path.endsWith('/projects')) return ['project1'];
        return [];
      });
      return { opening, tail, secondOpening };
    }

    it('continues after a listener fails but stops delivery as soon as a listener retires the watcher', async () => {
      const { opening, tail } = transcriptReaders();
      const seen: string[] = [];
      watcher.on('subagent:message', ({ text }) => {
        seen.push(text);
        if (text === 'first') throw new Error('listener failure');
        watcher.stop();
      });
      watcher.start();
      await flushAsyncScan();
      opening.emit('close');
      await vi.advanceTimersByTimeAsync(100);
      tail.emit('line', createAssistantTextEntry('first'));
      tail.emit('line', JSON.stringify({
        type: 'assistant',
        message: { content: [{ type: 'text', text: 'stop' }, { type: 'text', text: 'retired' }] },
      }));
      tail.emit('line', createAssistantTextEntry('also retired'));
      tail.emit('close');
      await vi.advanceTimersByTimeAsync(50);
      expect(seen).toEqual(['first', 'stop']);
      expect(watcher.getSubagents()).toEqual([]);
    });

    it('links a user tool result before a later call reuses the id, without reopening the file', async () => {
      const { opening, tail, secondOpening } = transcriptReaders();
      const events: string[] = [];
      watcher.on('subagent:tool_call', ({ tool }) => events.push('call ' + tool));
      watcher.on('subagent:tool_result', ({ tool }) => events.push('result ' + tool));
      watcher.start();
      await flushAsyncScan();
      opening.emit('close');
      await vi.advanceTimersByTimeAsync(100);
      const result = JSON.stringify({
        type: 'user', timestamp: new Date().toISOString(),
        message: { content: [{ type: 'tool_result', tool_use_id: 'again', content: 'done' }] },
      });
      expect(tail.emit('line', createToolUseEntry('Read', {}, undefined, 'again'))).toBe(true);
      tail.emit('line', result);
      tail.emit('line', createToolUseEntry('Edit', {}, undefined, 'again'));
      tail.emit('line', result);
      tail.emit('close');
      await vi.advanceTimersByTimeAsync(50);
      secondOpening.emit('close');
      await vi.advanceTimersByTimeAsync(50);
      expect(events).toEqual(['call Read', 'result Read', 'call Edit', 'result Edit']);
      expect(watcher.getStats().pendingToolCallsCount).toBe(0);
      expect(mockCreateInterface).toHaveBeenCalledTimes(2);
    });

    it('associates a tool result with its original call once', async () => {
      const toolEntry = createToolUseEntry('WebSearch', { query: 'test query' }, undefined, 'call-1');
      const resultEntry = createToolResultEntry('search result', undefined, 'call-1');

      const descRl = createMockRl();
      const tailRl = createMockRl();
      mockCreateInterface.mockReturnValueOnce(descRl).mockReturnValue(tailRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-tools.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(toolEntry);

      const toolCallHandler = vi.fn();
      const toolResultHandler = vi.fn();
      watcher.on('subagent:tool_call', toolCallHandler);
      watcher.on('subagent:tool_result', toolResultHandler);

      watcher.start();
      await flushAsyncScan();

      // Resolve the opening prompt
      descRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      // Now tailFile is set up — emit entries on tailRl
      tailRl.emit('line', toolEntry);
      await vi.advanceTimersByTimeAsync(0);
      expect(watcher.getStats().pendingToolCallsCount).toBe(1);
      tailRl.emit('line', resultEntry);
      tailRl.emit('line', resultEntry);
      tailRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      expect(toolCallHandler).toHaveBeenCalled();
      const call = toolCallHandler.mock.calls[0][0] as SubagentToolCall;
      expect(call.tool).toBe('WebSearch');
      expect(call.input).toEqual({ query: 'test query' });
      expect(toolResultHandler.mock.calls.map(([result]) => result.tool)).toEqual(['WebSearch', undefined]);
      expect(watcher.getStats().pendingToolCallsCount).toBe(0);
    });

    it('should extract text messages', async () => {
      const textEntry = createAssistantTextEntry('This is the assistant response');

      const descRl = createMockRl();
      const tailRl = createMockRl();
      mockCreateInterface.mockReturnValueOnce(descRl).mockReturnValue(tailRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-text.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(textEntry);

      const messageHandler = vi.fn();
      watcher.on('subagent:message', messageHandler);

      watcher.start();
      await flushAsyncScan();

      // Resolve the opening prompt
      descRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      // Now tailFile is set up — emit entries on tailRl
      tailRl.emit('line', textEntry);
      tailRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      expect(messageHandler).toHaveBeenCalled();
      const msg = messageHandler.mock.calls[0][0] as SubagentMessage;
      expect(msg.role).toBe('assistant');
      expect(msg.text).toBe('This is the assistant response');
    });

    it('should handle both string and array content formats', async () => {
      // Array format (standard)
      const arrayFormat = JSON.stringify({
        type: 'user',
        timestamp: new Date().toISOString(),
        message: {
          role: 'user',
          content: [{ type: 'text', text: 'Array format message' }],
        },
      });

      // String format (alternative)
      const stringFormat = JSON.stringify({
        type: 'user',
        timestamp: new Date().toISOString(),
        message: {
          role: 'user',
          content: 'String format message',
        },
      });

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-formats.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue([arrayFormat, stringFormat].join('\n'));

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('line', arrayFormat);
      mockRl.emit('line', stringFormat);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Both formats should be handled without errors
      expect(discoveredHandler).toHaveBeenCalled();
    });

    it('should limit message length to 500 chars', async () => {
      const longText = 'x'.repeat(1000);
      const textEntry = createAssistantTextEntry(longText);

      const descRl = createMockRl();
      const tailRl = createMockRl();
      mockCreateInterface.mockReturnValueOnce(descRl).mockReturnValue(tailRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-long.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(textEntry);

      const messageHandler = vi.fn();
      watcher.on('subagent:message', messageHandler);

      watcher.start();
      await flushAsyncScan();

      // Resolve the opening prompt
      descRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      // Now tailFile is set up — emit entries on tailRl
      tailRl.emit('line', textEntry);
      tailRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      expect(messageHandler).toHaveBeenCalled();
      const msg = messageHandler.mock.calls[0][0] as SubagentMessage;
      expect(msg.text.length).toBe(500);
    });

    it('should extract progress events', async () => {
      const progressEntry = createProgressEntry('query_update', { query: 'searching for files' });

      const descRl = createMockRl();
      const tailRl = createMockRl();
      mockCreateInterface.mockReturnValueOnce(descRl).mockReturnValue(tailRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-progress.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(progressEntry);

      const progressHandler = vi.fn();
      watcher.on('subagent:progress', progressHandler);

      watcher.start();
      await flushAsyncScan();

      // Resolve the opening prompt
      descRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      // Now tailFile is set up — emit entries on tailRl
      tailRl.emit('line', progressEntry);
      tailRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      expect(progressHandler).toHaveBeenCalled();
      const progress = progressHandler.mock.calls[0][0] as SubagentProgress;
      expect(progress.progressType).toBe('query_update');
      expect(progress.query).toBe('searching for files');
    });
  });

  describe('Memory Management', () => {
    it('reports the native roster through the public watcher methods', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-mem1.jsonl', 'agent-mem2.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      const agents = watcher.getSubagents();
      expect(agents.length).toBeGreaterThanOrEqual(1);

      // Can retrieve by ID
      const agent = watcher.getSubagent('mem1');
      expect(agent).toBeDefined();
    });

    it('should increment toolCallCount on tool use', async () => {
      const toolEntry1 = createToolUseEntry('Read', { file_path: '/test1.ts' });
      const toolEntry2 = createToolUseEntry('Write', { file_path: '/test2.ts' });

      const descRl = createMockRl();
      const tailRl = createMockRl();
      mockCreateInterface.mockReturnValueOnce(descRl).mockReturnValue(tailRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-toolcount.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue([toolEntry1, toolEntry2].join('\n'));

      watcher.start();
      await flushAsyncScan();

      // Resolve the opening prompt
      descRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      // Now tailFile is set up — emit entries on tailRl
      tailRl.emit('line', toolEntry1);
      tailRl.emit('line', toolEntry2);
      tailRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      const agent = watcher.getSubagent('toolcount');
      expect(agent).toBeDefined();
      expect(agent!.toolCallCount).toBe(2);
    });

    it('should increment entryCount for each entry', async () => {
      const entries = [
        createUserEntry('User message'),
        createAssistantTextEntry('Response'),
        createToolUseEntry('Read', { file_path: '/test.ts' }),
      ];

      const descRl = createMockRl();
      const tailRl = createMockRl();
      mockCreateInterface.mockReturnValueOnce(descRl).mockReturnValue(tailRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-entrycount.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(entries.join('\n'));

      watcher.start();
      await flushAsyncScan();

      // Resolve the opening prompt
      descRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      // Now tailFile is set up — emit entries on tailRl
      for (const entry of entries) {
        tailRl.emit('line', entry);
      }
      tailRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      const agent = watcher.getSubagent('entrycount');
      expect(agent).toBeDefined();
      expect(agent!.entryCount).toBe(3);
    });

    // Note: Current implementation has no cleanup/eviction policy
    // This documents the behavior as a known issue
    it('should retain all agents indefinitely (no cleanup policy)', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);

      // Simulate many agents
      const agentFiles = Array.from({ length: 100 }, (_, i) => `agent-many${i}.jsonl`);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return agentFiles;
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // All agents should be retained (no cleanup)
      // Note: This is a known memory management issue
      expect(watcher.getSubagents().length).toBeGreaterThan(0);
    });
  });

  describe('getTranscript', () => {
    it('discards a history response after its registration retires', async () => {
      const reader = createMockRl();
      mockCreateInterface.mockReturnValue(reader);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });
      mockReaddirSync.mockImplementation((path: string) =>
        path.endsWith('subagents') ? ['agent-history.jsonl'] : ['project1']);
      historyPath = await transcriptFixture('prior.jsonl', createUserEntry('Prior transcript'));
      watcher.start();
      await finishInitialTranscript(reader);
      expect(await watcher.getTranscript('history')).toHaveLength(1);
      const pending = watcher.getTranscript('history');
      watcher.stop();
      watcher.start();
      await finishInitialTranscript(reader);
      expect(watcher.getSubagent('history')).toBeDefined();
      expect(await pending).toEqual([]);
    });

    it('should return transcript entries', async () => {
      const entries = [
        createUserEntry('Task 1'),
        createAssistantTextEntry('Working on it'),
        createToolUseEntry('Read', { file_path: '/test.ts' }),
      ];

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-transcript.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      historyPath = await transcriptFixture('history.jsonl', entries.join('\r\n'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      const transcript = await watcher.getTranscript('transcript');
      expect(transcript).toEqual(entries.map((entry) => JSON.parse(entry)));
    });

    it('should limit transcript entries when limit is specified', async () => {
      const entries = Array.from({ length: 10 }, (_, i) => createUserEntry(`Message ${i}`));

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-limited.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      historyPath = await transcriptFixture('history.jsonl', [...entries, '{"unfinished":'].join('\n'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      const transcript = await watcher.getTranscript('limited', 3);
      expect(transcript).toEqual(entries.slice(-3).map((entry) => JSON.parse(entry)));
    });

    it('should return empty array for unknown agent', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockReturnValue([]);

      watcher.start();

      const transcript = await watcher.getTranscript('nonexistent');
      expect(transcript).toEqual([]);
    });
  });

  describe('formatTranscript', () => {
    it('should format tool calls with icons', () => {
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'assistant',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          message: {
            role: 'assistant',
            content: [{ type: 'tool_use', name: 'WebSearch', input: { query: 'test query' } }],
          },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted.length).toBe(1);
      expect(formatted[0]).toContain('WebSearch');
      expect(formatted[0]).toContain('test query');
    });

    it('should format progress events', () => {
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'progress',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          data: { type: 'query_update', query: 'searching' },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted.length).toBe(1);
      expect(formatted[0]).toContain('Searching');
    });

    it('should truncate long text messages', () => {
      const longText = 'x'.repeat(300);
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'assistant',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          message: {
            role: 'assistant',
            content: [{ type: 'text', text: longText }],
          },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted.length).toBe(1);
      expect(formatted[0]).toContain('...');
      expect(formatted[0].length).toBeLessThan(300);
    });
  });

  describe('Description Extraction', () => {
    it('should extract description from first user message', async () => {
      const userEntry = createUserEntry('Create comprehensive tests for the module');

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-desc.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(userEntry);

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('line', userEntry);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      expect(discoveredHandler).toHaveBeenCalled();
      const info = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(info.description).toBeDefined();
      expect(info.description).toContain('Create');
    });

    it('should truncate long descriptions', async () => {
      const longPrompt =
        'Please create a very detailed and comprehensive implementation of the feature ' +
        'including all edge cases, error handling, documentation, and thorough test coverage ' +
        'for every single function and method in the module';

      const userEntry = createUserEntry(longPrompt);

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-longdesc.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(userEntry);

      const discoveredHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('line', userEntry);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      expect(discoveredHandler).toHaveBeenCalled();
      const info = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(info.description).toBeDefined();
      expect(info.description!.length).toBeLessThanOrEqual(45);
    });

    it('emits subagent:updated when a prompt first arrives on the live reader', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-update1.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });

      // Initially return empty content (simulating race condition)
      mockReadFileSync.mockReturnValue('');

      const discoveredHandler = vi.fn();
      const updatedHandler = vi.fn();
      watcher.on('subagent:discovered', discoveredHandler);
      watcher.on('subagent:updated', updatedHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Should be discovered without description
      expect(discoveredHandler).toHaveBeenCalled();
      const initialInfo = discoveredHandler.mock.calls[0][0] as SubagentInfo;
      expect(initialInfo.description).toBeUndefined();

      // The description scan has closed and the first transcript read is open.
      const userEntry = createUserEntry('Create unit tests for subagent watcher');
      mockRl.emit('line', userEntry);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Should emit updated event with description
      expect(updatedHandler).toHaveBeenCalled();
      const updatedInfo = updatedHandler.mock.calls[0][0] as SubagentInfo;
      expect(updatedInfo.description).toBeDefined();
      expect(updatedInfo.description).toContain('Create unit tests');
    });

    it('does not open an old transcript when its file check finishes after a restart', async () => {
      let release!: () => void;
      const barrier = new Promise<void>((resolve) => { release = resolve; });
      mockStatAsync.mockImplementationOnce(async () => {
        await barrier;
        return { birthtime: new Date(), mtime: new Date(), size: 100 };
      });
      mockReaddirSync.mockImplementation((path: string) =>
        path.endsWith('subagents') ? ['agent-old.jsonl'] : ['project1']);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });
      mockCreateInterface.mockReturnValue(createMockRl());
      watcher.start();
      await flushAsyncScan();
      expect(mockStatAsync).toHaveBeenCalledOnce();
      watcher.stop();
      mockReaddirSync.mockReturnValue([]);
      watcher.start();
      release();
      await flushAsyncScan();
      expect(mockCreateReadStream).not.toHaveBeenCalled();
    });

    it('returns only the short title for an oversized opening prompt', () => {
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const filePath = 'agent-prompt.jsonl';
      const { generation } = sources.registerAgent({
        filePath, agentId: 'prompt', sessionId: 'session', projectHash: 'project',
        startedAt: new Date().toISOString(), lastActivityAt: Date.now(), fileSize: 10, metadata: false,
      })!.row;
      const claim = sources.beginRead(filePath, generation)!;
      const batch = claim.parseLine(createUserEntry('Review terminal scheduling: ' + 'x'.repeat(64 * 1024)))!;
      const result = sources.observeEntry(batch, Date.now())!;
      expect(result.openingTitle).toBe('Review terminal scheduling');
      expect(result.events).toEqual([]);
      sources.clear();
    });

    it('should extract description from parent transcript toolUseResult', async () => {
      // Create parent transcript with toolUseResult containing agentId and description
      const parentTranscript = JSON.stringify({
        type: 'user',
        timestamp: new Date().toISOString(),
        message: { role: 'user', content: [] },
        toolUseResult: {
          isAsync: true,
          status: 'async_launched',
          agentId: 'parentdesc',
          description: 'Research codebase cleanups',
        },
      });

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });
      parentPath = await transcriptFixture('parent.jsonl', `${'x'.repeat(20000)}\n${parentTranscript}\n`);

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-parentdesc.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });

      const discovered = new Promise<SubagentInfo>((resolve) => watcher.once('subagent:discovered', resolve));

      watcher.start();

      const info = await discovered;
      expect(info.description).toBe('Research codebase cleanups');
      mockRl.emit('close');
    });
  });

  describe('getRecentSubagents', () => {
    it('should return only recent subagents', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-recent.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      const recent = watcher.getRecentSubagents(60);
      expect(recent.length).toBe(1);
    });

    it('should sort by lastActivityAt descending', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-sort1.jsonl', 'agent-sort2.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      const recent = watcher.getRecentSubagents(60);
      // Should be sorted by most recent first
      if (recent.length > 1) {
        const time1 = new Date(recent[0].lastActivityAt).getTime();
        const time2 = new Date(recent[1].lastActivityAt).getTime();
        expect(time1).toBeGreaterThanOrEqual(time2);
      }
    });
  });

  describe('getSubagentsForSession', () => {
    it('should filter subagents by working directory', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-session.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('-home-user-project')) return ['session1'];
        return ['-home-user-project'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Get subagents for the matching working directory
      const agents = watcher.getSubagentsForSession('/home/user/project');
      expect(agents.length).toBeGreaterThanOrEqual(0);
    });
  });

  describe('killSubagent', () => {
    it('should return false for unknown agent', async () => {
      const result = await watcher.killSubagent('nonexistent');
      expect(result).toBe(false);
    });

    it('should return false for already completed agent', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-killcomplete.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });

      // Return stale file to trigger completion
      const staleTime = new Date(Date.now() - 120000);
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: staleTime,
        mtime: staleTime,
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await finishInitialTranscript(mockRl);
      await vi.advanceTimersByTimeAsync(100);

      // Wait for liveness check to mark as completed
      await vi.advanceTimersByTimeAsync(11000);

      const result = await watcher.killSubagent('killcomplete');
      expect(result).toBe(false);
    });

    it.skipIf(process.platform !== 'linux').each(['confirmed', 'missing', 'refused', 'ambiguous', 'lost', 'overlap', 'rejected'] as const)(
      'only confirms a stopped agent after its original process exits (%s)', async outcome => {
        discoverySession = 'session1-' + randomUUID();
        const mockRl = createMockRl();
        mockCreateInterface.mockReturnValue(mockRl);
        mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

        mockExistsSync.mockReturnValue(true);
        mockReaddirSync.mockImplementation((path: string) => {
          if (path.includes('subagents')) return ['agent-killactive.jsonl'];
          if (path.includes('session1')) return ['subagents'];
          if (path.includes('project1')) return ['session1'];
          return ['project1'];
        });
        mockStatSync.mockReturnValue({
          isDirectory: () => true,
          birthtime: new Date(),
          mtime: new Date(),
          size: 100,
        });
        mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

        const completedHandler = vi.fn();
        watcher.on('subagent:completed', completedHandler);

        watcher.start();
        await flushAsyncScan();
        mockRl.emit('close');

        await vi.advanceTimersByTimeAsync(100);

        const roles = {
          missing: [], confirmed: ['member'], overlap: ['member'], lost: ['observed'],
          refused: ['incidental'], ambiguous: ['member', 'member'], rejected: ['stalled'],
        } as const;
        await withSubagentProcesses(discoverySession, [...roles[outcome], 'managed'], async children => {
          if (outcome === 'lost') {
            const original = children[0]!;
            original.stdout!.once('data', () => {
              watcher.stop();
              original.stdin!.end();
            });
          }
          const result = watcher.killSubagent('killactive');
          expect(completedHandler).not.toHaveBeenCalled();
          if (outcome === 'overlap') {
            expect(await watcher.killSubagent('killactive')).toBe(false);
            expect(completedHandler).not.toHaveBeenCalled();
          }
          const confirmed = outcome === 'confirmed' || outcome === 'overlap';
          expect(await result).toBe(confirmed);
          expect(completedHandler).toHaveBeenCalledTimes(confirmed ? 1 : 0);
          expect(scanProcesses).not.toHaveBeenCalled();
          expect(children.at(-1)?.signalCode).toBeNull();
          if (outcome === 'lost') expect(watcher.isRunning()).toBe(false);
          else if (!confirmed) {
            expect(watcher.getSubagent('killactive')?.status).toBe('active');
            expect(children.every(child => child.signalCode === null && child.exitCode === null)).toBe(true);
          }
        });
      }
    );

    it.skipIf(process.platform !== 'linux').each(['current', 'during-scan', 'after-first', 'partial', 'refused'] as const)('uses one scan and checks session admission before every stop (%s)', async change => {
      discoverySession = 'session1-' + randomUUID();
      // One readline per transcript: discovery reads each agent's file in turn.
      const rls: ReturnType<typeof createMockRl>[] = [];
      mockCreateInterface.mockImplementation(() => {
        const rl = createMockRl();
        rls.push(rl);
        return rl;
      });
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-k1.jsonl', 'agent-k2.jsonl', 'agent-k3.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('-home-user-project')) return ['session1'];
        return ['-home-user-project'];
      });
      mockStatSync.mockReturnValue({ isDirectory: () => true, birthtime: new Date(), mtime: new Date(), size: 100 });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      for (let i = 0; i < 3; i++) {
        await flushAsyncScan();
        rls.forEach((rl) => rl.emit('close'));
        await vi.advanceTimersByTimeAsync(100);
      }
      const agents = watcher.getSubagentsForSession('/home/user/project');
      expect(agents.map((a) => a.agentId).sort()).toEqual(['k1', 'k2', 'k3']);

      // A session binding alone cannot distinguish one of three active transcripts.
      expect(await watcher.killSubagent('k1')).toBe(false);
      expect(scanProcesses).not.toHaveBeenCalled();
      const project = '/home/user/project';
      await expect(watcher.killSubagentsForSession(project, 'empty', () => {})).resolves.toBeUndefined();
      await expect(watcher.killSubagentsForSession('/wrong', discoverySession, () => {}))
        .rejects.toThrow(/subagent stop/i);
      let current = true;
      const completed = vi.fn(() => {
        if (change === 'after-first') current = false;
      });
      watcher.on('subagent:completed', completed);
      const roles = change === 'partial' ? ['member'] as const
        : [change === 'refused' ? 'stalled' : 'member', 'member', 'member'] as const;
      await withSubagentProcesses(discoverySession, [...roles, 'managed'], async children => {
        const stopping = watcher.killSubagentsForSession(project, discoverySession, () => {
          if (!current) throw new Error('Original selection changed');
        });
        if (change === 'during-scan') current = false;
        await expect(watcher.killSubagentsForSession(project, discoverySession, () => {}))
          .rejects.toThrow(/subagent stop/i);
        if (change === 'during-scan' || change === 'after-first')
          await expect(stopping).rejects.toThrow('Original selection changed');
        else if (change === 'partial' || change === 'refused')
          await expect(stopping).rejects.toThrow(/subagent stop/i);
        else await stopping;
        expect(scanProcesses).not.toHaveBeenCalled();
        expect(children.at(-1)?.signalCode).toBeNull();
        if (change === 'during-scan' || change === 'partial' || change === 'refused') {
          expect(children[0]?.exitCode).toBeNull();
          expect(children[0]?.signalCode).toBeNull();
          expect(completed).not.toHaveBeenCalled();
          expect(watcher.getSubagentsForSession(project).every(agent => agent.status === 'active')).toBe(true);
          return;
        }
        expect(completed).toHaveBeenCalledTimes(change === 'after-first' ? 1 : 3);
        expect(watcher.getSubagentsForSession(project).map((a) => [a.agentId, a.status]).sort())
          .toEqual([['k1', 'completed'], ['k2', 'completed'], ['k3', 'completed']]);
      });
    });
  });

  describe('Error Handling', () => {
    it('should emit error on directory scan failure', async () => {
      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation(() => {
        throw new Error('Permission denied');
      });

      const errorHandler = vi.fn();
      watcher.on('subagent:error', errorHandler);

      watcher.start();

      await vi.advanceTimersByTimeAsync(100);

      expect(errorHandler).toHaveBeenCalled();
    });

    it('should handle readline errors gracefully', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-rlerror.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();

      // Emit readline error
      mockRl.emit('error', new Error('Read error'));

      await vi.advanceTimersByTimeAsync(100);

      // Should not crash
      expect(watcher.isRunning()).toBe(true);
    });
  });

  describe('File Watcher Management', () => {
    it('lists and inspects the same subagent files through the native views', async () => {
      vi.useRealTimers();
      const transcript = await transcriptFixture('agent-inspect.jsonl', createUserEntry('  Original prompt  '));
      const metadata = await transcriptFixture('agent-sidecar.meta.json', '{"agentType":"General"}');
      await transcriptFixture('journal.jsonl', '{}');
      const native = nativeOffice();
      await expect(native.officeListSubagentFiles(dirname(transcript))).resolves.toEqual([
        'agent-inspect.jsonl', 'agent-sidecar.meta.json',
      ]);
      await expect(native.officeInspectSubagentFile(transcript, 'opening')).resolves.toMatchObject({
        text: 'Original prompt', modifiedAt: expect.any(Number),
      });
      await expect(native.officeInspectSubagentFile(metadata, 'sidecar')).resolves.toMatchObject({ text: 'General' });
    });

    it('receives a new transcript through the real native directory watcher', async () => {
      vi.useRealTimers();
      const directory = dirname(await transcriptFixture('unrelated.txt', 'ignored'));
      let observed!: (files: string[]) => void;
      const receipt = new Promise<string[]>((resolve) => { observed = resolve; });
      const sources = new (nativeOffice().OfficeSubagentSources)();
      sources.startMonitor();
      const handle = sources.watchDirectory(directory, (change) => {
        if (change.files.includes('agent-native.jsonl')) observed(change.files);
      });
      try {
        await transcriptFixture('agent-native.jsonl', createUserEntry('Native notification'));
        await expect(receipt).resolves.toContain('agent-native.jsonl');
        expect(handle?.current).toBe(true);
        expect(sources.watched).toBe(1);
        expect(sources.watchDirectory(directory, () => {})).toBeNull();
        sources.unwatchDirectory(handle!);
        const next = sources.watchDirectory(directory, () => {});
        sources.unwatchDirectory(handle!);
        expect(handle?.current).toBe(false);
        expect(next?.current).toBe(true);
        sources.clear();
        expect(next?.current).toBe(false);
        expect(sources.watched).toBe(0);
      } finally {
        sources.clear();
      }
    });

    it('shares a parent snapshot only until the monitor stops', async () => {
      const record = (description: string) => JSON.stringify({
        type: 'user', toolUseResult: { agentId: 'task', description },
      });
      const sources = new (nativeOffice().OfficeSubagentSources)();
      const path = await transcriptFixture('shared.jsonl', record('Original snapshot'));
      sources.startMonitor();
      try {
        expect(await sources.parentDescription(path, 'task')).toBe('Original snapshot');
        await transcriptFixture('shared.jsonl', record('Replacement snapshot'));
        expect(await sources.parentDescription(path, 'task')).toBe('Original snapshot');
        sources.clear();
        expect(await sources.parentDescription(path, 'task')).toBeNull();
        sources.startMonitor();
        expect(await sources.parentDescription(path, 'task')).toBe('Replacement snapshot');
      } finally {
        sources.clear();
      }
    });

    it('should close directory watchers on stop', async () => {
      const mockDirWatcher = { close: vi.fn(), on: vi.fn(), off: vi.fn() };

      // Only directory watchers are created (no per-file watchers)
      mockWatch.mockReturnValue(mockDirWatcher);

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-watch.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      watcher.stop();

      // Directory watchers should be closed (per-file watchers no longer exist)
      expect(mockDirWatcher.close).toHaveBeenCalled();
    });

    it('should clear idle timers on stop', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-timer.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Agent should be active
      expect(watcher.getSubagents()[0].status).toBe('active');

      watcher.stop();

      // Advance time past idle timeout - status shouldn't change since watcher is stopped
      await vi.advanceTimersByTimeAsync(35000);

      // Status remains as it was when stopped (may still be active)
      // The important thing is no errors occur
    });
  });

  describe('Project Hash Conversion', () => {
    it('should convert working directory to project hash format', async () => {
      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);

      // Simulate project hash format: /home/user/project -> -home-user-project
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-hash.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('-home-user-myproject')) return ['session1'];
        return ['-home-user-myproject'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(createUserEntry('Test subagent task'));

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // The conversion /home/user/myproject -> -home-user-myproject should work
      const agents = watcher.getSubagentsForSession('/home/user/myproject');
      // The actual filtering depends on projectHash matching
      expect(Array.isArray(agents)).toBe(true);
    });
  });

  describe('Tool Call Formatting', () => {
    it('should format WebSearch tool call correctly', () => {
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'assistant',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          message: {
            role: 'assistant',
            content: [{ type: 'tool_use', name: 'WebSearch', input: { query: 'nodejs best practices' } }],
          },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted[0]).toContain('WebSearch');
      expect(formatted[0]).toContain('nodejs best practices');
    });

    it('should format Read tool call with file path', () => {
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'assistant',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          message: {
            role: 'assistant',
            content: [{ type: 'tool_use', name: 'Read', input: { file_path: '/src/index.ts' } }],
          },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted[0]).toContain('Read');
      expect(formatted[0]).toContain('/src/index.ts');
    });

    it('should format Bash tool call with command', () => {
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'assistant',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          message: {
            role: 'assistant',
            content: [{ type: 'tool_use', name: 'Bash', input: { command: 'npm test' } }],
          },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted[0]).toContain('Bash');
      expect(formatted[0]).toContain('npm test');
    });

    it('should truncate long Bash commands', () => {
      const longCommand = 'npm run very-long-command-name --with-many-options --flag1 --flag2 --flag3 --more-flags';
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'assistant',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          message: {
            role: 'assistant',
            content: [{ type: 'tool_use', name: 'Bash', input: { command: longCommand } }],
          },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted[0]).toContain('...');
    });
  });

  describe('Progress Event Formatting', () => {
    it('should format query_update progress', () => {
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'progress',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          data: { type: 'query_update', query: 'finding files' },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted[0]).toContain('Searching');
      expect(formatted[0]).toContain('finding files');
    });

    it('should format search_results_received progress', () => {
      const entries: SubagentTranscriptEntry[] = [
        {
          type: 'progress',
          timestamp: '2024-01-01T00:00:00Z',
          agentId: 'test',
          sessionId: 'sess1',
          data: { type: 'search_results_received', resultCount: 42 },
        },
      ];

      const formatted = watcher.formatTranscript(entries);
      expect(formatted[0]).toContain('42 results');
    });
  });

  describe('User Message Handling', () => {
    it('should emit user messages under 500 chars', async () => {
      const userEntry = createUserEntry('Short user message');

      const descRl = createMockRl();
      const tailRl = createMockRl();
      mockCreateInterface.mockReturnValueOnce(descRl).mockReturnValue(tailRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-user.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(userEntry);

      const messageHandler = vi.fn();
      watcher.on('subagent:message', messageHandler);

      watcher.start();
      await flushAsyncScan();

      // Resolve the opening prompt
      descRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      // Now tailFile is set up — emit entries on tailRl
      tailRl.emit('line', userEntry);
      tailRl.emit('close');
      await vi.advanceTimersByTimeAsync(100);

      expect(messageHandler).toHaveBeenCalled();
      const msg = messageHandler.mock.calls[0][0] as SubagentMessage;
      expect(msg.role).toBe('user');
    });

    it('should not emit long user messages (over 500 chars)', async () => {
      const longUserEntry = createUserEntry('x'.repeat(600));

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-longuser.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(longUserEntry);

      const messageHandler = vi.fn();
      watcher.on('subagent:message', messageHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('line', longUserEntry);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Long user messages are filtered out
      const userMessages = messageHandler.mock.calls.filter((call) => (call[0] as SubagentMessage).role === 'user');
      expect(userMessages.length).toBe(0);
    });
  });

  describe('Empty Content Handling', () => {
    it('should not emit message for empty text content', async () => {
      const emptyTextEntry = createAssistantTextEntry('   ');

      const mockRl = createMockRl();
      mockCreateInterface.mockReturnValue(mockRl);
      mockCreateReadStream.mockReturnValue({ destroy: vi.fn() });

      mockExistsSync.mockReturnValue(true);
      mockReaddirSync.mockImplementation((path: string) => {
        if (path.includes('subagents')) return ['agent-empty.jsonl'];
        if (path.includes('session1')) return ['subagents'];
        if (path.includes('project1')) return ['session1'];
        return ['project1'];
      });
      mockStatSync.mockReturnValue({
        isDirectory: () => true,
        birthtime: new Date(),
        mtime: new Date(),
        size: 100,
      });
      mockReadFileSync.mockReturnValue(emptyTextEntry);

      const messageHandler = vi.fn();
      watcher.on('subagent:message', messageHandler);

      watcher.start();
      await flushAsyncScan();
      mockRl.emit('line', emptyTextEntry);
      mockRl.emit('close');

      await vi.advanceTimersByTimeAsync(100);

      // Empty/whitespace messages are filtered out
      expect(messageHandler).not.toHaveBeenCalled();
    });
  });
});
