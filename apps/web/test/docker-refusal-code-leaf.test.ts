/**
 * The Docker refusal-code format is a leaf. The plan-move store builds its record schema when its module is
 * evaluated, with the format's pattern; when the format sat in a module that imports the store again through
 * plan-move, loading that module first left the pattern unset inside the cycle, and every save threw.
 */
import { describe, expect, it, vi } from 'vitest';
import fs from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

describe('the Docker refusal-code format', () => {
  it('imports none of the office’s own modules', () => {
    const source = fs.readFileSync(new URL('../src/docker-refusal-code.ts', import.meta.url), 'utf8');
    expect(source).not.toMatch(/^\s*import\s[^;]*from\s+['"]\./m);
  });

  it('is set in the store’s schema whatever module loads first', async () => {
    vi.resetModules();
    // The order that left the pattern unset: the code module, then plan-move and its store.
    await import('../src/plan-move-error-code.js');
    const { PlanMoveStore } = await import('../src/plan-move-store.js');
    const { dockerPlanJournalFixture } = await import('./helpers/docker-plan-move-fixture.js');
    const directory = await mkdtemp(join(tmpdir(), 'refusal-code-leaf-'));
    try {
      const store = new PlanMoveStore(join(directory, 'moves.json'));
      const record = { ...dockerPlanJournalFixture().record, errorCode: 'DOCKER_IMAGE_PULL_REFUSED' };
      await store.save([record]);
      expect((await store.load()).map((move) => move.errorCode)).toEqual(['DOCKER_IMAGE_PULL_REFUSED']);
      // And the pattern is the format, not a stand-in: a code of another shape is refused.
      expect(() => store.save([{ ...record, errorCode: 'not a code' }])).toThrow(/must match pattern/);
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });
});
