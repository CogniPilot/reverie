import { afterEach, describe, expect, it } from 'vitest';
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { ROUTE_MEDIA, ROUTE_STATUSES, handlerPath } from '../../src/rust-routes/config.js';
import { MEDIA } from '../../src/rust-routes/frames.js';

const copied = resolve(import.meta.dirname, '../fixtures/route-frames-v1');
const source = resolve(import.meta.dirname, '../../../../crates/reverie-contracts/tests/fixtures/route-frames-v1');
const fixtures = existsSync(join(copied, 'cases.json')) ? copied : source;
const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function handler(): string {
  const dir = mkdtempSync(join(tmpdir(), 'rust-routes-config-'));
  dirs.push(dir);
  const path = join(dir, 'reverie-route-handler');
  writeFileSync(path, '', { mode: 0o700 });
  return path;
}

describe('rust route configuration', () => {
  it('requires an absolute executable handler with no local fallback', () => {
    const path = handler();
    expect(handlerPath({ REVERIE_RUST_ROUTE_HANDLER: path })).toBe(path);
    for (const value of [undefined, 'relative/handler', join(path, '..'), `${path}.missing`])
      expect(() => handlerPath({ REVERIE_RUST_ROUTE_HANDLER: value })).toThrow(/absolute path/);
  });

  it.skipIf(process.platform === 'win32')('rejects a handler without execute permission', () => {
    const path = handler();
    chmodSync(path, 0o600);
    expect(() => handlerPath({ REVERIE_RUST_ROUTE_HANDLER: path })).toThrow(/executable/);
  });

  it('serves the statuses and media of the shared route table', () => {
    const { routes } = JSON.parse(readFileSync(join(fixtures, 'cases.json'), 'utf8')) as {
      routes: { key: string; statuses: number[]; media?: string[] }[];
    };
    expect(ROUTE_STATUSES).toEqual(Object.fromEntries(routes.map((route) => [route.key, route.statuses])));
    expect(
      Object.fromEntries(Object.entries(ROUTE_MEDIA).map(([key, media]) => [key, media.map((byte) => MEDIA[byte])]))
    ).toEqual(Object.fromEntries(routes.filter((route) => route.media).map((route) => [route.key, route.media])));
  });
});
