/**
 * The tmux effects of a real front's terminal owner on a private tmux socket: what a manager behind the front asks,
 * carried out by Rust. For tests of the effects themselves against a real tmux.
 */
import type { FrontChannel } from '../../src/rust-front/front.js';
import { TerminalLane } from '../../src/rust-front/terminals.js';
import { ownerTransport, TmuxEffects, type EffectTransport } from '../../src/rust-front/tmux-effects.js';
import { startBehindFront } from './front.js';

export interface FrontTmuxEffects {
  effects: TmuxEffects;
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
    effects: new TmuxEffects(transport),
    close: async () => {
      lane.close();
      await channel?.finish(10_000).catch(() => undefined);
      delete process.env.REVERIE_TMUX_SOCKET;
    },
  };
}
