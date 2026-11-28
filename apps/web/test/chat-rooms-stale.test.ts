/**
 * A room list that cannot be read again is never shown as an empty office.
 *
 * Observed 2026-11-27: the owner's browser kept dropping its own connections, the room list read failed and the page
 * showed "No channels here yet". The shell now keeps the last good list, says since when and why, offers Retry, and reads
 * it again when the stream is back. The real chatroom-ui.js and chat-app.js in jsdom against the in-memory chat server.
 */
import { expect, it } from 'vitest';
import { agent, createHarness, member, message, room } from './helpers/chat-app-harness.mjs';

const A = '00000026-002d-4000-8000-00000000003c';
const sessions = [{ id: A, name: 'alpha', mode: 'claude' }];
const rooms = () => [
  room('r1', 'General', [member(A, 'alpha')], { messages: [message('m1', 'r1', agent(A, 'alpha'), 'hi', 1000)] }),
];
const settle = (ms = 40) => new Promise((resolve) => setTimeout(resolve, ms));

it('keeps the last good room list on a failed read, says why, and Retry reads it again', async () => {
  const h = await createHarness({ sessions, rooms: rooms() });
  try {
    const sidebar = () => h.document.querySelector('.ca-sidebar') ?? h.document.body;
    expect(sidebar().textContent).toContain('General');
    h.server.roomsError = 'Server busy';
    await h.shell.refreshRooms({ keepRoom: true });
    await settle();
    const note = h.document.querySelector('.ca-stale-note');
    expect(note?.getAttribute('role')).toBe('status');
    expect(note?.textContent).toMatch(
      /^Showing the rooms as read at .+ \(Server busy\)\. They are read again when the connection is back\.Retry$/
    );
    expect(sidebar().textContent).toContain('General');
    expect(sidebar().textContent).not.toContain('No channels here yet');
    h.server.roomsError = undefined;
    const reads = h.server.calls.filter((call) => call.method === 'GET' && call.path === '/api/chatrooms').length;
    h.document.querySelector<HTMLButtonElement>('button[aria-label="Retry reading the rooms"]')!.click();
    await settle();
    expect(h.server.calls.filter((call) => call.method === 'GET' && call.path === '/api/chatrooms').length).toBe(
      reads + 1
    );
    expect(h.document.querySelector('.ca-stale-note')).toBeNull();
  } finally {
    h.dom.window.close();
  }
});

it('says the rooms could not be read rather than that there are none, and reads them when the stream is back', async () => {
  const h = await createHarness({ sessions, rooms: rooms(), loadShell: false });
  try {
    h.server.roomsError = 'Network error';
    await h.startShell();
    await settle(80);
    expect(h.document.querySelector('.ca-stale-note')?.textContent).toContain(
      'The rooms could not be read yet (Network error)'
    );
    expect(h.document.body.textContent).not.toContain('No channels here yet');
    h.server.roomsError = undefined;
    h.app.setConnectionStatus('reconnecting');
    h.app.setConnectionStatus('connected');
    await settle(80);
    expect(h.document.querySelector('.ca-stale-note')).toBeNull();
    expect(h.document.body.textContent).toContain('General');
  } finally {
    h.dom.window.close();
  }
});
