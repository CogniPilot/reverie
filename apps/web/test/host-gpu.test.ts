import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';
/**
 * GPU load as the host publishes it: a small JSON file the console only reads. Anything missing, stale, from the future or
 * malformed is "no reading", so the page hides the GPU chip instead of showing a number nobody updates.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, symlinkSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { GPU_STALE_MS, readConfiguredGpu, readHostGpu } from '../src/host-gpu.js';
import { createRouteTestHarness, type RouteTestHarness } from './routes/_route-test-utils.js';
import { registerSystemRoutes } from '../src/web/routes/system-routes.js';

const NOW = 1_800_000_000_000;
const gpu = (extra: Record<string, unknown> = {}) => ({ name: 'RTX 4090', utilization: 63, memoryUsedMb: 4096, memoryTotalMb: 24576, ...extra });

describe('reading the host GPU file', () => {
  let dir: string;
  let file: string;
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'hostgpu-'));
    file = join(dir, 'gpu.json');
  });
  const write = (doc: unknown) => writeFileSync(file, typeof doc === 'string' ? doc : JSON.stringify(doc));

  it('reads one GPU, given in a list or as top-level fields, and answers numbers only (no name, no timestamp)', async () => {
    write({ updatedAt: NOW - 1000, gpus: [gpu()] });
    expect(await readHostGpu(file, NOW)).toEqual({ available: true, utilization: 63, memoryUsedMb: 4096, memoryTotalMb: 24576, count: 1 });
    write({ updatedAt: NOW - 1000, ...gpu({ name: undefined }) });
    expect(await readHostGpu(file, NOW)).toMatchObject({ available: true, utilization: 63, count: 1 });
  });

  it('with several GPUs shows the busiest and adds the memory up', async () => {
    write({ updatedAt: NOW, gpus: [gpu({ utilization: 20, memoryUsedMb: 1000, memoryTotalMb: 8000 }), gpu({ utilization: 95, memoryUsedMb: 2000, memoryTotalMb: 8000 })] });
    expect(await readHostGpu(file, NOW)).toMatchObject({ available: true, utilization: 95, memoryUsedMb: 3000, memoryTotalMb: 16000, count: 2 });
  });

  it('is hidden when the reading is older than 60 s, but still shown at exactly 60 s', async () => {
    write({ updatedAt: NOW - GPU_STALE_MS, gpus: [gpu()] });
    expect((await readHostGpu(file, NOW)).available).toBe(true);
    write({ updatedAt: NOW - GPU_STALE_MS - 1, gpus: [gpu()] });
    expect(await readHostGpu(file, NOW)).toMatchObject({ available: false, utilization: null, count: 0 });
  });

  it('does not trust a timestamp from the future, accepts seconds, and falls back to the file time', async () => {
    write({ updatedAt: NOW + 10 * 60_000, gpus: [gpu()] });
    expect((await readHostGpu(file, NOW)).available).toBe(false);
    write({ updatedAt: (NOW - 2000) / 1000, gpus: [gpu()] });
    expect((await readHostGpu(file, NOW)).available).toBe(true);
    write({ gpus: [gpu()] });
    utimesSync(file, (NOW - 5000) / 1000, (NOW - 5000) / 1000);
    expect((await readHostGpu(file, NOW)).available).toBe(true);
    utimesSync(file, (NOW - 120_000) / 1000, (NOW - 120_000) / 1000);
    expect((await readHostGpu(file, NOW)).available).toBe(false);
  });

  it('a missing, empty, malformed, oversized or wrongly shaped file is no reading', async () => {
    expect((await readHostGpu(join(dir, 'nope.json'), NOW)).available).toBe(false);
    for (const bad of ['', '{', '[]', '"x"', JSON.stringify({ updatedAt: NOW, gpus: [] }), JSON.stringify({ updatedAt: NOW, gpus: [{ utilization: 'high' }] }), JSON.stringify({ updatedAt: NOW, gpus: 'x' })]) {
      write(bad);
      expect((await readHostGpu(file, NOW)).available).toBe(false);
    }
    write(JSON.stringify({ updatedAt: NOW, gpus: [gpu()], pad: 'x'.repeat(70 * 1024) }));
    expect((await readHostGpu(file, NOW)).available).toBe(false);
  });

  it('clamps the utilization and ignores broken memory numbers', async () => {
    write({ updatedAt: NOW, gpus: [gpu({ utilization: 250, memoryUsedMb: -5 })] });
    expect(await readHostGpu(file, NOW)).toMatchObject({ utilization: 100, memoryUsedMb: null, memoryTotalMb: 24576 });
  });

  it('a FIFO, a directory or a file that grows past the limit is no reading, and a FIFO never hangs the open', async () => {
    const fifo = join(dir, 'pipe');
    execFileSync('mkfifo', [fifo]);
    const started = Date.now();
    expect((await readHostGpu(fifo, NOW)).available).toBe(false);
    expect(Date.now() - started).toBeLessThan(2000);
    expect((await readHostGpu(dir, NOW)).available).toBe(false);
    // exactly the limit still reads; one byte over does not
    const pad = (n: number) => JSON.stringify({ updatedAt: NOW, gpus: [gpu()], pad: 'x'.repeat(n) });
    const base = Buffer.byteLength(pad(0));
    write(pad(64 * 1024 - base));
    expect((await readHostGpu(file, NOW)).available).toBe(true);
    write(pad(64 * 1024 - base + 1));
    expect((await readHostGpu(file, NOW)).available).toBe(false);
  });

  it('a link at that path is ignored, even to a good file', async () => {
    write({ updatedAt: NOW, gpus: [gpu()] });
    const link = join(dir, 'link.json');
    symlinkSync(file, link);
    expect((await readHostGpu(file, NOW)).available).toBe(true);
    expect((await readHostGpu(link, NOW)).available).toBe(false);
  });

  it('says why there is no reading: none yet, a stale one, or the reason the publisher wrote', async () => {
    expect(await readHostGpu(join(dir, 'nope.json'), NOW)).toMatchObject({ available: false, reason: 'no GPU reading has been published yet' });
    write({ updatedAt: NOW - GPU_STALE_MS - 1, gpus: [gpu()] });
    expect((await readHostGpu(file, NOW)).reason).toBe('the last GPU reading is more than a minute old');
    write({ updatedAt: NOW, gpus: [], unavailable: 'nvidia-smi failed (exit status: 9)\n\u0007' });
    expect(await readHostGpu(file, NOW)).toEqual({
      available: false,
      utilization: null,
      memoryUsedMb: null,
      memoryTotalMb: null,
      count: 0,
      reason: 'no GPU reading: nvidia-smi failed (exit status: 9)',
    });
    write({ updatedAt: NOW, gpus: [], unavailable: 'x'.repeat(5000) });
    expect((await readHostGpu(file, NOW)).reason!.length).toBeLessThanOrEqual(320);
  });

  it('names the GPU telemetry part that the container runtime is starting again, and nothing without a runtime', async () => {
    const status = join(dir, 'runtime.json');
    const env = { REVERIE_GPU_STATUS_FILE: file, REVERIE_RUNTIME_STATUS_FILE: status };
    writeFileSync(
      status,
      JSON.stringify({
        updatedAt: NOW,
        parts: { telemetry: { state: 'failing', reason: 'exited: exit status: 1', failures: 3, since: NOW, nextTryAt: NOW + 20_000 } },
      })
    );
    const failing = await readConfiguredGpu(env, NOW);
    expect(failing.available).toBe(false);
    expect(failing.reason).toMatch(/^GPU telemetry is not running \(exited: exit status: 1\); the office starts it again at \d\d:\d\d:\d\d UTC, after 3 failures in a row$/);
    // A fresh reading wins over what the runtime said earlier.
    write({ updatedAt: NOW, gpus: [gpu()] });
    expect((await readConfiguredGpu(env, NOW)).available).toBe(true);
    // An office without GPU telemetry says nothing at all, so the console leaves the GPU out.
    expect(await readConfiguredGpu({ REVERIE_RUNTIME_STATUS_FILE: status }, NOW)).toEqual({
      available: false,
      utilization: null,
      memoryUsedMb: null,
      memoryTotalMb: null,
      count: 0,
    });
  });

  it('reads only the telemetry file selected by the container runtime', async () => {
    write({ updatedAt: NOW, gpus: [gpu({ utilization: 42 })] });
    expect((await readConfiguredGpu({ REVERIE_GPU_STATUS_FILE: file }, NOW)).utilization).toBe(42);
    expect((await readConfiguredGpu({ REVERIE_GPU_STATUS_FILE: join(dir, 'missing.json') }, NOW)).available).toBe(false);
    expect((await readConfiguredGpu({}, NOW)).available).toBe(false);
  });

});

describe('GET /api/system/gpu', () => {
  let h: RouteTestHarness;
  let file: string;
  beforeEach(async () => {
    file = join(mkdtempSync(join(tmpdir(), 'hostgpu-')), 'gpu.json');
    process.env.REVERIE_GPU_STATUS_FILE = file;
    h = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner));
  });
  afterEach(async () => {
    delete process.env.REVERIE_GPU_STATUS_FILE;
    await h.app.close();
  });

  it('answers with the fresh reading, and with available:false when nothing fresh is published', async () => {
    expect((await h.app.inject({ method: 'GET', url: '/api/system/gpu' })).json()).toMatchObject({ available: false, utilization: null });
    writeFileSync(file, JSON.stringify({ updatedAt: Date.now(), gpus: [gpu()] }));
    expect((await h.app.inject({ method: 'GET', url: '/api/system/gpu' })).json()).toMatchObject({ available: true, utilization: 63, memoryTotalMb: 24576 });
    writeFileSync(file, JSON.stringify({ updatedAt: Date.now() - 120_000, gpus: [gpu()] }));
    expect((await h.app.inject({ method: 'GET', url: '/api/system/gpu' })).json().available).toBe(false);
  });
});
