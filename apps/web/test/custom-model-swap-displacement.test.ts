/**
 * @fileoverview Tests for `detectCustomModelSwapDisplacements()`, the periodic sweep
 * behind server.ts's "custom model swap-displacement check" timer
 * (docs/custom-model-endpoints-plan.md). The apply/create routes' own swap-conflict check
 * only ever runs at a session's own launch/apply moment — this sweep is what catches a
 * LATER eviction triggered by a different session's normal use, which the launch-time
 * check structurally cannot see.
 *
 * Kept in its own file for the same reason as `custom-model-endpoint-rediscovery.test.ts`:
 * a sweep that walks every saved host would otherwise pick up hosts other tests in a
 * shared file create, making an exact call-count assertion meaningless.
 *
 * Port: N/A (no server; drives readCustomModelHosts/writeCustomModelHosts directly plus
 * the mocked webviewFetch dispatcher).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { getDataDir } from '../src/config/instance.js';
import { writeCustomModelHosts, type CustomModelHost } from '../src/custom-model-hosts.js';
import { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import type { Session } from '../src/session.js';
import { createMockSession, type MockSession } from './mocks/mock-session.js';
import {
  detectCustomModelSwapDisplacements,
  type CustomModelSwapDisplacement,
} from '../src/web/routes/custom-model-routes.js';
import { webviewFetch } from '../src/web/webview-egress.js';

vi.mock('../src/web/webview-egress.js', async () => {
  const actual = await vi.importActual<typeof import('../src/web/webview-egress.js')>('../src/web/webview-egress.js');
  return { ...actual, webviewFetch: vi.fn() };
});

const fetchMock = vi.mocked(webviewFetch);

const ENDPOINT: CustomModelHost = {
  id: 'llama-swap',
  label: 'llama-swap',
  baseUrl: 'http://192.168.1.50:8080',
  apiKey: 'k',
};

function session(overrides: Pick<MockSession, 'id'> & Partial<Pick<MockSession, 'name' | 'customModel'>>) {
  return Object.assign(createMockSession(overrides.id), { name: overrides.id }, overrides);
}

function register(live: LiveSessionMap, row: MockSession) {
  live.set(row.id, row as unknown as Session);
}

function registry(...rows: MockSession[]) {
  const live = new LiveSessionMap();
  for (const row of rows) register(live, row);
  return live;
}

async function inspect(live: LiveSessionMap, asleep = () => false, active = () => true) {
  const notices: CustomModelSwapDisplacement[] = [];
  await detectCustomModelSwapDisplacements(live, notice => notices.push(notice), asleep, active);
  return notices;
}

function mockRunning(running: Array<{ model: string; state: string }>) {
  fetchMock.mockImplementation(async (url: URL) => {
    if (url.pathname === '/running') return new Response(JSON.stringify({ running }), { status: 200 });
    throw new Error(`unexpected request in this test: ${url.href}`);
  });
}

beforeEach(() => {
  fetchMock.mockReset();
});

describe('detectCustomModelSwapDisplacements', () => {
  it('flags a session whose own model is no longer in the running list, naming what displaced it', async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    mockRunning([{ model: 'fast', state: 'ready' }]);
    const w1 = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });
    const live = registry(w1);

    const displacements = await inspect(live);

    expect(displacements).toEqual([
      {
        sessionId: 'w1',
        sessionName: 'w1',
        endpointId: 'llama-swap',
        previousModel: 'qwen3',
        currentlyLoadedModel: 'fast',
      },
    ]);
    expect(await inspect(live)).toEqual([]);
  });

  it('does not flag a session whose own model is still the one loaded and ready', async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    mockRunning([{ model: 'qwen3', state: 'ready' }]);
    const w1 = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });

    const displacements = await inspect(registry(w1));

    expect(displacements).toEqual([]);
  });

  it('notifies once per displacement — a repeat sweep with nothing changed does not re-flag it', async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    mockRunning([{ model: 'fast', state: 'ready' }]);
    const w1 = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });
    const live = registry(w1);

    const first = await inspect(live);
    const second = await inspect(live);

    expect(first).toHaveLength(1);
    expect(second).toEqual([]);
  });

  it('clears the notified flag once the session is back on its own model, so a later displacement flags again', async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    const w1 = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });
    const live = registry(w1);

    mockRunning([{ model: 'fast', state: 'ready' }]);
    expect(await inspect(live)).toHaveLength(1);

    mockRunning([{ model: 'qwen3', state: 'ready' }]); // back to normal
    expect(await inspect(live)).toEqual([]);

    mockRunning([{ model: 'fast', state: 'ready' }]); // displaced again
    const third = await inspect(live);
    expect(third).toHaveLength(1);
  });

  it('skips a session on a non-llama-swap endpoint (no /running) — nothing to compare, never flagged', async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    fetchMock.mockResolvedValue(new Response('not found', { status: 404 }));
    const w1 = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });

    const displacements = await inspect(registry(w1));

    expect(displacements).toEqual([]);
  });

  it('skips a session whose endpoint was deleted since it was created', async () => {
    await writeCustomModelHosts(getDataDir(), []); // ENDPOINT never saved
    const w1 = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });

    const displacements = await inspect(registry(w1));

    expect(displacements).toEqual([]);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it('ignores a plain session with no customModel selection at all', async () => {
    const displacements = await inspect(registry(session({ id: 'plain' })));
    expect(displacements).toEqual([]);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it('one endpoint failing (unreachable) never blocks checking sessions on another', async () => {
    const DOWN: CustomModelHost = { id: 'down', label: 'down', baseUrl: 'http://192.168.1.60:8080' };
    await writeCustomModelHosts(getDataDir(), [ENDPOINT, DOWN]);
    fetchMock.mockImplementation(async (url: URL) => {
      if (url.href.includes('192.168.1.60')) throw new TypeError('fetch failed', { cause: new Error('ECONNREFUSED') });
      if (url.pathname === '/running') {
        return new Response(JSON.stringify({ running: [{ model: 'fast', state: 'ready' }] }), { status: 200 });
      }
      throw new Error(`unexpected request in this test: ${url.href}`);
    });
    const onDown = session({ id: 'w-down', customModel: { endpointId: 'down', modelId: 'x' } });
    const onLlamaSwap = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });

    const displacements = await inspect(registry(onDown, onLlamaSwap));

    expect(displacements).toEqual([
      {
        sessionId: 'w1',
        sessionName: 'w1',
        endpointId: 'llama-swap',
        previousModel: 'qwen3',
        currentlyLoadedModel: 'fast',
      },
    ]);
  });

  it('multiple sessions on the same endpoint each get their own displacement entry', async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    mockRunning([{ model: 'gemma', state: 'ready' }]);
    const w1 = session({ id: 'w1', name: 'w1-test2', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });
    const w2 = session({ id: 'w2', name: 'w2-test2', customModel: { endpointId: 'llama-swap', modelId: 'fast' } });

    const displacements = await inspect(registry(w1, w2));

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(displacements.map((d) => d.sessionId).sort()).toEqual(['w1', 'w2']);
  });
});

describe('detectCustomModelSwapDisplacements and the office model loaded on demand', () => {
  it('sends nothing to an endpoint that is asleep, which a request would load', async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    mockRunning([{ model: 'gemma', state: 'ready' }]);
    const w1 = session({ id: 'w1', customModel: { endpointId: 'llama-swap', modelId: 'qwen3' } });

    expect(await inspect(registry(w1), () => true)).toEqual([]);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(await inspect(registry(w1), () => false)).toHaveLength(1);
  });
});

describe('a model observation belongs to the captured registration', () => {
  const choice = { endpointId: ENDPOINT.id, modelId: 'original' };

  beforeEach(async () => {
    await writeCustomModelHosts(getDataDir(), [ENDPOINT]);
    mockRunning([{ model: 'different', state: 'ready' }]);
  });

  it('allows a replacement with the same session id to receive its own warning', async () => {
    const live = registry(session({ id: 's', customModel: choice }));
    expect(await inspect(live)).toHaveLength(1);
    register(live, session({ id: 's', name: 'new', customModel: choice }));
    expect(await inspect(live)).toMatchObject([{ sessionName: 'new' }]);
  });

  it('discards a response after replacement even if the same model was selected', async () => {
    const live = registry(session({ id: 's', customModel: choice }));
    fetchMock.mockImplementationOnce(async () => {
      register(live, session({ id: 's', name: 'new', customModel: choice }));
      return Response.json({ running: [{ model: 'different', state: 'ready' }] });
    });
    expect(await inspect(live)).toEqual([]);
    expect(await inspect(live)).toMatchObject([{ sessionName: 'new' }]);
  });

  it('discards a response after the model is cleared or edited', async () => {
    const original = session({ id: 's', customModel: choice });
    const live = registry(original);
    for (const next of [undefined, { ...choice, modelId: 'new' }]) {
      original.customModel = choice;
      fetchMock.mockImplementationOnce(async () => {
        original.customModel = next;
        return Response.json({ running: [{ model: 'different', state: 'ready' }] });
      });
      expect(await inspect(live)).toEqual([]);
    }
    expect(await inspect(live)).toMatchObject([{ previousModel: 'new' }]);
  });

  it('stops publishing on shutdown and leaves the next observer eligible', async () => {
    const live = registry(session({ id: 's', customModel: choice }));
    let active = true;
    fetchMock.mockImplementationOnce(async () => {
      active = false;
      return Response.json({ running: [{ model: 'different', state: 'ready' }] });
    });
    expect(await inspect(live, undefined, () => active)).toEqual([]);
    expect(await inspect(live)).toHaveLength(1);
  });

  it('ignores an older response when another check already finished', async () => {
    const live = registry(session({ id: 's', customModel: choice }));
    let newer: CustomModelSwapDisplacement[] = [];
    fetchMock.mockImplementationOnce(async () => {
      newer = await inspect(live);
      return Response.json({ running: [{ model: 'original', state: 'ready' }] });
    });
    expect(await inspect(live)).toEqual([]);
    expect(newer).toHaveLength(1);
    expect(await inspect(live)).toEqual([]);
  });
});
