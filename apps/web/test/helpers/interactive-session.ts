import { expect, onTestFinished } from 'vitest';

/** Server shutdown preserves interactive sessions for reconnection. Release
 * each session through its own test server before that server closes. */
export function trackInteractiveSession(baseUrl: string, id: string): string {
  if (!id || typeof id !== 'string') throw new Error('Missing fixture session ID');
  const url = `${baseUrl}/api/sessions/${encodeURIComponent(id)}`;
  onTestFinished(async () => {
    const removed = await fetch(url, { method: 'DELETE' });
    expect(await removed.json()).toMatchObject({ success: true });
  });
  return url;
}
