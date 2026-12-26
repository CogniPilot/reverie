/**
 * The paired front ends a browser's session without telling the console, so a console under it
 * re-checks its tracked owner connections every second. A console on its own ends sessions itself
 * and re-checks every minute.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import Fastify from 'fastify';
import { PAIRED_SESSION_SWEEP_MS, registerOwnerPolicy, SESSION_SWEEP_MS } from '../src/owner-auth/policy.js';

const FRONT = ['REVERIE_FRONT_CHILD', 'REVERIE_FRONT_OWNER_SESSIONS', 'REVERIE_FRONT_OWNER_IDENTITY'] as const;

async function sweepsIn(elapsed: number, paired: boolean): Promise<number> {
  for (const name of FRONT) vi.stubEnv(name, paired ? '1' : '');
  vi.useFakeTimers();
  const closeEnded = vi.fn(() => 0);
  const app = Fastify();
  registerOwnerPolicy(app, {
    service: { policy: () => 'enforce', closeEnded } as never,
    ctx: { sessions: new Map() } as never,
    isCapabilityRequest: () => false,
    relations: { known: () => true, related: () => false, upward: () => false, keeper: () => false, admin: () => false, coordinated: () => false },
  });
  try {
    vi.advanceTimersByTime(elapsed);
    return closeEnded.mock.calls.length;
  } finally {
    await app.close();
  }
}

describe('owner session sweep', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllEnvs();
  });

  it('closes ended sessions within a second under the paired front', async () => {
    expect(await sweepsIn(PAIRED_SESSION_SWEEP_MS * 3, true)).toBe(3);
    expect(PAIRED_SESSION_SWEEP_MS).toBeLessThanOrEqual(1_000);
  });

  it('re-checks every minute on its own', async () => {
    expect(await sweepsIn(SESSION_SWEEP_MS - 1, false)).toBe(0);
    expect(await sweepsIn(SESSION_SWEEP_MS, false)).toBe(1);
  });

  it('stops with the server', async () => {
    for (const name of FRONT) vi.stubEnv(name, '1');
    vi.useFakeTimers();
    const closeEnded = vi.fn(() => 0);
    const app = Fastify();
    registerOwnerPolicy(app, {
      service: { policy: () => 'enforce', closeEnded } as never,
      ctx: { sessions: new Map() } as never,
      isCapabilityRequest: () => false,
      relations: { known: () => true, related: () => false, upward: () => false, keeper: () => false, admin: () => false, coordinated: () => false },
    });
    await app.close();
    vi.advanceTimersByTime(PAIRED_SESSION_SWEEP_MS * 5);
    expect(closeEnded).not.toHaveBeenCalled();
  });
});
