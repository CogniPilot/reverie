/**
 * The terminal owner as the mux manager reaches it: the Rust owner behind the front
 * (`reverie_application::office_terminals`), over the terminal lanes.
 *
 * The owner holds the registry and its publication, reads tmux for pane exits and reconciliation, and carries out
 * every tmux effect. The console keeps no second registry, writes no `mux-sessions.json` and runs no tmux command of
 * its own: a console without the front's terminal lanes has no terminal owner and refuses to build a manager.
 */
import type { MuxSession } from '../mux-interface.js';
import { resolveCliBinDir } from '../utils/cli-resolver.js';
import { LanePublication, type MuxPublication } from './mux-publication.js';
import { LaneRegistry, type MuxRegistry } from './mux-registry.js';
import { terminalStateInFront, type OwnerPaneExit, type OwnerRegistration } from './terminal-state.js';
import type { PaneLiveness } from '../signal-target.js';
import type { MuxReconciliation, TerminalLane, ProbeResult } from './terminals.js';
import { TmuxEffects, ownerTransport, type EffectTransport } from './tmux-effects.js';
import { AttachmentTap } from './terminal-attachments.js';

/** What the owner announces to the manager. */
export interface OwnerEvents {
  /** A pane exit read finished. */
  paneExits(): void;
  /** A row the owner dropped because tmux showed its session gone. */
  vanished(sessionId: string): void;
  /** A row the owner removed when it ended the session, as the manager last held it. */
  ended(sessionId: string, row: MuxSession): void;
}

export interface TerminalOwner {
  readonly attachments?: AttachmentTap;
  readonly awaitSessionPaneDeadline?: (handle: number, deadline: number, delayMs: number) => Promise<boolean>;
  readonly awaitSessionProbe?: (handle: number, probe: number) => Promise<ProbeResult>;
  readonly sessionPaneDocument?: (request: Record<string, unknown>) => Promise<unknown>;
  readonly awaitClaudeStartup?: (recording: number, attempt: number) => Promise<boolean>;
  readonly awaitSessionDialog?: (handle: number, deadline: number, delayMs: number) => Promise<boolean>;
  readonly registeredLiveness?: (name: string, registration: OwnerRegistration) => Promise<PaneLiveness>;
  readonly effects: EffectTransport;
  readonly registry: MuxRegistry;
  readonly publication: MuxPublication;
  resolveCliBinDir: typeof resolveCliBinDir;
  /** Note each registered session's pane, drop the ones whose tmux session is gone and register unknown ones. */
  reconcile(): Promise<MuxReconciliation>;
  /** The exit the owner's reads recorded for the pane named `muxName`. */
  paneExit(muxName: string): OwnerPaneExit | undefined;
  /** Forget the exit recorded for a pane that is being replaced. */
  clearPaneExit(muxName: string): void;
  /** Read pane exits now; the owner publishes what it found before it answers. */
  paneExitsRefresh(): Promise<void>;
  /** Read pane exits at this interval and announce each read. `null` stops it. */
  paneExitsWatch(intervalMs: number | null): Promise<void>;
  mouseModeWatch(intervalMs: number | null): Promise<void>;
  listen(events: OwnerEvents): void;
}

/** The Rust owner behind the front, over `lane`. */
export function laneOwner(lane: TerminalLane): TerminalOwner {
  const effects = ownerTransport(lane);
  const commands = new TmuxEffects(effects);
  const registry = new LaneRegistry(commands);
  return {
    attachments: new AttachmentTap(lane),
    awaitSessionPaneDeadline: (handle, deadline, delayMs) => lane.awaitSessionPaneDeadline(handle, deadline, delayMs),
    awaitSessionProbe: (handle, probe) => lane.awaitSessionProbe(handle, probe),
    sessionPaneDocument: (request) => lane.sessionPaneDocument(request),
    awaitClaudeStartup: (recording, attempt) => lane.awaitClaudeStartup(recording, attempt),
    awaitSessionDialog: (handle, deadline, delayMs) => lane.awaitSessionDialog(handle, deadline, delayMs),
    registeredLiveness: (name, registration) => commands.registeredLiveness(name, registration),
    effects,
    registry,
    publication: new LanePublication(registry, lane),
    resolveCliBinDir,
    reconcile: () => lane.muxReconcile(),
    paneExit: (muxName) => registry.exit(muxName),
    clearPaneExit: (muxName) => registry.clearExit(muxName),
    paneExitsRefresh: () => lane.paneExitsRefresh(),
    paneExitsWatch: (intervalMs) => lane.paneExitsWatch(intervalMs),
    mouseModeWatch: (intervalMs) => lane.mouseModeWatch(intervalMs),
    listen(events) {
      lane.onPaneExits(() => events.paneExits());
      registry.onVanished((sessionId) => events.vanished(sessionId));
      registry.onEnded((sessionId, row) => events.ended(sessionId, row));
      // Reading the registry brings it up to the owner's, which announces each session the owner ended.
      lane.onMuxEnded(() => {
        try {
          registry.keys();
        } catch (err) {
          // The next read of the registry announces it.
          console.error('[TerminalOwner] The registry could not be read after an end:', err);
        }
      });
    },
  };
}

type Factory = (lane?: TerminalLane) => TerminalOwner;
let substitute: Factory | undefined;

/**
 * Have managers built without the front's terminal state take their owner from `next`: a test's fake owner. The
 * returned function puts back the one it replaced.
 */
export function useTerminalOwner(next: Factory): () => void {
  const previous = substitute;
  substitute = next;
  return () => {
    if (substitute === next) substitute = previous;
  };
}

/** The terminal owner a manager built on `lane` reaches. */
export function terminalOwner(lane?: TerminalLane): TerminalOwner {
  if (lane && terminalStateInFront()) return laneOwner(lane);
  if (substitute) return substitute(lane);
  throw new Error('Office terminals need the front: the console keeps no terminal registry of its own');
}
