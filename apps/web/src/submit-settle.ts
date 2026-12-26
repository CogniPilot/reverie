/**
 * Submitting typed or pasted text in an agent CLI pane: let the paste settle, press Enter as its own keystroke, check that a
 * turn started, and press Enter once more if it did not.
 *
 * A long delivery reaches the CLI as one fast burst of keys (`send-keys -l`) or a bracketed paste. Codex and OpenCode fold such
 * a burst into a `[Pasted Content N chars]` chip and keep treating keys as part of the paste for a short window after the last
 * one; an Enter that lands inside that window (the old fixed 50 ms / 100 ms gap) becomes a newline in the paste, nothing
 * submits, and the next deliveries pile up in the composer. Short text never trips the burst detector, so it keeps the old gap.
 *
 * Pure apart from the injected IO, so the timing and the single retry are unit-tested with a fake mux
 * (test/submit-settle.test.ts).
 */
import { AsyncLocalStorage } from 'node:async_hooks';
import { cliInputProtocol } from './cli-input-protocol.js';
import { nativeOffice, type NativeSubmitFlowOutcome } from './owner-auth/native-module.js';

/**
 * The longest text Codex takes reliably as a burst of keys. Measured on codex-cli 0.163.0 (2026-10-29, real pane, mock model):
 * up to 1000 characters one Enter submits; past 1024 its paste-burst detector shows a `[Pasted Content 1024 chars]` chip and
 * holds the rest of the burst unseen until more keys arrive, so the first Enters only release held text, the composer never
 * represents the whole prompt, the verifier cannot claim it and the delivery strands in the composer (the junk owners found in
 * debug terminals). A bracketed paste of the same text is one chip that a single Enter submits, idle or mid-turn.
 */
export { CODEX_KEY_BURST_MAX_CHARS } from './config/cli-registry/stock.js';

/** Does this text go to a pane of `mode` as a bracketed paste rather than keys? Text with control characters is always typed. */
export function pastesInsteadOfKeys(mode: string, text: string): boolean {
  return nativeOffice().officePastesInsteadOfKeys(text, cliInputProtocol(mode).keyBurstMaxChars);
}

/** The longest wait before Enter for text of `length` characters (the floor applies to short text). */
export function settleBudgetMs(length: number, floorMs?: number): number {
  return nativeOffice().officePasteSettleBudget(length, floorMs);
}

export interface SubmitSettleIo {
  /** Press Enter once, as its own tmux command. */
  sendEnter(): Promise<unknown>;
  /** The pane's visible text, or null when it cannot be read. Read right before a key is decided on. */
  capture(): string | null;
  /**
   * The same read without holding the event loop while the pane answers. Used by the polls that only watch the pane
   * (a paste settling, a turn starting); every read that decides whether a key is sent stays `capture`, so nothing
   * can run between that read and the key.
   */
  captureAsync?(): Promise<string | null>;
  sleep(ms: number): Promise<void>;
  log?(message: string): void;
}

/** A read made only to watch the pane: off the event loop when the io can. */
function watch(io: SubmitSettleIo): Promise<string | null> | string | null {
  return io.captureAsync ? io.captureAsync() : io.capture();
}

/** Apply the native settle schedule to the original pane. */
export async function waitForPasteSettle(io: SubmitSettleIo, length: number, floorMs?: number): Promise<number> {
  const pending = new (nativeOffice().OfficePasteSettle)(length, floorMs);
  let step = pending.advance(null);
  while (step) {
    await io.sleep(step.delayMs);
    step = pending.advance(step.readPane ? await watch(io) : null);
  }
  return pending.waitedMs;
}

export interface TurnSignals {
  /** The CLI's composer glyph (registry `workDetect.promptGlyph`); empty when it declares none. */
  glyph?: string;
  /** The CLI's busy line (registry `workDetect.workingLine`, a regex source); empty when it declares none. */
  workingLine?: string;
}

export type SubmitOutcome = NativeSubmitFlowOutcome;

interface SubmitOptions {
  label: string;
  requireEmpty: boolean;
  stillIdle?: () => boolean;
  fromEmpty?: boolean;
  typeText?: () => Promise<unknown>;
}

/** Apply the native submission instructions to the original pane. */
async function runSubmit(io: SubmitSettleIo, text: string, signals: TurnSignals, options: SubmitOptions): Promise<SubmitOutcome> {
  const submit = new (nativeOffice().OfficeSubmitFlow)({
    text,
    ...signals,
    requireEmpty: options.requireEmpty,
    stillIdle: options.stillIdle !== undefined,
    gated: writeGateActive(),
    fromEmpty: options.fromEmpty,
  });
  let step = submit.start();
  for (;;) {
    for (const line of step.logs) io.log?.(`${options.label}: ${line}`);
    switch (step.action) {
      case 'capture':
        step = submit.screen(io.capture());
        break;
      case 'watch':
        step = submit.screen(await watch(io));
        break;
      case 'check-gate':
        step = submit.gate(gateOpen(options.stillIdle));
        break;
      case 'type-text':
        if (!options.typeText) throw new Error('Terminal submit expects a text writer');
        step = submit.typed((await options.typeText()) !== false);
        break;
      case 'sleep':
        await io.sleep(step.delayMs);
        step = submit.slept();
        break;
      case 'press-enter':
        await io.sendEnter();
        step = submit.enterSent();
        break;
      case 'done':
        if (step.finish.typedUnsent) markTypedUnsent(step.finish.typedSeen);
        return step.finish.outcome;
    }
  }
}

/** Press Enter for text that is already in the composer and has settled. */
export function submitAndConfirm(io: SubmitSettleIo, text: string, signals: TurnSignals, label = 'pane', fromEmptyComposer = false, requireOwnership = false, stillIdle?: () => boolean): Promise<SubmitOutcome> {
  return runSubmit(io, text, signals, { label, requireEmpty: requireOwnership, stillIdle, fromEmpty: fromEmptyComposer });
}

/**
 * A write's own gate, carried by the async call that makes the write rather than by the mux layer's options, so it reaches
 * the keys whatever sits between the session and this helper. The session opens one around an idle-only wake (still idle)
 * and a capacity retry (not paused by a plan move); a gate that closes stops the keys still to come.
 */
const writeGate = new AsyncLocalStorage<{ open: () => boolean; typedUnsent: boolean; typedSeen: boolean }>();
/**
 * Runs `write` under `gate`; `typedUnsent` says its text went in but the gate withheld Enter, so it sits unsent, and
 * `typedSeen` that the composer was seen holding exactly that text.
 */
export async function withWriteGate<T>(gate: () => boolean, write: () => Promise<T>): Promise<{ result: T; typedUnsent: boolean; typedSeen?: true }> {
  const store = { open: gate, typedUnsent: false, typedSeen: false };
  const result = await writeGate.run(store, write);
  return { result, typedUnsent: store.typedUnsent, ...(store.typedSeen ? { typedSeen: true as const } : {}) };
}
/** Whether the current async call is a gated write; any key shape other than a gated text + Enter must refuse it. */
export function writeGateActive(): boolean {
  return writeGate.getStore() !== undefined;
}
/** Only this async write's settled text may be classified as deliberately left unsent. */
export function writeGateTypedUnsent(): boolean {
  return writeGate.getStore()?.typedUnsent === true;
}
function gateOpen(stillIdle?: () => boolean): boolean {
  return (stillIdle ? stillIdle() : true) && (writeGate.getStore()?.open() ?? true);
}
/** Whether the current write's own gate, if it has one, is open now: a typer with its own key sequence checks it at each key. */
export function writeGateOpen(): boolean {
  return gateOpen();
}
/**
 * Records that the current gated write's text went in but its gate withheld Enter: unsent, so nothing may press Enter for it.
 * `seen`: the composer was read holding exactly that text.
 */
export function markTypedUnsent(seen = false): void {
  const store = writeGate.getStore();
  if (!store) return;
  store.typedUnsent = true;
  store.typedSeen ||= seen;
}

/** The generic (non-OpenCode) delivery: type the text, let it settle, then Enter as a separate keystroke, confirmed. */
export function typeAndSubmit(
  io: SubmitSettleIo & { typeText(text: string): Promise<unknown> },
  text: string,
  signals: TurnSignals,
  label = 'pane',
  requireEmptyComposer = false,
  stillIdle?: () => boolean
): Promise<SubmitOutcome> {
  return runSubmit(io, text, signals, { label, requireEmpty: requireEmptyComposer, stillIdle, typeText: () => io.typeText(text) });
}
