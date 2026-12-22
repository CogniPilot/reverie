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
import { composerGlyphVerified, composerIsEmpty, promptStillInComposer } from './session-submit-verifier.js';
import { stripAnsi } from './utils/index.js';

/** Text up to this long keeps the old fixed gap before Enter: it is typed, not pasted, and must not be slowed. */
export const SHORT_TEXT_CHARS = 120;
/** The old gap between text and Enter on the key path. */
export const SHORT_SETTLE_MS = 50;
/** A long burst waits at least this long: past the paste-burst window CLIs keep open after the last key (Codex ~120 ms). */
export const SETTLE_MIN_MS = 150;
/** Extra wait per character of a long burst, so a big paste gets time to render. */
export const SETTLE_MS_PER_CHAR = 0.5;
/** Never wait longer than this for a paste to settle. */
export const SETTLE_MAX_MS = 2_000;
/** How often the pane is read while a long paste settles; two equal reads in a row mean it stopped changing. */
export const SETTLE_POLL_MS = 50;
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
  const limit = cliInputProtocol(mode).keyBurstMaxChars;
  // eslint-disable-next-line no-control-regex
  return limit !== undefined && text.length > limit && !/[\u0000-\u001f\u007f-\u009f]/.test(text);
}

/** After Enter, the pane is read this often, up to the window, for signs that a turn started. */
export const CONFIRM_POLL_MS = 100;
export const CONFIRM_WINDOW_MS = 1_000;
/**
 * A write that owns the composer waits up to this long for its typed text to show there before it decides on Enter. A busy
 * or CPU-starved CLI can paint the keys late; Enter is never pressed for text the pane does not show.
 */
const TEXT_SHOW_WINDOW_MS = 1_000;

/** The longest wait before Enter for text of `length` characters (the floor applies to short text). */
export function settleBudgetMs(length: number, floorMs: number = SHORT_SETTLE_MS): number {
  if (length <= SHORT_TEXT_CHARS) return floorMs;
  return Math.max(floorMs, Math.min(SETTLE_MAX_MS, Math.round(SETTLE_MIN_MS + length * SETTLE_MS_PER_CHAR)));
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

/**
 * Wait until a just-typed text has settled. Short text waits the fixed `floorMs`. Long text waits at least SETTLE_MIN_MS, then
 * until two pane reads in a row agree, never past settleBudgetMs. Returns the time waited.
 */
/** A read made only to watch the pane: off the event loop when the io can. */
function watch(io: SubmitSettleIo): Promise<string | null> | string | null {
  return io.captureAsync ? io.captureAsync() : io.capture();
}

export async function waitForPasteSettle(io: SubmitSettleIo, length: number, floorMs: number = SHORT_SETTLE_MS): Promise<number> {
  const budget = settleBudgetMs(length, floorMs);
  if (length <= SHORT_TEXT_CHARS) {
    await io.sleep(budget);
    return budget;
  }
  const first = Math.min(budget, Math.max(floorMs, SETTLE_MIN_MS));
  await io.sleep(first);
  let waited = first;
  let prev = await watch(io);
  while (waited < budget) {
    const step = Math.min(SETTLE_POLL_MS, budget - waited);
    await io.sleep(step);
    waited += step;
    const cur = await watch(io);
    if (cur !== null && cur === prev) break;
    prev = cur;
  }
  return waited;
}

export interface TurnSignals {
  /** The CLI's composer glyph (registry `workDetect.promptGlyph`); empty when it declares none. */
  glyph?: string;
  /** The CLI's busy line (registry `workDetect.workingLine`, a regex source); empty when it declares none. */
  workingLine?: string;
}

/**
 * Did a turn start for `text`? `true`: the composer that held the text before Enter now reads empty, or, for a CLI whose
 * composer this reader is not verified on, the session shows its busy line. `false`: the composer still holds exactly the
 * text, or the CLI has a busy line that has not shown. `undefined`: nothing on screen can say (no pane, no glyph, no busy
 * line, a composer holding other text as well), so no Enter is re-sent.
 *
 * Where the composer can be read (Claude Code, Codex), only the text leaving it is evidence. A busy line is not: Claude Code
 * 2.1.346 keeps an Enter-less line in its composer through a turn the goal loop started, and the office called such writes
 * "submit started" while 20 to 50 lines of its own text piled up unsent (2026-12-19).
 */
export function turnStarted(screen: string | null, text: string, signals: TurnSignals, heldBefore: boolean, fromEmptyComposer = false): boolean | undefined {
  if (screen === null) return undefined;
  const still = signals.glyph ? promptStillInComposer(screen, text, signals.glyph, fromEmptyComposer) : undefined;
  // A historical busy line is not evidence that the current composer was submitted.
  if (still === true) return false;
  if (readsComposer(signals)) return still === false && heldBefore ? true : undefined;
  if (signals.workingLine) {
    try {
      if (new RegExp(signals.workingLine).test(stripAnsi(screen))) return true;
    } catch {
      // A bad pattern from ~/.reverie/clis.json is no evidence either way.
    }
  }
  if (still === false && heldBefore) return true;
  return signals.workingLine ? false : undefined;
}

export type SubmitOutcome = 'started' | 'started-after-retry' | 'not-started' | 'unverified' | 'not-written';

/** This CLI's composer is one the reader is verified on, so the composer itself says whether its text left. */
function readsComposer(signals: TurnSignals): boolean {
  return !!signals.glyph && composerGlyphVerified(signals.glyph);
}

async function watchForTurn(io: SubmitSettleIo, text: string, signals: TurnSignals, heldBefore: boolean, fromEmptyComposer: boolean): Promise<boolean | undefined> {
  let seen: boolean | undefined;
  // A readable composer is watched for the whole window: a frame read mid-repaint says nothing yet.
  const patient = readsComposer(signals);
  for (let waited = 0; waited < CONFIRM_WINDOW_MS; waited += CONFIRM_POLL_MS) {
    await io.sleep(CONFIRM_POLL_MS);
    seen = turnStarted(await watch(io), text, signals, heldBefore, fromEmptyComposer);
    if (seen === true || (seen === undefined && !patient)) return seen;
  }
  return seen;
}

/** Wait for a just-typed text to show as the whole composer; true once it does. */
async function textShown(io: SubmitSettleIo, text: string, signals: TurnSignals, fromEmptyComposer: boolean): Promise<boolean> {
  for (let waited = 0; waited < TEXT_SHOW_WINDOW_MS; waited += CONFIRM_POLL_MS) {
    await io.sleep(CONFIRM_POLL_MS);
    const screen = await watch(io);
    if (screen !== null && promptStillInComposer(screen, text, signals.glyph ?? '', fromEmptyComposer) === true) return true;
  }
  return false;
}

/**
 * Press Enter for `text` that is already in the composer and has settled, then confirm a turn started; when the pane says it
 * did not, press Enter exactly once more. Logs and returns the outcome.
 */
export async function submitAndConfirm(io: SubmitSettleIo, text: string, signals: TurnSignals, label = 'pane', fromEmptyComposer = false, requireOwnership = false, stillIdle?: () => boolean): Promise<SubmitOutcome> {
  const holds = (screen: string | null) =>
    !!signals.glyph && screen !== null && promptStillInComposer(screen, text, signals.glyph, fromEmptyComposer) === true;
  // Enter submits whatever the composer holds. Codex always, and a write that owns the composer (a wake, a capacity retry) in
  // any harness, must see exactly its own text there first: a person typing in between would otherwise have their keys sent
  // with it. Refused, the text stays typed but unsent, so nothing may press Enter for it later.
  const checkOwnership = signals.glyph === '›' || (requireOwnership && ownsComposer(stillIdle));
  let heldBefore = holds(io.capture());
  if (requireOwnership && checkOwnership && !heldBefore) {
    // A pane that paints late gets a moment; the decision is read again right before the key.
    if (!(await textShown(io, text, signals, fromEmptyComposer)) || !gateOpen(stillIdle) || !(heldBefore = holds(io.capture()))) {
      io.log?.(`${label}: the composer never showed exactly the typed text (${text.length} chars): Enter withheld, text left unsent`);
      return withheld();
    }
  }
  await io.sendEnter();
  let outcome: SubmitOutcome;
  const first = await watchForTurn(io, text, signals, heldBefore, fromEmptyComposer);
  if (first === true) outcome = 'started';
  else if (first === undefined) {
    // Nothing shows the text left. A write that owns the composer records it as typed but unsent: it may sit there still.
    if (checkOwnership && requireOwnership) {
      io.log?.(`${label}: no sign the text left the composer after Enter (${text.length} chars): recorded as typed, unsent`);
      return withheld(true);
    }
    outcome = 'unverified';
  } else {
    // A user can edit while the confirm window expires. Recheck complete ownership before retry.
    if (checkOwnership && promptStillInComposer(io.capture() ?? '', text, signals.glyph ?? '', fromEmptyComposer) !== true) return withheld(true);
    // The text is still in the composer and the retry Enter is withheld: unsent, so nothing may press Enter for it later.
    if (!gateOpen(stillIdle)) return withheld(true);
    io.log?.(`${label}: no turn started ${CONFIRM_WINDOW_MS} ms after Enter (${text.length} chars), pressing Enter once more`);
    await io.sendEnter();
    outcome = (await watchForTurn(io, text, signals, heldBefore, fromEmptyComposer)) === true ? 'started-after-retry' : 'not-started';
  }
  io.log?.(`${label}: submit ${outcome} (${text.length} chars)`);
  return outcome;
}

/** Enter withheld with the text in the composer: a gated write records it as typed but unsent. */
function withheld(seen = false): SubmitOutcome {
  markTypedUnsent(seen);
  return 'unverified';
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
/**
 * Whether a write that needs an empty composer also owns it: an idle-only wake (stillIdle) or any write the session runs under
 * its own gate (a capacity retry). An ordinary chat delivery or a person's send has neither.
 */
function ownsComposer(stillIdle?: () => boolean): boolean {
  return stillIdle !== undefined || writeGateActive();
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
export async function typeAndSubmit(
  io: SubmitSettleIo & { typeText(text: string): Promise<unknown> },
  text: string,
  signals: TurnSignals,
  label?: string,
  requireEmptyComposer = false,
  stillIdle?: () => boolean
): Promise<SubmitOutcome> {
  const fromEmptyComposer = !!signals.glyph && composerIsEmpty(io.capture(), signals.glyph);
  // A write that owns the composer (an idle-only wake, a capacity retry) needs a provably empty one whatever the harness.
  if (requireEmptyComposer && (signals.glyph === '›' || ownsComposer(stillIdle)) && !fromEmptyComposer) return 'not-written';
  // The write's gate is decided here, at the keys: re-checked right before the text and again right before Enter. A closed
  // gate after the text withholds Enter and leaves the text unsent; nothing is cleared or typed again.
  if (!gateOpen(stillIdle)) return 'not-written';
  // A typer that stages its text first (a paste buffer) answers false when the gate closed before anything reached the pane.
  if ((await io.typeText(text)) === false) return 'not-written';
  await waitForPasteSettle(io, text.length);
  if (!gateOpen(stillIdle)) {
    const store = writeGate.getStore();
    if (store) store.typedUnsent = true;
    io.log?.(`${label}: the write's gate closed while the text settled (session busy, or a plan move took the composer): Enter withheld, text left unsent`);
    return 'not-written';
  }
  return submitAndConfirm(io, text, signals, label, fromEmptyComposer, requireEmptyComposer, stillIdle);
}
