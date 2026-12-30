import { sessionTerminalFixture } from '../helpers/session-terminal-fixture.js';
import {issueInputAdmission, TerminalInputUnconfirmedError} from '../../src/terminal-input-outcome.js';
import {nativeOffice, type NativeInputSubject} from '../../src/owner-auth/native-module.js';
import type { ProviderHookReport } from '../../src/provider-hook-report.js';
import {acceptProviderReport, issueSessionProviderLease, type SessionProviderLease} from '../../src/session-provider-lease.js';
/**
 * Shared MockSession for tests that need terminal simulation.
 * Used by route and subagent tests.
 */
import { EventEmitter } from 'node:events';
import {getCli} from '../../src/config/cli-registry/registry.js';
import { vi } from 'vitest';
import type { HookEventType, SessionWriteOptions, PromptCacheStatus, SessionAttachmentHistoryItem, SessionStatus, SessionRemote, SessionMode } from '../../src/types.js';
import type { ProviderHoldClaim, ProviderHoldReconciliation } from '../../src/provider-hold-reconcile.js';
import type { NativeCompactionReport, NativeReplayInput, NativeSessionContextReset, NativeSessionTerminal, NativeTerminalReplay } from '../../src/owner-auth/native-module.js';

/**
 * Mock session with terminal simulation and input receipt controls.
 */
export class MockSession extends EventEmitter {
  id: string;
  declare owner?: string;
  workingDir: string = '/tmp/test-workdir';
  /**
   * Mirrors `Session.remote` — set to a `SessionRemote` to model a remote-SSH case,
   * whose `workingDir` is an absolute path on ANOTHER host. File routes must read it
   * over ssh instead of with local `fs` (#415).
   */
  remote?: SessionRemote;
  /** Mirrors Session.attachmentHistory (the attachment panel's source of truth). */
  attachmentHistory: SessionAttachmentHistoryItem[] = [];
  /** Mirrors Session.getAttachmentHistoryForPersist(). */
  getAttachmentHistoryForPersist(): SessionAttachmentHistoryItem[] {
    return this.attachmentHistory;
  }

  prepareTerminalReplay(replay: NativeTerminalReplay, input: NativeReplayInput) {
    return replay.compose({ ...input, recording: this.terminalBuffer });
  }
  /**
   * The REAL union, deliberately. This used to be `'idle' | 'working'`, and
   * `'working'` is not a `SessionStatus` at all — so `signalForStatus()` fell to its
   * `default: null` branch in every route test and the busy / stopped / error halves
   * of the immediate-resolve mapping had zero coverage while appearing to be tested.
   */
  status: SessionStatus = 'idle';
  /** `null` once the PTY is gone (or before it has ever started) — see `pid` in Session. */
  pid: number | null = 12345;
  isWorking: boolean = false;
  /**
   * Mirrors Session.watching — what the pane's footer says is still running in the
   * background. An idle prompt from such a session opens acknowledged, so the routes
   * need to be able to set it.
   */
  watching: string | null = null;
  /** Mirrors Session.promptCache / setPromptCache (fed by POST /api/status-telemetry). */
  promptCache: PromptCacheStatus | null = null;
  setPromptCache(status: PromptCacheStatus): boolean {
    const changed = JSON.stringify(status) !== JSON.stringify(this.promptCache);
    this.promptCache = status;
    return changed;
  }
  private _activeChildProcesses: { pid: number; command: string }[] = [];
  writeBuffer: string[] = [];
  terminalBuffer: string = '';
  /** Mirrors Session.lastSubmitAt — the response viewer credits history entries by it. */
  get lastSubmitAt(): number {
    return this.hookState.lastSubmitAt;
  }
  set lastSubmitAt(at: number) {
    this.hookState.restoreSubmission(at);
  }
  /** Mirrors Session.claudeSessionId — the conversation the viewer reads. */
  claudeSessionId: string | null = null;
  /** Mirrors Session.claudeSessionIdIsFirstHand — set only by a hook adoption. */
  claudeSessionIdIsFirstHand: boolean = false;
  /** Mirrors Session.claudeSessionChain — oldest first, current last. */
  claudeSessionChain: string[] = [];

  /** Mirrors Session.adoptClaudeSessionId, including the first-hand chain rule. */
  adoptClaudeSessionId(newId: string, options: { firstHand?: boolean } = {}) {
    const idChanged = Boolean(newId) && this.claudeSessionId !== newId;
    const tailChanged = Boolean(newId && options.firstHand) && this.claudeSessionChain.at(-1) !== newId;
    if (options.firstHand) {
      this.claudeSessionIdIsFirstHand = true;
      if (tailChanged) {
        const existing = this.claudeSessionChain.indexOf(newId);
        if (existing !== -1) this.claudeSessionChain.splice(existing, 1);
        this.claudeSessionChain.push(newId);
      }
    }
    if (idChanged) {
      this.claudeSessionId = newId;
      this.claudeSessionIdIsFirstHand = options.firstHand === true;
    }
    return { idChanged, tailChanged, recordChanged: idChanged || tailChanged };
  }

  observeProviderHookConversation(event: HookEventType, id?: string) {
    const conversation = new (nativeOffice().OfficeSessionConversation)(
      { sessionId: this.claudeSessionId ?? '' }, this.claudeSessionChain, false,
    );
    conversation.useLaunchAlias(this.claudeSessionId ?? '');
    const change = conversation.observeProviderHook(this.hookState, event, Date.now(), performance.now(), id);
    if (id) {
      this.claudeSessionId = conversation.id;
      this.claudeSessionIdIsFirstHand = conversation.firstHand;
      this.claudeSessionChain = [...conversation.chain];
    }
    if (change.idChanged) this.promptCache = null;
    return change;
  }

  /** Mirrors Session.markPromptSubmitted. */
  markPromptSubmitted(): void {
    this.lastSubmitAt = Date.now();
  }

  /** Mirrors Session.trackUserInput (the send-key route feeds it around the write path). */
  trackUserInput(_data: string): void {}
  refusesAgentDecisionInput(_data: string): boolean { return false; }

  private _muxName: string | null = null;

  constructor(id: string = 'mock-session-id') {
    super();
    this.id = id;
    this._muxName = `reverie-test-${id.slice(0, 8)}`;
  }

  /**
   * Set to simulate a session whose PTY is gone: both write paths report failure,
   * which is the state in which input used to disappear silently.
   */
  failWrites = false;

  /** Direct PTY write (used by session.write()). Mirrors the real boolean return. */
  write(data: string, options?: SessionWriteOptions): boolean {
    if (this.failWrites || (options?.admitted && !options.admitted())) return false;
    this.writeBuffer.push(data);
    return true;
  }

  /** Successful input is confirmed by default; receipt tests can opt out explicitly. */
  submitOutcome: 'submitted' | 'stranded' | 'unverified' | 'none' = 'submitted';

  /** Write via mux. */
  async writeViaMux(data: string, options?: SessionWriteOptions): Promise<boolean> {
    if (this.failWrites || (options?.admitted && !options.admitted())) return false;
    this.writeBuffer.push(data);
    if (this.submitOutcome !== 'none') options?.onOutcome?.(this.submitOutcome);
    return true;
  }

  /** Exactly-once input dedup — mirrors Session.shouldApplyInput so route tests
   *  exercising the reliable-delivery path behave like production. */
  private _appliedInputSeq = new Map<string, number>();
  lastInputSeq(clientId: string): number {return this._appliedInputSeq.get(clientId) ?? 0;}
  forgetInputSeq(clientId: string, seq: number): void {
    if (this._appliedInputSeq.get(clientId) === seq) this._appliedInputSeq.set(clientId, seq - 1);
  }

  inputSeqSpent(clientId: string, seq: number): boolean {const last = this._appliedInputSeq.get(clientId); return last !== undefined && seq <= last;}
  shouldApplyInput(clientId: string, seq: number): boolean {
    const last = this._appliedInputSeq.get(clientId);
    if (last !== undefined && seq <= last) return false;
    this._appliedInputSeq.set(clientId, seq);
    return true;
  }

  /** Get the last written data */
  get lastWrite(): string | undefined {
    return this.writeBuffer[this.writeBuffer.length - 1];
  }

  /** Clear the write buffer */
  clearWriteBuffer(): void {
    this.writeBuffer = [];
  }

  /** Check if a specific command was written */
  hasWritten(pattern: string | RegExp): boolean {
    return this.writeBuffer.some((data) => (typeof pattern === 'string' ? data.includes(pattern) : pattern.test(data)));
  }

  // ========== Terminal Output Simulation ==========

  /** Simulate raw terminal output */
  simulateTerminalOutput(data: string): void {
    this.terminalBuffer += data;
    this.emit('terminal', data);
  }

  /** Simulate prompt appearing (legacy fallback signal) */
  simulatePrompt(): void {
    this.simulateTerminalOutput('\u276f ');
    this.status = 'idle';
    this.emit('idle');
  }

  /** Simulate ready state with definitive indicator (legacy) */
  simulateReady(): void {
    this.simulateTerminalOutput('\u21b5 send');
    this.status = 'idle';
    this.emit('idle');
  }

  /**
   * Simulate completion message (primary idle detection in Claude Code 2024+).
   * This triggers the multi-layer detection flow.
   */
  simulateCompletionMessage(duration: string = '2m 46s'): void {
    this.simulateTerminalOutput(`\u273b Worked for ${duration}`);
    this.status = 'idle';
  }

  /** Simulate working state with spinner */
  simulateWorking(text: string = 'Thinking'): void {
    this.simulateTerminalOutput(`${text}... \u280b`);
    // 'busy' is what the real Session sets while a turn is in flight; the old
    // 'working' here was the event name, not a status value.
    this.status = 'busy';
    this.emit('working');
  }

  /** Simulate /clear completion */
  simulateClearComplete(): void {
    this.simulateTerminalOutput('conversation cleared');
    setTimeout(() => this.simulateCompletionMessage(), 50);
  }

  /** Simulate /init completion */
  simulateInitComplete(): void {
    this.simulateTerminalOutput('Analyzing CLAUDE.md...');
    setTimeout(() => this.simulateCompletionMessage(), 100);
  }

  /**
   * Simulate plan mode approval prompt.
   * This triggers auto-accept detection.
   */
  simulatePlanModePrompt(): void {
    this.simulateTerminalOutput(
      'Would you like to proceed with this plan?\n' + '\u276f 1. Yes\n' + '  2. No\n' + '  3. Type your own\n'
    );
  }

  /**
   * Simulate elicitation dialog (AskUserQuestion).
   * This should block auto-accept.
   */
  simulateElicitationDialog(): void {
    this.simulateTerminalOutput('What would you like to name the new file?\n' + '> ');
  }

  /** Simulate token count display */
  simulateTokenCount(tokens: number | string): void {
    const formatted =
      typeof tokens === 'number' ? (tokens >= 1000 ? `${(tokens / 1000).toFixed(1)}k` : String(tokens)) : tokens;
    this.simulateTerminalOutput(`${formatted} tokens used`);
  }

  /** Simulate ANSI escape codes */
  simulateAnsiOutput(text: string, color: 'green' | 'red' | 'blue' = 'green'): void {
    const codes: Record<string, string> = {
      green: '\x1b[32m',
      red: '\x1b[31m',
      blue: '\x1b[34m',
    };
    this.simulateTerminalOutput(`${codes[color]}${text}\x1b[0m`);
  }

  /** Clear terminal buffer */
  clearTerminalBuffer(): void {
    this.terminalBuffer = '';
  }

  // ========== Session Lifecycle ==========

  /** Simulate session closing */
  close(): void {
    this.emit('exit', 0);
    this.removeAllListeners();
  }

  /** Get mux name (for mux-based operations) */
  get muxName(): string | null {
    return this._muxName;
  }

  /**
   * Mirrors `Session.usesMux`. True by default because that is the normal
   * configuration, and it is what makes a route's pane-liveness probe reachable:
   * `session.pid` is the tmux ATTACH CLIENT, so a mux-backed session's worker can be
   * dead while `pid` is still a live number.
   */
  usesMux: boolean = true;

  /** Check for active child processes (mock returns configurable list) */
  getActiveChildProcesses(): { pid: number; command: string }[] {
    return this._activeChildProcesses;
  }

  /** Set active child processes for testing */
  setActiveChildProcesses(processes: { pid: number; command: string }[]): void {
    this._activeChildProcesses = processes;
  }

  // ========== Route-test conveniences ==========

  /** Session display name */
  name: string = 'test-session';

  /** Session color tag */
  color: string = 'default';

  /** CLI mode */
  mode: string = 'claude';
  /** This existing-running-transport fixture has no new provider-start proof. */
  admitHookReport(): 'refused' | 'legacy-attachment' | 'supervised' {
    const capability = getCli(this.mode)?.capabilities.hooks;
    return capability === 'supervised' ? 'supervised' : capability === 'always' ? 'legacy-attachment' : 'refused';
  }
  notifyAttachedHook(): boolean {
    return false;
  }

  /** This synthetic existing transport never owns a private restored-provider view. */
  providerDispatchHeld = false;
  /** Mirrors Session.reconcileProviderHold(): what the next terminal check finds. The default leaves a hold standing. */
  providerHoldReading: ProviderHoldReconciliation = { outcome: 'held', reason: 'provider-not-visible' };
  providerHoldLastReconciliation?: ProviderHoldReconciliation;
  providerPresence?: 'screen' | 'owner';
  get providerInputHeld(): boolean { return this.providerDispatchHeld && this.providerPresence === undefined; }
  reconcileProviderHold = vi.fn(async (claim: ProviderHoldClaim = 'auto'): Promise<ProviderHoldReconciliation> => {
    if (!this.providerDispatchHeld) return { outcome: 'not-held' };
    const result: ProviderHoldReconciliation =
      claim === 'not-running' ? { outcome: 'not-running', evidence: 'owner-attested' } : this.providerHoldReading;
    this.providerPresence = result.outcome === 'confirmed' && result.source !== 'engine-view' ? result.source : undefined;
    this.providerHoldLastReconciliation = result;
    return result;
  });
  private terminalInputError?: TerminalInputUnconfirmedError;
  get terminalInputHeld(): boolean {return this.terminalInputError !== undefined;}
  holdUnconfirmedInput(cause?: unknown): TerminalInputUnconfirmedError {
    return this.terminalInputError ??= cause instanceof TerminalInputUnconfirmedError ? cause : new TerminalInputUnconfirmedError(cause);
  }
  private inputSubject?: {identity: () => boolean; token: NativeInputSubject};
  captureInputAdmission(caller?: () => boolean): () => boolean {
    const epoch = this.providerEpoch, mode = this.mode, owner = this.owner;
    const identity = () => this.providerEpoch === epoch && this.mode === mode && this.owner === owner;
    if (!this.inputSubject?.identity()) this.inputSubject = {identity, token: new (nativeOffice().OfficeInputSubject)()};
    return issueInputAdmission(this.inputSubject.token, () => !this.providerInputHeld && !this.terminalInputHeld && (!caller || caller()) && identity());
  }
  private providerEpoch = 0;
  private currentProvider(currentOwner: () => boolean) {
    const {providerEpoch, mode, owner} = this;
    const { identity, hooks } = this.hookFixture;
    if ((identity.owner ?? undefined) !== owner) {
      identity.assignOwner(owner);
      hooks.restoreAttachment();
    }
    return {hooks, current: () => currentOwner() && this.providerEpoch === providerEpoch
      && this.mode === mode && this.owner === owner};
  }

  acceptHookReport(report: ProviderHookReport, presented: unknown, currentOwner: () => boolean) {
    const {hooks, current} = this.currentProvider(currentOwner);
    return acceptProviderReport(this, hooks, report, presented, current);
  }

  captureApprovalProviderLease(currentOwner: () => boolean = () => true): SessionProviderLease {
    const {hooks, current} = this.currentProvider(currentOwner);
    const approval = hooks.captureApproval(true, 'always')!;
    return issueSessionProviderLease(this, () => current() && hooks.approvalCurrent(approval, true, 'always'), approval);
  }

  /** Mirrors Session.setMode (POST /api/sessions/:id/mode). */
  private modeRuntime?: import('../../src/owner-auth/native-module.js').NativeSessionRuntime;
  private runtimeForSelection() {
    if (this.modeRuntime?.mode !== this.mode) {
      this.modeRuntime = new (nativeOffice().OfficeSessionRuntime)(this.mode as SessionMode, this.mode !== 'shell');
    }
    return this.modeRuntime;
  }

  captureRuntimeSelection() {
    const runtime = this.runtimeForSelection();
    const generation = runtime.generation();
    const modelWrites = this.setCustomModel.mock.calls.length;
    return () => this.mode === runtime.mode && runtime === this.modeRuntime && runtime.generationCurrent(generation)
      && modelWrites === this.setCustomModel.mock.calls.length;
  }

  prepareModeSwitch(target: SessionMode) {
    const change = this.runtimeForSelection().modeSwitch(target);
    return {
      change,
      select: (current: () => boolean) => {
        if (!change.select(current(), target !== 'shell')) return false;
        this.publishModeSelection(target);
        return true;
      },
      restore: (current: () => boolean) => {
        if (!change.restore(current(), change.original !== 'shell')) return false;
        this.publishModeSelection(change.original);
        return true;
      },
    };
  }

  publishModeSelection = vi.fn((mode: string) => {
    this.hookFixture.hooks.restoreAttachment();
    this.providerEpoch++;
    this.mode = mode;
  });

  setMode = vi.fn((mode: string) => {
    this.modeRuntime?.select(mode as SessionMode, mode !== 'shell');
    this.publishModeSelection(mode);
  });

  /** Mirrors Session.openCodeThread / setOpenCodeThread (PUT /api/sessions/:id/opencode-thread). */
  openCodeConfig: { continueSession?: string; forkSession?: boolean } | undefined = undefined;
  get openCodeThread(): string | undefined {
    return this.openCodeConfig?.continueSession || undefined;
  }
  setOpenCodeThread = vi.fn((thread: string) => {
    if (this.mode !== 'opencode') throw new Error('Only an OpenCode session has a thread');
    if (this.openCodeConfig?.forkSession === true) throw new Error('This session forks its thread on every start');
    this.openCodeConfig = { ...this.openCodeConfig, continueSession: thread };
  });

  /** Text output buffer (stripped of ANSI) */
  textOutput: string = '';

  /** Structured messages */
  messages: unknown[] = [];

  /** Error buffer */
  errorBuffer: string = '';

  /** Currently active tools */
  activeTools: unknown[] = [];

  /** Token tracking */
  inputTokens: number = 0;
  outputTokens: number = 0;
  totalCost: number = 0;

  /** Return a state-like object for route handlers */
  toState(): Record<string, unknown> {
    return {
      id: this.id,
      workingDir: this.workingDir,
      status: this.status,
      name: this.name,
      color: this.color,
      mode: this.mode,
      muxName: this._muxName,
      pinned: this.pinned || undefined,
      pinnedAt: this.pinned ? (this.pinnedAt ?? undefined) : undefined,
    };
  }

  /** Auto-resume on usage limit (token pause control) */
  autoResumeEnabled: boolean = false;
  autoResumeAt: number | null = null;
  isLimitPaused: boolean = false;
  private providerFixture?: ReturnType<typeof sessionTerminalFixture>;
  private get hookFixture() {
    if (!this.providerFixture) {
      this.providerFixture = sessionTerminalFixture();
      this.providerFixture.hooks.restoreAttachment();
    }
    return this.providerFixture;
  }
  private get hookState(): NativeSessionTerminal {
    return this.hookFixture.terminal;
  }
  get compactingSince(): number | null {
    return this.hookState.compactingSince ?? null;
  }
  noteCompaction(report: NativeCompactionReport): boolean {
    return this.hookState.noteCompaction(report, Date.now(), performance.now());
  }
  get contextReset(): NativeSessionContextReset {
    return this.hookState.contextReset;
  }
  noteContextReset(cause: Exclude<NativeSessionContextReset['cause'], 'none'>): void {
    this.hookState.noteContextReset(cause, Date.now());
  }
  setAutoResume = vi.fn((enabled: boolean) => {
    this.autoResumeEnabled = enabled;
    if (!enabled) this.autoResumeAt = null;
  });

  /** Pin state (COD-139) */
  pinned: boolean = false;
  pinnedAt: number | null = null;
  setPinned = vi.fn((pinned: boolean) => {
    this.pinned = pinned;
    this.pinnedAt = pinned ? Date.now() : null;
  });

  /** Check if session is busy */
  isBusy = vi.fn(() => false);

  /** Set session color */
  setColor = vi.fn((c: string) => {
    const tab = new (nativeOffice().OfficeSessionTab)(this.name);
    if (!tab.setColor(c)) return false;
    this.color = tab.color;
    return true;
  });

  takeClaudeTitle = vi.fn(() => undefined);
  renameIfChanged = vi.fn((name: string) => {
    if (this.name === name) return false;
    this.name = name;
    return true;
  });

  /** Custom Model Endpoint Profiles (docs/custom-model-endpoints-plan.md) */
  customModel: { endpointId: string; modelId: string; label?: string } | undefined = undefined;
  docker: unknown = undefined;
  private _mockCustomModel:
    | {
        endpointId: string;
        modelId: string;
        label?: string;
        envKeys: string[];
        configDir?: string;
        launchModel?: string;
      }
    | undefined;
  setCustomModel = vi.fn(
    (
      next:
        | {
            endpointId: string;
            modelId: string;
            label?: string;
            envKeys: string[];
            configDir?: string;
            launchModel?: string;
          }
        | undefined,
      _envOverrides?: Record<string, string>
    ): { removedEnvKeys: string[]; previousConfigDir: string | undefined } => {
      const previous = this._mockCustomModel;
      this._mockCustomModel = next;
      this.customModel = next ? { endpointId: next.endpointId, modelId: next.modelId, label: next.label } : undefined;
      return { removedEnvKeys: previous?.envKeys ?? [], previousConfigDir: previous?.configDir };
    }
  );
  restartCli = vi.fn(async () => true);
  getCustomModelForPersist = vi.fn(() => this._mockCustomModel);
  /** Mirrors Session.noteReportedModel: the statusline route records the CLI's model. */
  reportedModel: { model: string; source: 'statusline' | 'screen' } | null = null;
  noteReportedModel = vi.fn((source: 'statusline' | 'screen', raw: unknown): boolean => {
    if (typeof raw !== 'string' || !raw.trim()) return false;
    if (this.reportedModel?.model === raw && this.reportedModel.source === source) return false;
    this.reportedModel = { model: raw, source };
    return true;
  });

  /** Stub for sendInput */
  sendInput = vi.fn();

  /** Stub for resize */
  resize = vi.fn();

  /** Stubs for the desktop sizing claims used by resize arbitration */
  claimDesktopSizing = vi.fn();
  releaseDesktopSizing = vi.fn();
  noteDesktopActivity = vi.fn();

  /** Stub for runPrompt */
  assertProviderLaunchAdmission = vi.fn(() => {});
  assertRestartCliPreflight = vi.fn(() => {});
  runPrompt = vi.fn(async () => {});

  /** Stub for startInteractive */
  startInteractive = vi.fn(async () => {});

  /** Stub for resetRespawnBreaker (COD-118) */
  resetRespawnBreaker = vi.fn();

  /** Stub for startShell */
  startShell = vi.fn(async () => {});

  /** Stub for compact */
  compact = vi.fn();

  /** Stub for getTextOutput */
  getTextOutput = vi.fn(() => '');

  /** Stub for getMessages */
  getMessages = vi.fn(() => []);
}

/**
 * Generate realistic terminal output for testing.
 * Must match the patterns used in MockSession's simulate* methods.
 */
export const terminalOutputs = {
  /** Standard completion message */
  completion(duration: string = '2m 46s'): string {
    return `\n\u273b Worked for ${duration}\n  123.4k tokens used\n`;
  },

  /** Working spinner output */
  working(activity: string = 'Thinking'): string {
    return `${activity}... \u280b`;
  },

  /** Plan mode prompt */
  planMode(question: string = 'Would you like to proceed?'): string {
    return [`\n${question}\n`, '\u276f 1. Yes\n', '  2. No\n', '  3. Type your own\n'].join('');
  },

  /** Prompt character */
  prompt(): string {
    return '\n\u276f ';
  },

  /** Token count display */
  tokens(count: number): string {
    const formatted =
      count >= 1000000
        ? `${(count / 1000000).toFixed(1)}M`
        : count >= 1000
          ? `${(count / 1000).toFixed(1)}k`
          : String(count);
    return `  ${formatted} tokens\n`;
  },

  /** Large output for buffer testing */
  largeOutput(sizeKb: number = 100): string {
    const baseText = 'Lorem ipsum dolor sit amet. '.repeat(100);
    const repetitions = Math.ceil((sizeKb * 1024) / baseText.length);
    return baseText.repeat(repetitions).slice(0, sizeKb * 1024);
  },

  /** ANSI colored output */
  ansiColored(text: string): string {
    return `\x1b[32m${text}\x1b[0m`;
  },
};

/**
 * Convenience factory.
 */
export function createMockSession(id?: string): MockSession {
  return new MockSession(id);
}
