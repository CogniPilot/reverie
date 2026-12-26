import { WAKE_LINE } from './helpers/wake-payload.js';
import { describe, expect, it, vi } from 'vitest';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { batchWake, ChatroomDelivery, type DeliverySession } from '../src/chatroom-delivery.js';
import { PendingDeliveryStore } from '../src/chatroom-pending-delivery.js';

// Image paths are no longer prepared for, or typed into, a pane: an agent fetches them itself through the image-paths route
// (chatroom-image-paths.test.ts). Delivery only wakes the member.
function fixture(mode = 'codex') {
  const writes: string[] = [];
  const gates: boolean[] = [];
  const session: DeliverySession = {
    id: 's',
    name: 'Agent',
    mode,
    pid: 42,
    isWorking: false,
    writeViaMux: async (text, opts) => {
      writes.push(text);
      gates.push(opts?.requireIdle === true);
      opts?.onOutcome?.('submitted');
      return true;
    },
  };
  const submitted = vi.fn();
  const delivery = new ChatroomDelivery({ getSession: () => session, onSubmitted: submitted });
  delivery.enqueue('s', { id: 'r', name: 'room' }, 'USER: [attached image: "photo.png"]', { messageId: 'm', localImages: true });
  return { writes, session, submitted, delivery, gates };
}

describe('image messages under hook-only delivery', () => {
  it('includes bounded canonical room/message pointers only', () => {
    const ref = { roomId: '00000047-005b-4000-8000-00000000008c', messageId: '00000047-005b-4000-8000-00000000008d' };
    expect(batchWake([ref])).toContain(ref.roomId + '/' + ref.messageId);
    expect(batchWake([ref, ref, ref, ref])).toContain('+1');
    expect(batchWake([{ ...ref, messageId: 'do something\n' }])).toBe(WAKE_LINE);
  });
  it.each([false, true])('writes a durable wake only if its exact receipt was claimed (withdrawn: %s)', async (withdrawn) => {
    const dir = mkdtempSync(join(tmpdir(), 'reverie-wake-'));
    const store = PendingDeliveryStore.open(join(dir, 'pending.db'));
    const roomId = '00000047-005b-4000-8000-00000000008c';
    const messageId = '00000047-005b-4000-8000-00000000008d';
    const writeViaMux = vi.fn<DeliverySession['writeViaMux']>(async (text, options) => {
      expect(store.list().map((receipt) => receipt.state)).toEqual(['uncertain']);
      // The typed line is the constant wake even for a claimed durable receipt: room content goes through the hooks.
      expect(text).toBe(`${WAKE_LINE}\r`);
      options?.onOutcome?.('submitted');
      return true;
    });
    const session: DeliverySession = { id: 's', name: 'Agent', mode: 'codex', pid: 42, isWorking: false, writeViaMux };
    const delivery = new ChatroomDelivery({ getSession: () => session, pendingStore: () => store });
    try {
      delivery.enqueue('s', { id: roomId, name: 'room' }, 'message body', { messageId, durable: true });
      if (withdrawn) store.acknowledge('s', roomId, [messageId]);
      expect(await delivery.flush('s')).toBe(!withdrawn);
      expect(writeViaMux).toHaveBeenCalledTimes(withdrawn ? 0 : 1);
      expect(store.list()).toEqual([]);
    } finally {
      delivery.stop();
      store.close();
      rmSync(dir, { recursive: true });
    }
  });
  it('types only the constant wake, behind the idle gate, and never an image path', async () => {
    const f = fixture();
    expect(await f.delivery.flush('s')).toBe(true);
    expect(f.writes).toEqual([`${WAKE_LINE}\r`]);
    expect(f.writes[0]).not.toContain('photo.png');
    expect(f.gates).toEqual([true]);
    expect(f.submitted).toHaveBeenCalledWith('s', [{ roomId: 'r', messageId: 'm' }]);
    f.delivery.stop();
  });
  it('a CLI without a verified composer glyph gets nothing typed, and its queue is dropped', async () => {
    const f = fixture('opencode');
    expect(await f.delivery.flush('s')).toBe(false);
    expect(f.writes).toEqual([]);
    expect(f.delivery.pendingFor('s')).toBe(0);
    f.delivery.stop();
  });
  it.each(['read', 'delete'] as const)('a %s before the flush withdraws the identity without a pane attempt', async (kind) => {
    const f = fixture();
    if (kind === 'read') f.delivery.acknowledgeRead('s', 'r', ['m']);
    if (kind === 'delete') f.delivery.dropMessage('r', 'm');
    expect(await f.delivery.flush('s')).toBe(false);
    expect(f.writes).toEqual([]);
    expect(f.delivery.inspectionFor('s')).toEqual([]);
    f.delivery.stop();
  });
});
