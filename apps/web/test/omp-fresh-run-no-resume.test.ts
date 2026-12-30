/**
 * @fileoverview Pins the "Run OMP always resumes" bug found live 2026-08-27,
 * and its follow-on fix for the sibling-aliasing bug found in upstream PR
 * review (Ark0N/Codeman#353).
 *
 * Session._pinOmpRespawnId() resolves-and-pins the newest on-disk omp
 * conversation as a side effect on `this._ompConfig`. That is correct ONLY
 * immediately before a confirmed dead-pane respawn or an in-place restart.
 * Building options alone leaves the saved conversation untouched. Pinning
 * used to run eagerly inside `_buildRespawnPaneOptions()`,
 * which startInteractive() calls unconditionally (including for a genuinely
 * brand-new session, and for a boot-recovery reattach to a pane that turns
 * out to still be alive): a fresh "Run OMP" click in a working directory
 * with any prior omp history silently launched `--resume <old-id>` instead
 * of a clean `omp` invocation, and — with two omp tabs in the same case dir
 * — a live pane's `_ompConfig`/`claudeSessionId` could get mis-pinned to
 * whichever sibling's file happened to be newest on disk, even though
 * nothing was actually being respawned. Resolution now happens only inside
 * `_pinOmpRespawnId()`, called by a caller that has already confirmed a
 * real respawn is happening.
 */
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { muxNameForSession } from '../src/mux-interface.js';
import { Session } from '../src/session.js';
import { stopTestSessions } from './helpers/session-terminal.js';
import { TmuxManager } from '../src/tmux-manager.js';
import type { MuxSession, SessionRemote } from '../src/types.js';
import { fakeTerminalOwner } from './helpers/fake-terminal-owner.js';
import { fakeTmuxEffects } from './helpers/fake-tmux-effects.js';

describe('OMP: fresh session vs. reattach must not share resumeSessionId resolution', () => {
  const workingDir = join(homedir(), 'reverie-cases', 'resume-test');
  const sessionDir = join(homedir(), '.omp', 'agent', 'sessions', '-reverie-cases-resume-test');
  const sessions: Session[] = [];

  afterEach(async () => {
    await stopTestSessions(sessions);
    rmSync(join(homedir(), '.omp'), { recursive: true, force: true });
  });

  function seedOmpSessionFile(id: string) {
    mkdirSync(workingDir, { recursive: true });
    mkdirSync(sessionDir, { recursive: true });
    // resolveAndClaimOmpSessionId() verifies the file's own header (not just
    // the filename), mirroring the real `omp` session-file shape — the
    // header's `cwd` must match `workingDir` for the candidate to count.
    const header = `${JSON.stringify({ type: 'session', id, cwd: workingDir })}\n`;
    writeFileSync(join(sessionDir, `2026-08-27T17-31-08-001Z_${id}.jsonl`), header);
  }

  it('a brand-new session (no prior mux session) never inherits an on-disk conversation', async () => {
    seedOmpSessionFile('old-conversation-id');

    const session = new Session({
      workingDir,
      mode: 'omp',
      mux: new TmuxManager(),
      useMux: true,
    });
    sessions.push(session);

    await session.startInteractive();
    const state = session.toState();

    expect(state.ompConfig).toBeUndefined();
    expect(session.claudeSessionId).toBe(session.id);
  });

  it('a plain reattach to an existing mux session (pane still alive) does NOT pin', async () => {
    seedOmpSessionFile('sibling-conversation-id');

    const id = 'd29bfe5e-93ba-45ea-ae95-38823e320c11';
    const muxSession: MuxSession = {
      sessionId: id,
      muxName: muxNameForSession(id),
      pid: 4242,
      createdAt: Date.now(),
      workingDir,
      mode: 'omp',
      attached: false,
    };
    const { transport } = fakeTmuxEffects((effect) => {
      if (typeof effect === 'object' && 'startupPane' in effect && effect.startupPane.name === muxSession.muxName) {
        return { startupPane: 'live' };
      }
    });
    const mux = new TmuxManager(fakeTerminalOwner({ effects: transport }));
    mux.registerSession(muxSession);
    const create = vi.spyOn(mux, 'createSession');
    const respawn = vi.spyOn(mux, 'respawnPane');

    const session = new Session({
      id,
      workingDir,
      mode: 'omp',
      mux,
      useMux: true,
      muxSession,
    });
    sessions.push(session);

    try {
      await session.startInteractive();
      expect(mux.getSession(id)).toBe(muxSession);
      expect(create).not.toHaveBeenCalled();
      expect(respawn).not.toHaveBeenCalled();
      expect(session.toState().ompConfig?.resumeSessionId).toBeUndefined();
      expect(session.claudeSessionId).toBe(id);
    } finally {
      mux.destroy();
    }
  });

  it('_pinOmpRespawnId() resolves and pins the real id once a respawn is confirmed', () => {
    seedOmpSessionFile('real-omp-uuid');

    const muxSession: MuxSession = {
      sessionId: 'placeholder',
      muxName: 'reverie-deadbeef',
      pid: 1,
      createdAt: Date.now(),
      workingDir,
      mode: 'omp',
      attached: false,
    };

    const session = new Session({
      workingDir,
      mode: 'omp',
      mux: new TmuxManager(),
      useMux: true,
      muxSession,
    });
    sessions.push(session);

    (session as unknown as { _pinOmpRespawnId(): void })._pinOmpRespawnId();

    expect(session.toState().ompConfig?.resumeSessionId).toBe('real-omp-uuid');
    expect(session.claudeSessionId).toBe('real-omp-uuid');
  });

  it("a remote session never resolves --resume from this host's local ~/.omp, even when a same-named local session file exists", () => {
    // Seed a LOCAL session file whose directory mangle happens to match this
    // remote session's remotePath. If _pinOmpRespawnId() ever fell through to
    // resolveAndClaimOmpSessionId() for a remote session, it would wrongly
    // claim/pin this unrelated local conversation's id onto the remote respawn.
    seedOmpSessionFile('wrong-local-conversation-id');

    const remote: SessionRemote = {
      hostId: 'remote-box',
      label: 'remote-box',
      host: 'remote-box',
      username: 'someone',
      remotePath: workingDir,
      owned: true,
    };

    const muxSession: MuxSession = {
      sessionId: 'placeholder',
      muxName: 'reverie-deadbeef',
      pid: 1,
      createdAt: Date.now(),
      workingDir,
      mode: 'omp',
      attached: false,
    };

    const session = new Session({
      workingDir,
      mode: 'omp',
      mux: new TmuxManager(),
      useMux: true,
      muxSession,
      remote,
    });
    sessions.push(session);

    (session as unknown as { _pinOmpRespawnId(): void })._pinOmpRespawnId();

    const state = session.toState();
    expect(state.ompConfig?.resumeSessionId).toBeUndefined();
    expect(state.ompConfig?.continueSession).toBeUndefined();
    expect(session.claudeSessionId).toBe(session.id);
  });

  it('_maybeCaptureOmpSessionId() is subject to the same remote guard, so a first idle turn cannot alias a remote session onto a local conversation', () => {
    // The sibling guard in _pinOmpRespawnId has the test above; this one runs on
    // the FIRST turn going idle, before any respawn, and reads the same local
    // ~/.omp tree. Without the `this._remote` early return it would claim this
    // unrelated local conversation's uuid as the remote session's identity, and
    // every later respawn would then inherit the wrong pin.
    seedOmpSessionFile('wrong-local-conversation-id');

    const remote: SessionRemote = {
      hostId: 'remote-box',
      label: 'remote-box',
      host: 'remote-box',
      username: 'someone',
      remotePath: workingDir,
      owned: true,
    };

    const muxSession: MuxSession = {
      sessionId: 'placeholder',
      muxName: 'reverie-deadbeef',
      pid: 1,
      createdAt: Date.now(),
      workingDir,
      mode: 'omp',
      attached: false,
    };

    const session = new Session({
      workingDir,
      mode: 'omp',
      mux: new TmuxManager(),
      useMux: true,
      muxSession,
      remote,
    });
    sessions.push(session);

    (session as unknown as { _maybeCaptureOmpSessionId(): void })._maybeCaptureOmpSessionId();

    expect(session.claudeSessionId).toBe(session.id);
    expect(session.toState().ompConfig?.resumeSessionId).toBeUndefined();
  });
});
