import { execFileSync } from 'node:child_process';
import { spawn as spawnPty } from 'node-pty';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';

/** Must exceed the native desktop sizing hold (90s). */
const PAST_IDLE_MS = 91_000;

type ResizeableSessionInternals = {
  ptyProcess: { resize: (cols: number, rows: number) => void };
  terminalState: { recordPtySize(cols: number, rows: number): void };
};

function attachFakePty(session: Session, cols = 160, rows = 48) {
  const resize = vi.fn();
  const internals = session as unknown as ResizeableSessionInternals;
  internals.ptyProcess = { resize };
  internals.terminalState.recordPtySize(cols, rows);
  return resize;
}

describe('Session.ptyGeometry', () => {
  // An unattached session has no geometry to report (issue #464).
  it('reports nothing for a session that has no pane', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    expect(session.ptyGeometry).toBeNull();
  });

  it('still reports nothing after a resize it could not apply', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    session.resize(45, 20, { viewportType: 'mobile' });
    // The resize was swallowed (no pty to resize), so there is no geometry to
    // report — NOT the 120x40 the fields still hold.
    expect(session.ptyGeometry).toBeNull();
  });

  it('reports the pane geometry once a pane exists, and follows a resize', () => {
    // The contrast, so "always null" would fail this.
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    attachFakePty(session, 160, 48);
    expect(session.ptyGeometry).toEqual({ cols: 160, rows: 48 });

    session.resize(62, 40, { viewportType: 'mobile' });
    expect(session.ptyGeometry).toEqual({ cols: 62, rows: 40 });
  });

  it('reports and deduplicates a new size only after the resize succeeds', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);
    resize.mockImplementationOnce(() => { throw new Error('PTY resize failed'); });

    expect(() => session.resize(62, 40)).toThrow('PTY resize failed');
    expect(session.ptyGeometry).toEqual({ cols: 160, rows: 48 });
    session.resize(62, 40);
    expect(resize).toHaveBeenCalledTimes(2);
    expect(session.ptyGeometry).toEqual({ cols: 62, rows: 40 });
  });

  it.runIf(process.platform === 'linux')('resizes the attached Linux terminal through Rust', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const pty = spawnPty(process.execPath, ['-e', 'console.log("ready"); process.stdin.resume()'], { cols: 120, rows: 40 });
    const tty = Reflect.get(pty, 'ptsName') as string;
    const exited = new Promise<void>((resolve) => pty.onExit(() => resolve()));
    const ready = new Promise<void>((resolve) => pty.onData(() => resolve()));
    try {
      await ready;
      Object.assign(session, { ptyProcess: pty });
      session.resize(94, 32);
      expect(execFileSync('stty', ['-F', tty, 'size'], { encoding: 'utf8' }).trim()).toBe('32 94');
      expect(session.ptyGeometry).toEqual({ cols: 94, rows: 32 });
    } finally {
      pty.kill();
      await exited;
    }
    expect(() => session.resize(96, 33)).toThrow('attached terminal resize could not be confirmed');
    expect(session.ptyGeometry).toEqual({ cols: 94, rows: 32 });
  });
});

describe('Session resize arbitration', () => {
  it('lets a mobile-only session shrink below the spawn default (no desktop connected)', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);

    session.resize(48, 28, { viewportType: 'mobile' });

    expect(resize).toHaveBeenCalledWith(48, 28);
  });

  it('lets a mobile-only session shrink rows only', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);

    session.resize(160, 28, { viewportType: 'mobile' });

    expect(resize).toHaveBeenCalledWith(160, 28);
  });

  it('lets a mobile-only session re-grow after shrinking', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);

    session.resize(48, 28, { viewportType: 'mobile' });
    session.resize(80, 36, { viewportType: 'tablet' });

    expect(resize).toHaveBeenNthCalledWith(1, 48, 28);
    expect(resize).toHaveBeenNthCalledWith(2, 80, 36);
  });

  it('ignores mobile resizes while a desktop connection holds a sizing claim', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);
    const desktop = '1';

    session.claimDesktopSizing(desktop);
    session.resize(48, 28, { viewportType: 'mobile' });
    // Grow is ignored too — it would reflow the desktop view just the same.
    session.resize(200, 60, { viewportType: 'tablet' });

    expect(resize).not.toHaveBeenCalled();
  });

  it('always applies desktop resizes, claim or not', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);

    session.claimDesktopSizing('1');
    session.resize(120, 40, { viewportType: 'desktop' });

    expect(resize).toHaveBeenCalledWith(120, 40);
  });

  it('restores mobile control once the desktop claim is released', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);
    const desktop = '1';

    session.claimDesktopSizing(desktop);
    session.resize(48, 28, { viewportType: 'mobile' });
    expect(resize).not.toHaveBeenCalled();

    session.releaseDesktopSizing(desktop);
    session.resize(48, 28, { viewportType: 'mobile' });
    expect(resize).toHaveBeenCalledWith(48, 28);
  });

  it('keeps ignoring mobile resizes until every desktop claim is released', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);
    const desktopA = '1';
    const desktopB = '2';

    session.claimDesktopSizing(desktopA);
    session.claimDesktopSizing(desktopB);
    session.releaseDesktopSizing(desktopA);
    session.resize(48, 28, { viewportType: 'mobile' });
    expect(resize).not.toHaveBeenCalled();

    session.releaseDesktopSizing(desktopB);
    session.resize(48, 28, { viewportType: 'mobile' });
    expect(resize).toHaveBeenCalledWith(48, 28);
  });

  it('applies untyped (legacy/API) resizes regardless of claims', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 160, 48);

    session.claimDesktopSizing('1');
    session.resize(100, 30);

    expect(resize).toHaveBeenCalledWith(100, 30);
  });

  it('applies forced resizes even when the dimensions did not change', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const resize = attachFakePty(session, 120, 40);

    session.resize(120, 40, { force: true });

    expect(resize).toHaveBeenCalledWith(120, 40);
  });

  describe('idle-desktop override (whoever is active wins)', () => {
    afterEach(() => {
      vi.useRealTimers();
    });

    it('lets a mobile client take the pane once the desktop claim goes idle', () => {
      vi.useFakeTimers();
      const session = new Session({ workingDir: '/tmp', mode: 'shell' });
      const resize = attachFakePty(session, 160, 48);

      session.claimDesktopSizing('1');
      session.resize(48, 28, { viewportType: 'mobile' });
      expect(resize).not.toHaveBeenCalled(); // fresh claim → ignored

      vi.advanceTimersByTime(PAST_IDLE_MS);
      session.resize(48, 28, { viewportType: 'mobile' });
      expect(resize).toHaveBeenCalledWith(48, 28); // idle desktop → applied
    });

    it('keeps blocking mobile while the desktop stays active via typed input', () => {
      vi.useFakeTimers();
      const session = new Session({ workingDir: '/tmp', mode: 'shell' });
      const resize = attachFakePty(session, 160, 48);

      session.claimDesktopSizing('1');
      vi.advanceTimersByTime(PAST_IDLE_MS - 10_000);
      session.noteDesktopActivity(); // user typed on desktop
      vi.advanceTimersByTime(20_000); // idle since claim, but not since input

      session.resize(48, 28, { viewportType: 'mobile' });
      expect(resize).not.toHaveBeenCalled();
    });

    it('re-asserts the desktop layout on desktop input after a mobile override', () => {
      vi.useFakeTimers();
      const session = new Session({ workingDir: '/tmp', mode: 'shell' });
      const resize = attachFakePty(session, 160, 48);

      session.resize(208, 45, { viewportType: 'desktop' }); // desktop sizes the pane
      session.claimDesktopSizing('1');
      vi.advanceTimersByTime(PAST_IDLE_MS);

      session.resize(48, 28, { viewportType: 'mobile' }); // phone takes over
      expect(resize).toHaveBeenLastCalledWith(48, 28);

      session.noteDesktopActivity(); // desktop user types again
      expect(resize).toHaveBeenLastCalledWith(208, 45); // layout restored
    });

    it('does not re-assert when no mobile override happened', () => {
      const session = new Session({ workingDir: '/tmp', mode: 'shell' });
      const resize = attachFakePty(session, 160, 48);

      session.resize(208, 45, { viewportType: 'desktop' });
      resize.mockClear();
      session.noteDesktopActivity();
      expect(resize).not.toHaveBeenCalled();
    });
  });
});
