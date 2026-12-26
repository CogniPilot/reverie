import { appendFileSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { LiveSessionMap, type TranscriptObservation } from '../src/rust-front/live-session-map.js';
import type { Session } from '../src/session.js';

function session(id: string): Session {
  return { id } as Session;
}

describe('native transcript observer', () => {
  it('retires the old watch and any queued events when a session is replaced under the same ID', async () => {
    const root = mkdtempSync(join(tmpdir(), 'reverie-transcript-'));
    const sessions = new LiveSessionMap();
    const path = join(root, 'claude.jsonl');
    const originalEvents: TranscriptObservation[] = [];
    const replacementEvents: TranscriptObservation[] = [];
    const id = 'session-fixture';
    try {
      writeFileSync(path, '');
      sessions.set(id, session(id));
      let originalCurrent: (() => boolean) | undefined;
      sessions.watchTranscript(id, path, (event, current) => {
        originalCurrent = current;
        originalEvents.push(event);
        sessions.set(id, session(id));
      });
      expect(sessions.transcriptPath(id)).toBe(path);
      appendFileSync(path, '{"type":"result"}\n{"type":"result"}\n');
      await vi.waitFor(() => expect(originalCurrent).toBeDefined());
      expect(originalEvents).toEqual([{ kind: 'complete' }]);
      expect(originalCurrent!()).toBe(false);
      expect(sessions.transcriptPath(id)).toBeNull();

      sessions.watchTranscript(id, path, event => replacementEvents.push(event));
      appendFileSync(path, '{"type":"user","message":{"content":"review"}}\n');
      await vi.waitFor(() => expect(replacementEvents).toEqual([{ kind: 'userPrompt', text: 'review' }]));
      sessions.stopTranscript(id);
      expect(sessions.transcriptPath(id)).toBeNull();
    } finally {
      sessions.clear();
      rmSync(root, { recursive: true, force: true });
    }
  });
});
