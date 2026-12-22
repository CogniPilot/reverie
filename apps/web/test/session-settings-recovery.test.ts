/**
 * @fileoverview The settings a user puts on a session survive a Reverie restart.
 *
 * `restoreMuxSessions()` (server.ts) rebuilds a Session around a surviving tmux pane from
 * `state.json`, and `reapplyPersistedSessionState()` does the same for a reboot restore. A
 * setting one of them forgets is silently reset on the next persist, which writes `toState()`
 * wholesale. Found live: after a restart a session came back with its name, auto-clear and
 * auto-compact but with its tab colour, pin and image watcher gone.
 *
 * The source checks pin the shared boot and reboot wiring. The runtime fixture
 * in owner-stop-restore-production.test.ts also exercises the actual restore.
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { Session } from '../src/session.js';

const SRC = fileURLToPath(new URL('../src', import.meta.url));
const server = readFileSync(join(SRC, 'web', 'server.ts'), 'utf-8');

function functionBody(name: string): string {
  const start = server.indexOf(`async ${name}(`);
  expect(start, `${name} not found`).toBeGreaterThan(-1);
  const next = server.indexOf('\n  /**', start);
  return server.slice(start, next === -1 ? undefined : next);
}

describe('restoreMuxSessions() hands back every persisted user setting', () => {
  const body = functionBody('restoreMuxSessions');

  it.each([
    ['name', /name:\s*sessionName/],
    ['name source', /nameSource:\s*savedState\?\.nameSource/],
  ])('%s', (_label, pattern) => {
    expect(body).toMatch(pattern);
  });

  it('sets the image-watcher flag before the listeners read it', () => {
    const before = body.indexOf("await this.reapplyPersistedSessionState(session, savedState, 'before-spawn')");
    expect(before).toBeGreaterThan(-1);
    expect(before).toBeLessThan(body.indexOf('await this.setupSessionListeners(session)'));
  });

  it('restores everything the reboot-restore path restores', () => {
    const reapply = functionBody('reapplyPersistedSessionState');
    expect(body).toContain("await this.reapplyPersistedSessionState(session, savedState, 'after-spawn')");
    for (const setting of ['setColor(', 'restorePin(', 'imageWatcherEnabled =', 'flickerFilterEnabled =',
      'setAutoClear(', 'setAutoCompact(', 'restoreAutoResume(', 'setNice(', 'restoreTokens(']) {
      expect(reapply, `reapply lacks ${setting}`).toContain(setting);
    }
  });
});

describe('the setters round-trip through toState()', () => {
  it('keeps colour, pin, image watcher and name source', () => {
    const original = new Session({ workingDir: '/tmp', mode: 'shell', name: 'custom name', nameSource: 'manual' });
    original.setColor('red');
    original.setPinned(true);
    original.imageWatcherEnabled = true;
    const state = original.toState();

    const rebuilt = new Session({ workingDir: '/tmp', mode: 'shell', name: state.name, nameSource: state.nameSource });
    rebuilt.setColor(state.color!);
    rebuilt.restorePin(true, state.pinnedAt);
    rebuilt.imageWatcherEnabled = state.imageWatcherEnabled!;
    const after = rebuilt.toState();

    expect(after).toMatchObject({
      name: 'custom name',
      nameSource: 'manual',
      color: 'red',
      pinned: true,
      pinnedAt: state.pinnedAt,
      imageWatcherEnabled: true,
    });
  });
});
