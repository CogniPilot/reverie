/**
 * Every optional store whose file cannot be loaded leaves the office starting: the file is left exactly as it was,
 * the store is listed in the owner's status with its reason, and its feature answers 503 (SPEC_0012, "Degrade,
 * never die"). Each case starts a fresh office on its own data folder with one file damaged.
 */
import { afterEach, expect, it, vi } from 'vitest';
import { mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import type { WebServer } from '../src/web/server.js';

import { startBehindFront } from './helpers/front.js';
type Variant = 'garbage' | 'empty' | 'shape' | 'dir';
const BYTES: Record<Exclude<Variant, 'dir'>, string> = {
  garbage: '{not json',
  empty: '',
  shape: '{"version":999,"x":1}',
};
const ALL: Variant[] = ['garbage', 'empty', 'shape', 'dir'];

/** Each file, the variants that damage it, and the store the owner's status names (none: the feature just runs). */
const CASES: Array<{ file: string; variants: Variant[]; held?: string }> = [
  { file: 'board.json', variants: ALL, held: 'board.json' },
  { file: 'roles.json', variants: ALL, held: 'roles.json' },
  { file: 'routines-grants.json', variants: ['garbage', 'empty', 'dir'], held: 'routines-grants.json' },
  { file: 'company-research.json', variants: ALL, held: 'company-research.json' },
  { file: 'embassy-guest.json', variants: ALL, held: 'embassy-guest.json' },
  { file: 'employee-alert-modes.json', variants: ALL, held: 'employee-alert-modes.json' },
  { file: 'employee-alert-preferences.json', variants: ALL, held: 'employee-alert-modes.json' },
  { file: 'office-people.json', variants: ALL, held: 'office-people.json' },
  { file: 'chatrooms.json', variants: ['garbage', 'empty', 'shape'], held: 'chat.db' },
  { file: 'chat.db', variants: ['garbage', 'shape'], held: 'chat.db' },
  { file: 'chat-pending-delivery.db', variants: ['dir'] },
  { file: 'session-lifecycle.jsonl', variants: ['dir'] },
];

const previousHome = process.env.HOME;
let server: WebServer | undefined;
afterEach(async () => {
  try {
    await server?.stop();
  } finally {
    server = undefined;
    process.env.HOME = previousHome;
    vi.restoreAllMocks();
  }
});

function damage(data: string, file: string, variant: Variant): string | undefined {
  const target = join(data, file);
  mkdirSync(join(target, '..'), { recursive: true });
  if (variant === 'dir') {
    mkdirSync(target);
    return undefined;
  }
  writeFileSync(target, BYTES[variant], { mode: 0o600 });
  return BYTES[variant];
}

const rows = CASES.flatMap(({ file, variants, held }) => variants.map((variant) => ({ file, variant, held })));

it.each(rows)('starts with $file damaged ($variant)', { timeout: 60_000 }, async ({ file, variant, held }) => {
  for (const level of ['log', 'warn', 'error'] as const) vi.spyOn(console, level).mockImplementation(() => {});
  const home = mkdtempSync(join(tmpdir(), 'optional-store-'));
  process.env.HOME = home;
  const data = join(home, '.reverie');
  mkdirSync(data, { recursive: true, mode: 0o700 });
  const before = damage(data, file, variant);
  vi.resetModules();
  const { WebServer } = await import('../src/web/server.js');
  const { heldStores } = await import('../src/held-store.js');
  await startBehindFront({
    start: async (front) => {
      server = new WebServer(0, false, true);
      await server.start(front);
    },
  });
  const started = server!;
  // The damaged file is never written over.
  const target = join(data, file);
  if (before === undefined) expect(statSync(target).isDirectory()).toBe(true);
  else expect(readFileSync(target, 'utf8')).toBe(before);
  const listed = heldStores().map((status) => status.store);
  if (held) expect(listed).toContain(held);
  if (file === 'board.json') {
    const response = await fetch(`http://127.0.0.1:${started.boundPort}/api/board`);
    expect(response.status).toBe(503);
    // A caller that is not the owner (this one is not signed in) is told only which feature is held.
    expect(await response.json()).toEqual({
      success: false,
      code: 'STORE_HELD',
      error: 'held: the Board is unavailable for now and is tried again by itself',
      held: { feature: 'the Board' },
    });
  }
});
