import { describe, expect, it } from 'vitest';
import { renderTurnSummary, STALE_HINT_MIN_PENDING } from '../src/chatroom-turn-summary.js';

const now = Date.parse('2026-11-29T16:00:00Z');
const note = (id: string, roomId: string) => ({
  roomId,
  room: 'Room ' + roomId,
  messageId: id,
  sender: 'Sender',
  role: 'agent',
  at: now - 1000,
  excerpt: 'note ' + id,
  priority: 1,
});
const notes = (n: number, roomId: string) => Array.from({ length: n }, (_, i) => note(roomId + i, roomId));
const render = (candidates: ReturnType<typeof note>[], at = now) =>
  renderTurnSummary('ring', candidates, { state: 'complete', rooms: [] }, undefined, at).text;

describe('turn summary bulk-drain hint', () => {
  it('surfaces fresh items above a large previously seen backlog without resolving it', () => {
    const old = notes(1016, 'old').map(m => ({ ...m, priority: 6, transport: 'unknown' as const, state: 'reply-pending' as const }));
    const fresh = { ...note('fresh', 'new'), state: 'unread' as const, transport: 'unread' as const };
    const result = renderTurnSummary('ring', [...old, fresh]);
    expect(result.total).toBe(1017);
    expect(result.messages[0].messageId).toBe('fresh');
  });
  it('names the exact bulk command for the room holding most pending notices', () => {
    const text = render([...notes(5, 'r1'), ...notes(STALE_HINT_MIN_PENDING, 'r2')]);
    expect(text).toContain(`(${STALE_HINT_MIN_PENDING} in r2): \`reverie agent chat handle -r r2 --before <ISO time> --stale\``);
  });
  it('says nothing for a short pending list', () => {
    expect(render(notes(STALE_HINT_MIN_PENDING - 1, 'r1'))).not.toContain('chat handle');
  });
  it('never depends on the clock, so the hook dedupe still holds', () => {
    const candidates = notes(STALE_HINT_MIN_PENDING, 'r1');
    expect(render(candidates, now + 7 * 24 * 3600000)).toBe(render(candidates, now));
  });
});
