/**
 * The tmux effects of a real front's terminal owner on a private tmux socket: what a manager behind the front asks,
 * carried out by Rust. For tests of the effects themselves against a real tmux.
 */
import { expect } from 'vitest';
import type { FrontChannel } from '../../src/rust-front/front.js';
import { TerminalLane } from '../../src/rust-front/terminals.js';
import { ownerTransport, TmuxEffects, type EffectTransport } from '../../src/rust-front/tmux-effects.js';
import { startBehindFront } from './front.js';

export interface FrontTmuxEffects {
  effects: TmuxEffects;
  lane: TerminalLane;
  transport: EffectTransport;
  close(): Promise<void>;
}

/** Start a front whose owner works on tmux socket `socket`, and reach its effects over a terminal lane. */
export async function frontTmuxEffects(socket: string): Promise<FrontTmuxEffects> {
  // The owner names its socket from the front's environment, which the front takes from this process.
  process.env.REVERIE_TMUX_SOCKET = socket;
  let channel: FrontChannel | undefined;
  await startBehindFront({
    start: async (front) => {
      channel = front;
    },
  });
  const lane = new TerminalLane();
  const transport = ownerTransport(lane);
  return {
    transport,
    lane,
    effects: new TmuxEffects(transport),
    close: async () => {
      lane.close();
      await channel?.finish(10_000).catch(() => undefined);
      delete process.env.REVERIE_TMUX_SOCKET;
    },
  };
}

/** Probe the Rust owner's private socket through the current registered session. */
export async function expectMouseModeForLayout(
  lane: TerminalLane,
  tmux: (...args: string[]) => string,
  target: string
) {
  const mouseMode = () => tmux('show-options', '-v', '-t', target, 'mouse').trim();
  const layoutWait = { interval: 100, timeout: 10_000 };
  // Test mode skips the production start during mux restoration.
  await lane.mouseModeWatch(500);
  try {
    await expect.poll(mouseMode, layoutWait).toBe('off');
    const splitPane = tmux('split-window', '-d', '-P', '-F', '#{pane_id}', '-t', target, 'sleep 600').trim();
    try {
      await expect.poll(mouseMode, layoutWait).toBe('on');
    } finally {
      tmux('kill-pane', '-t', splitPane);
    }
    await expect.poll(mouseMode, layoutWait).toBe('off');
  } finally {
    await lane.mouseModeWatch(null);
  }
}
