/**
 * The check a deployment runs from the new image before it stops the office: the same reads the office starts with,
 * on data it must not change. A file the new build cannot start on is named; keys it keeps without knowing are listed.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { checkOfficeData } from '../src/data-check.js';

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
};
const company = (permissions: Record<string, unknown> = {}) => ({
  version: 1,
  employees: [
    {
      id: 'e1',
      name: 'Member',
      icon: '🧪',
      position: 'Member',
      expertise: ['testing'],
      sessionId: 'session-e1',
      permissions: { recoverEmployees: false, ...permissions },
      createdAt: 1,
    },
  ],
  settings: [],
  cycles: [],
  memories: [],
});

describe('reverie check-data', () => {
  let directory: string;
  let runtime: string;
  beforeEach(() => {
    directory = mkdtempSync(join(tmpdir(), 'data-check-'));
    runtime = join(directory, 'boxed-runtime.json');
    vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  });
  afterEach(() => {
    vi.restoreAllMocks();
    rmSync(directory, { recursive: true, force: true });
  });

  it('passes data this build starts on, listing keys it keeps, and changes nothing', () => {
    const text = JSON.stringify(company({ manageFuture: true }));
    writeFileSync(join(directory, 'company.json'), text);
    writeFileSync(runtime, JSON.stringify({ ...configuration, laterSetting: 1 }));
    const report = checkOfficeData(directory, runtime);
    expect(report).toMatchObject({ ok: true, problems: [] });
    expect(report.checked).toEqual([join(directory, 'company.json'), runtime]);
    expect(report.kept).toEqual(['company.json employees[id=e1].permissions.manageFuture']);
    expect(readFileSync(join(directory, 'company.json'), 'utf8')).toBe(text);
  });

  it('names each file the new build could not start on', () => {
    writeFileSync(join(directory, 'company.json'), JSON.stringify({ ...company(), employees: [{ id: 'e1' }] }));
    writeFileSync(runtime, JSON.stringify({ ...configuration, version: 2 }));
    const report = checkOfficeData(directory, runtime);
    expect(report.ok).toBe(false);
    expect(report.problems.map((problem) => problem.file)).toEqual([join(directory, 'company.json'), runtime]);
    expect(report.problems.every((problem) => problem.reason.length > 0 && problem.reason.length <= 300)).toBe(true);
  });

  it('passes when the files do not exist yet', () => {
    expect(checkOfficeData(directory, runtime)).toEqual({ ok: true, checked: [], problems: [], kept: [] });
  });
});
