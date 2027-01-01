/**
 * The console's reader of the terminal owner's published state, against a file in memory: which document a read
 * returns while the owner replaces it, and what makes the state unknown.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { terminalState, useTerminalStateFile, type TerminalStateFile } from '../../src/rust-front/terminals.js';
import { LaneRegistry } from '../../src/rust-front/mux-registry.js';
import { TmuxEffects } from '../../src/rust-front/tmux-effects.js';

const HEADER = 24;
const SLOTS = [4096, 4096 + 16 * 1024 * 1024];
const MARK = Buffer.from('7265766572696531', 'hex');

/** The published file as the owner writes it, with a hook that runs before a chosen read. */
class Published implements TerminalStateFile {
  private readonly header = Buffer.alloc(HEADER);
  private readonly slots = [Buffer.alloc(0), Buffer.alloc(0)];
  private sequence = 0n;
  private slot = 1;
  reads: Array<{ length: number; position: number }> = [];
  /** Called with the number of the read about to be served, counting from one. */
  before?: (read: number) => void;

  publish(document: unknown): void {
    const body = Buffer.from(typeof document === 'string' ? document : JSON.stringify(document));
    this.slot = 1 - this.slot;
    this.slots[this.slot] = body;
    this.sequence += 1n;
    this.header.writeBigUInt64BE(this.sequence, 0);
    this.header.writeUInt32BE(body.length, 8);
    this.header.writeUInt32BE(this.slot, 12);
    MARK.copy(this.header, 16);
  }

  corrupt(change: (header: Buffer) => void): void {
    change(this.header);
  }

  read(buffer: Buffer, length: number, position: number): number {
    this.reads.push({ length, position });
    this.before?.(this.reads.length);
    if (position === 0) return this.header.copy(buffer, 0, 0, length);
    const slot = SLOTS.indexOf(position);
    return this.slots[slot].copy(buffer, 0, 0, length);
  }
}

describe('the published terminal state', () => {
  let file: Published;
  let restore: () => void;
  const flags = ['REVERIE_FRONT_CHILD', 'REVERIE_FRONT_TERMINAL_STATE'] as const;
  const before = Object.fromEntries(flags.map((flag) => [flag, process.env[flag]]));

  beforeEach(() => {
    for (const flag of flags) process.env[flag] = '1';
    file = new Published();
    restore = useTerminalStateFile(file);
  });

  afterEach(() => {
    restore();
    for (const flag of flags) {
      if (before[flag] === undefined) delete process.env[flag];
      else process.env[flag] = before[flag];
    }
  });

  const unknown = () => {
    try {
      terminalState();
    } catch (error) {
      return error;
    }
    return undefined;
  };

  it('keeps the inner launch key off console rows and tied to the original registration', () => {
    const unexpected = () => { throw new Error('A projection issued an effect'); };
    const registry = new LaneRegistry(new TmuxEffects({ run: unexpected, runSync: unexpected, maxPart: 8192 }));
    const sessionId = '1111aaaa', key = 'a'.repeat(32);
    const publish = (generation: number, dockerPaneKey?: string) => file.publish({
      version: 1, generation, sampling: null,
      mux: {
        sessions: [{ sessionId, generation, born: generation, row: { sessionId, dockerPaneKey, future: 42 } }],
        mutations: [], exits: [], ended: [], metadata: { resourceId: 'fixture', status: {} },
      },
    });
    publish(1, key);
    const original = registry.get(sessionId)!;
    expect(original).toEqual({ sessionId, future: 42 });
    expect(registry.dockerPaneKey(original)).toBe(key);
    expect(registry.dockerPaneKey({ ...original })).toBeUndefined();
    publish(2, 'b'.repeat(32));
    expect(registry.dockerPaneKey(original)).toBeUndefined();
    expect(registry.dockerPaneKey(registry.get(sessionId)!)).toBe('b'.repeat(32));
    publish(3);
    expect(registry.dockerPaneKey(registry.get(sessionId)!)).toBeUndefined();
  });

  it('returns the document the header names, and takes only the header again while it stands', () => {
    file.publish({ version: 1, generation: 1, sampling: null });
    expect(terminalState()).toEqual({ generation: 1 });
    expect(file.reads).toEqual([
      { length: HEADER, position: 0 },
      { length: 44, position: SLOTS[0] },
      { length: HEADER, position: 0 },
    ]);
    file.reads = [];
    for (let read = 0; read < 3; read++) expect(terminalState()).toEqual({ generation: 1 });
    expect(file.reads).toEqual(Array(3).fill({ length: HEADER, position: 0 }));

    file.publish({ version: 1, generation: 2, sampling: 2000 });
    file.reads = [];
    expect(terminalState()).toEqual({ generation: 2, samplingMs: 2000 });
    expect(file.reads[1].position).toBe(SLOTS[1]);
  });

  it('reads again when the owner publishes during the read, and never returns half of either document', () => {
    file.publish({ version: 1, generation: 1, sampling: null });
    // Two publications land between the header and its document: the slot the first header named is rewritten.
    file.before = (read) => {
      if (read !== 2) return;
      file.publish({ version: 1, generation: 2, sampling: 500 });
      file.publish({ version: 1, generation: 3, sampling: 60000 });
    };
    expect(terminalState()).toEqual({ generation: 3, samplingMs: 60000 });
    expect(file.reads.length).toBeGreaterThan(3);
  });

  it('returns the kept document only while the header the owner holds still names it', () => {
    file.publish({ version: 1, generation: 1, sampling: null });
    expect(terminalState()).toEqual({ generation: 1 });
    file.before = (read) => {
      if (read === 5) file.publish({ version: 1, generation: 2, sampling: null });
    };
    // Read 4 sees the kept sequence. Read 5 is the next call's header, replaced just before it is served.
    expect(terminalState()).toEqual({ generation: 1 });
    expect(terminalState()).toEqual({ generation: 2 });
  });

  it.each([
    ['nothing was ever published', (published: Published) => published.corrupt((header) => header.fill(0))],
    ['the owner published that its state is unknown', (published: Published) => published.publish('')],
    ['the file is not the published state', (published: Published) => published.corrupt((header) => header.writeUInt8(0, 23))],
    ['the document is another version', (published: Published) => published.publish({ version: 2, generation: 1, sampling: null })],
    ['the document has a field this console does not know', (published: Published) => published.publish({ version: 1, generation: 1, sampling: null, sessions: [] })],
    ['the document is not JSON', (published: Published) => published.publish('{')],
  ])('is unknown when %s, and known again once the owner publishes', (_name, damage) => {
    file.publish({ version: 1, generation: 1, sampling: null });
    expect(terminalState()).toEqual({ generation: 1 });
    damage(file);
    expect(unknown()).toMatchObject({ statusCode: 503, message: 'Office terminals are unavailable' });
    expect(unknown()).toMatchObject({ statusCode: 503 });
    file.publish({ version: 1, generation: 7, sampling: null });
    expect(terminalState()).toEqual({ generation: 7 });
  });

  it('is unknown without the front and never touches the descriptor', () => {
    delete process.env.REVERIE_FRONT_TERMINAL_STATE;
    expect(unknown()).toMatchObject({ statusCode: 503 });
    expect(file.reads).toHaveLength(0);
  });
});
