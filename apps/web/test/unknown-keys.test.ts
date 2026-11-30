/**
 * A key written by a newer version is kept, not fatal: the office reads its stored files without it, every write puts
 * it back, and only a write that would lose it is refused (and only that write).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { z } from 'zod';
import { CompanyStore } from '../src/company-store.js';
import { describeUnknownKey, parseKeepingUnknownKeys, withUnknownKeys } from '../src/unknown-keys.js';
import { parseRuntimeConfiguration } from '../src/docker-employee-runtime.js';

const Schema = z
  .object({
    version: z.literal(1),
    rows: z.array(z.object({ id: z.string(), flags: z.object({ a: z.boolean() }).strict() }).strict()),
    plain: z.array(z.object({ n: z.number() }).strict()),
  })
  .strict();

describe('parsing with keys this version does not know', () => {
  it('takes them out, keeps where they were, and puts them back on write', () => {
    const raw = {
      version: 1,
      later: { x: 1 },
      rows: [
        { id: 'r1', flags: { a: true, b: true } },
        { id: 'r2', flags: { a: false }, note: 'new' },
      ],
      plain: [{ n: 1, extra: 2 }],
    };
    const { value, unknown } = parseKeepingUnknownKeys(Schema, raw);
    expect(value).toEqual({
      version: 1,
      rows: [
        { id: 'r1', flags: { a: true } },
        { id: 'r2', flags: { a: false } },
      ],
      plain: [{ n: 1 }],
    });
    expect(unknown.map(describeUnknownKey).sort()).toEqual([
      'later',
      'plain[0].extra',
      'rows[id=r1].flags.b',
      'rows[id=r2].note',
    ]);
    expect(raw.rows[0]!.flags).toEqual({ a: true, b: true });
    // A reordered array still finds each row by its id; the place of an element without an id holds while its length does.
    const changed = structuredClone(value);
    changed.rows.reverse();
    changed.rows[0]!.flags.a = true;
    const kept = withUnknownKeys(changed, unknown);
    expect(kept.dropped).toEqual([]);
    expect(kept.value).toEqual({
      version: 1,
      later: { x: 1 },
      rows: [
        { id: 'r2', flags: { a: true }, note: 'new' },
        { id: 'r1', flags: { a: true, b: true } },
      ],
      plain: [{ n: 1, extra: 2 }],
    });
    expect(changed.rows[0]).toEqual({ id: 'r2', flags: { a: true } });
  });

  it('names what a write would lose, and still fails on every other problem', () => {
    const { value, unknown } = parseKeepingUnknownKeys(Schema, {
      version: 1,
      rows: [{ id: 'r1', flags: { a: true, b: true } }],
      plain: [{ n: 1, extra: 2 }],
    });
    const removed = { ...value, rows: [], plain: [...value.plain, { n: 2 }] };
    // The element without an id is still there, unchanged, with another one added: its key goes back to it.
    expect(withUnknownKeys(removed, unknown)).toMatchObject({
      dropped: ['rows[id=r1].flags.b'],
      value: { plain: [{ n: 1, extra: 2 }, { n: 2 }] },
    });
    expect(() => parseKeepingUnknownKeys(Schema, { version: 2, rows: [], plain: [] })).toThrow();
    expect(() =>
      parseKeepingUnknownKeys(Schema, { version: 1, rows: [{ id: 3, flags: { a: true }, z: 1 }], plain: [] })
    ).toThrow();
  });
});

describe('an unknown key inside an array whose elements have no id', () => {
  const read = () =>
    parseKeepingUnknownKeys(Schema, {
      version: 1,
      rows: [],
      plain: [{ n: 1, extra: 'of one' }, { n: 2 }, { n: 3 }],
    });

  it('follows its element when the array is reordered, and stays with it through an edit in place', () => {
    const { value, unknown } = read();
    const moved = { ...value, plain: [{ n: 3 }, { n: 1 }, { n: 2 }] };
    expect(withUnknownKeys(moved, unknown)).toEqual({
      value: { ...moved, plain: [{ n: 3 }, { n: 1, extra: 'of one' }, { n: 2 }] },
      dropped: [],
      apart: [],
    });
    // Its own element edited, nothing else moved: the same element.
    const edited = { ...value, plain: [{ n: 10 }, { n: 2 }, { n: 3 }] };
    expect(withUnknownKeys(edited, unknown).value.plain[0]).toEqual({ n: 10, extra: 'of one' });
  });

  it('is never put into a different element: it is set apart, not lost, and the write goes on', () => {
    const { value, unknown } = read();
    // The element that held it was removed and another added: same length, every place now another element.
    const replaced = { ...value, plain: [{ n: 2 }, { n: 3 }, { n: 4 }] };
    const kept = withUnknownKeys(replaced, unknown);
    expect(kept.dropped).toEqual([]);
    expect(kept.apart).toEqual([expect.objectContaining({ key: 'extra', value: 'of one' })]);
    expect(kept.value.plain).toEqual([{ n: 2 }, { n: 3 }, { n: 4 }]);
    // Two elements changed at once (an office rolled back, editing as it always did): the same.
    const twoEdits = { ...value, plain: [{ n: 10 }, { n: 20 }, { n: 3 }] };
    expect(withUnknownKeys(twoEdits, unknown)).toMatchObject({ dropped: [], apart: [{ key: 'extra' }] });
    expect(withUnknownKeys(twoEdits, unknown).value.plain).toEqual([{ n: 10 }, { n: 20 }, { n: 3 }]);
  });
});

describe('company.json written by a newer version', () => {
  let directory: string;
  let file: string;
  beforeEach(() => {
    directory = mkdtempSync(join(tmpdir(), 'unknown-keys-'));
    file = join(directory, 'company.json');
    vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  });
  afterEach(() => {
    vi.restoreAllMocks();
    rmSync(directory, { recursive: true, force: true });
  });

  function employee(id: string, permissions: Record<string, unknown>) {
    return {
      id,
      name: `Member ${id}`,
      icon: '🧪',
      position: 'Member',
      expertise: ['testing'],
      sessionId: `session-${id}`,
      permissions: {
        recoverEmployees: false,
        manageOffice: false,
        moveOwnPlan: false,
        managePlans: false,
        ...permissions,
      },
      createdAt: 1,
    };
  }
  const company = () => ({
    version: 1,
    employees: [{ ...employee('e1', { manageFuture: true }), futureField: 'kept' }, employee('e2', {})],
    settings: [],
    cycles: [],
    memories: [],
    futureSection: [{ kept: true }],
  });

  it('starts, keeps the keys through a write, and refuses only a write that would remove them', async () => {
    writeFileSync(file, JSON.stringify(company()));
    const store = new CompanyStore(file);
    await store.init();
    const view = store.snapshot();
    expect(view.employees.map((row) => row.id)).toEqual(['e1', 'e2']);
    expect(view.employees[0]!.permissions).not.toHaveProperty('manageFuture');
    expect(console.warn).toHaveBeenCalledWith(expect.stringContaining('employees[id=e1].permissions.manageFuture'));

    await store.update((state) => {
      state.employees[0]!.name = 'Renamed';
      state.employees.reverse();
    });
    const written = JSON.parse(readFileSync(file, 'utf8'));
    expect(written.futureSection).toEqual([{ kept: true }]);
    const e1 = written.employees.find((row: { id: string }) => row.id === 'e1');
    expect(e1.name).toBe('Renamed');
    expect(e1.futureField).toBe('kept');
    expect(e1.permissions.manageFuture).toBe(true);

    const before = readFileSync(file, 'utf8');
    await expect(
      store.update((state) => {
        state.employees = state.employees.filter((row) => row.id !== 'e1');
      })
    ).rejects.toThrow(/not saved.*employees\[id=e1\]/);
    expect(readFileSync(file, 'utf8')).toBe(before);
    // The refusal belongs to that write: the next one is saved.
    await store.update((state) => {
      state.employees.find((row) => row.id === 'e2')!.name = 'Still writable';
    });
    expect(JSON.parse(readFileSync(file, 'utf8')).employees.map((row: { name: string }) => row.name)).toContain(
      'Still writable'
    );
    expect(store.publicationUnconfirmed).toBe(false);
  });
});

describe("the image's runtime configuration from a newer image builder", () => {
  afterEach(() => vi.restoreAllMocks());

  it('is read without the settings this version does not know, which are logged', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const sha = `sha256:${'a'.repeat(64)}`;
    const configuration = {
      version: 1,
      purpose: 'reverie-boxed-runtime-v1',
      deployment: 'office',
      workerImageId: sha,
      clientManifestDigest: 'b'.repeat(64),
      sourceImageIds: [sha],
      helperImageId: sha,
      apiUrl: 'http://127.0.0.1:3000',
      laterSetting: { enabled: true },
    };
    const value = parseRuntimeConfiguration(JSON.stringify(configuration));
    expect(value).not.toHaveProperty('laterSetting');
    expect(value.deployment).toBe('office');
    expect(warn).toHaveBeenCalledWith(expect.stringContaining('laterSetting'));
    expect(() => parseRuntimeConfiguration(JSON.stringify({ ...configuration, version: 2 }))).toThrow();
  });
});
