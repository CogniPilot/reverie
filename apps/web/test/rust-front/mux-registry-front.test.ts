/**
 * The mux registry end to end: a mux manager in this process behind a real front, whose terminal owner holds the
 * registry, restores it from `mux-sessions.json` and is that file's only writer. A private tmux server stands for
 * the laptops' sessions.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { MuxSession } from '../../src/mux-interface.js';
import { MuxSessionMetadataStore } from '../helpers/mux-session-metadata-store.js';
import type { FrontChannel } from '../../src/rust-front/front.js';
import { frontDataDir } from '../../src/rust-front/launch.js';
import { TerminalLane, terminalReads, terminalState } from '../../src/rust-front/terminals.js';
import { TmuxManager } from '../../src/tmux-manager.js';
import { Session } from '../../src/session.js';
import { TerminalInputService } from '../../src/web/terminal-input-service.js';
import { terminalOwner } from '../../src/rust-front/terminal-owner.js';
import { FrontTerminalRecording } from '../../src/rust-front/terminal-recording.js';
import { FrontSessionWaits } from '../../src/rust-front/terminal-waits.js';
import { MuxMetadataPublicationDeferredError } from '../../src/rust-front/mux-publication.js';
import { startBehindFront } from '../helpers/front.js';
import { FIXTURES, changed, created } from '../helpers/mux-rows.js';

const SOCKET = `lane-mux-${process.pid}`;

function hasTmux(): boolean {
  try {
    execFileSync('tmux', ['-V'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

const tmux = (...args: string[]) =>
  execFileSync('tmux', ['-L', SOCKET, '-f', '/dev/null', ...args], { encoding: 'utf8' });

const pane = (name: string) => Number(tmux('display-message', '-p', '-t', `=${name}:`, '#{pane_pid}').trim());

/** What a pane shows, with its cursor. Its `cat` echoes any byte typed into it. */
const screen = (name: string) =>
  tmux('display-message', '-p', '-t', `=${name}:`, '#{cursor_x},#{cursor_y}') + tmux('capture-pane', '-p', '-t', `=${name}:`);

const row = (properties: Record<string, unknown>) => properties as unknown as MuxSession;

const fixture = (name: string) => readFileSync(join(FIXTURES, name), 'utf8');

describe.skipIf(process.platform !== 'linux' || !hasTmux())('the mux registry of the front', () => {
  const file = join(frontDataDir(process.env), 'mux-sessions.json');
  let channel: FrontChannel;
  let lane: TerminalLane;
  let mux: TmuxManager;
  let saved: string;
  let savedAt: number;
  const panes = { 'reverie-a11ce001': 0, 'reverie-0dd0c0de': 0 };

  /** A manager as the server builds it: on the lane, with the owner's registry. */
  const manager = () => new TmuxManager(terminalOwner(lane));

  // A definite pre-rename refusal keeps the latest snapshot queued. Wait
  // for the owner's automatic retry, then require a confirmed flush before
  // inspecting the file or restarting. An uncertain write fails immediately.
  async function waitForSavedRegistry() {
    try {
      await mux.flushSessionMetadata();
    } catch (error) {
      if (!(error instanceof MuxMetadataPublicationDeferredError)) throw error;
      await expect.poll(() => mux.getMuxMetadataPublicationStatus().kind, { timeout: 5000 }).not.toBe('retrying');
      await mux.flushSessionMetadata();
    }
  }

  /** Start a front on the data directory and build a manager behind it. */
  const attach = async () => {
    await startBehindFront({
      start: async (front) => {
        channel = front;
      },
    });
    lane = new TerminalLane();
    mux = manager();
  };

  beforeAll(async () => {
    process.env.REVERIE_TMUX_SOCKET = SOCKET;
    for (const name of Object.keys(panes) as Array<keyof typeof panes>) {
      panes[name] = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', name, 'cat').trim());
    }
    // What an earlier office saved: one session whose pane is still there under an older pid, one whose tmux session
    // is gone, and a field this version does not know.
    saved = JSON.stringify(
      [
        { sessionId: 'a11ce001', muxName: 'reverie-a11ce001', pid: 1, createdAt: 5, workingDir: '/w', mode: 'shell', attached: true, futureField: [1, 2.5] },
        { sessionId: 'd0de0001', muxName: 'reverie-d0de0001', pid: 2, createdAt: 6, workingDir: '/w', mode: 'claude', attached: false, name: 'Gone' },
      ],
      null,
      2
    );
    mkdirSync(frontDataDir(process.env), { recursive: true });
    writeFileSync(file, saved);
    savedAt = statSync(file).mtimeMs;
    await attach();
  }, 120_000);

  afterAll(async () => {
    lane?.close();
    await channel?.finish(10_000).catch(() => undefined);
    try {
      tmux('kill-server');
    } catch {
      // The server is already gone.
    }
    delete process.env.REVERIE_TMUX_SOCKET;
    rmSync(file, { force: true });
  }, 60_000);

  it('holds at boot what the file held, and has written, typed and started nothing', () => {
    expect(mux.getSessions()).toEqual(JSON.parse(saved));
    expect(Object.keys(mux.getSession('a11ce001')!)).toEqual(Object.keys(JSON.parse(saved)[0]));
    expect(readFileSync(file, 'utf8')).toBe(saved);
    expect(statSync(file).mtimeMs).toBe(savedAt);
    for (const [name, pid] of Object.entries(panes)) expect(pane(name)).toBe(pid);
    expect(tmux('list-sessions', '-F', '#{session_name}').trim().split('\n').sort()).toEqual(Object.keys(panes).sort());
    expect(mux.getMuxMetadataPublicationStatus()).toMatchObject({ version: 1, kind: 'no-hold-observed' });
    // The grant selector of the file is the one the console's own writer gave it.
    expect(mux.muxMetadataResourceId()).toBe(new MuxSessionMetadataStore(file).resourceId());
  });

  it('gives one object per registered row, to every manager call and across a change', async () => {
    const session = mux.getSession('a11ce001')!;
    expect(mux.getSession('a11ce001')).toBe(session);
    expect(mux.getSessions()[0]).toBe(session);
    const registration = mux.inputRegistration('a11ce001', session);
    expect(registration).toBeDefined();
    expect(mux.updateSessionName('a11ce001', 'Named')).toBe(true);
    expect(mux.getSession('a11ce001')).toBe(session);
    expect(session.name).toBe('Named');
    await waitForSavedRegistry();
    const rows = JSON.parse(readFileSync(file, 'utf8')) as Array<Record<string, unknown>>;
    expect(rows[0]).toEqual({ ...JSON.parse(saved)[0], name: 'Named' });
    expect(Object.keys(rows[0]).at(-1)).toBe('name');
    // A second view of the same registry, as a console restarted behind the same owner would have.
    expect(manager().getSession('a11ce001')).toEqual(session);
  });

  it('takes a change the owner holds into the same object, and keeps a change made here until it is saved', async () => {
    const session = mux.getSession('a11ce001')!;
    // Changed in place and not saved yet, as the manager's callers change rows.
    session.attached = false;
    // The owner takes another change of the same row, here from a second view of the registry.
    expect(manager().updateSessionName('a11ce001', 'Theirs')).toBe(true);
    expect(mux.getSession('a11ce001')).toBe(session);
    expect(session.name).toBe('Theirs');
    expect(session.attached).toBe(false);
    mux.setAttached('a11ce001', false);
    await waitForSavedRegistry();
    const [row] = JSON.parse(readFileSync(file, 'utf8')) as Array<Record<string, unknown>>;
    expect(row).toEqual({ ...JSON.parse(saved)[0], attached: false, name: 'Theirs' });
    expect(manager().getSession('a11ce001')).toEqual(session);
  });

  it('reconciles with tmux: a pane is noted, a dead session leaves, an unknown one is registered', async () => {
    const alive = mux.getSession('a11ce001')!;
    const died: string[] = [];
    mux.on('sessionDied', ({ sessionId }: { sessionId: string }) => died.push(sessionId));
    const result = await mux.reconcileSessions();
    expect(result).toEqual({ alive: ['a11ce001'], dead: ['d0de0001'], discovered: ['restored-0dd0c0de'] });
    expect(died).toEqual(['d0de0001']);
    // The tracked row is the same object, with the pane tmux has now.
    expect(mux.getSession('a11ce001')).toBe(alive);
    expect(alive.pid).toBe(panes['reverie-a11ce001']);
    expect(mux.getSession('d0de0001')).toBeUndefined();
    expect(mux.getSession('restored-0dd0c0de')).toMatchObject({
      sessionId: 'restored-0dd0c0de',
      muxName: 'reverie-0dd0c0de',
      pid: panes['reverie-0dd0c0de'],
      mode: 'claude',
      attached: false,
      name: 'Restored: reverie-0dd0c0de',
      discovered: true,
    });
    await waitForSavedRegistry();
    expect(JSON.parse(readFileSync(file, 'utf8'))).toEqual(JSON.parse(JSON.stringify(mux.getSessions())));
    // Reconciling asked tmux and changed nothing there.
    for (const [name, pid] of Object.entries(panes)) expect(pane(name)).toBe(pid);
    // A second reconciliation finds nothing new.
    expect(await mux.reconcileSessions()).toEqual({ alive: ['a11ce001', 'restored-0dd0c0de'], dead: [], discovered: [] });
  });

  it('reports a pane that exited, and forgets it when asked', async () => {
    tmux('set-option', '-g', 'remain-on-exit', 'on');
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', 'reverie-e817ed01', 'exit 3').trim());
    mux.registerSession(row({ sessionId: 'e817ed01', muxName: 'reverie-e817ed01', pid, createdAt: 9, workingDir: '/w', mode: 'shell', attached: false }));
    await expect
      .poll(async () => {
        await mux.refreshPaneExits();
        return mux.getPaneExit('reverie-e817ed01')?.status;
      }, { timeout: 20_000 })
      .toBe(3);
    expect(mux.getPaneExitReadCount('reverie-e817ed01')).toBeGreaterThanOrEqual(1);
    expect(mux.getPaneExit('reverie-a11ce001')).toBeUndefined();
    mux.clearPaneExit('reverie-e817ed01');
    expect(mux.getPaneExit('reverie-e817ed01')).toBeUndefined();
    expect(mux.getPaneExitReadCount('reverie-e817ed01')).toBe(0);
    expect(await mux.killSession('e817ed01')).toBe(true);
    expect(mux.getSession('e817ed01')).toBeUndefined();
    expect(tmux('list-sessions', '-F', '#{session_name}').trim().split('\n')).not.toContain('reverie-e817ed01');
  });

  it('claims a session id for one create at a time and gives a lost claim back', () => {
    const begin = () => terminalReads().request({ muxBegin: { sessionId: 'claimed1' } });
    const first = begin() as { muxBegun: { mutation: { sessionId: string; serial: number } } };
    expect(terminalState().mux?.mutations).toEqual([first.muxBegun.mutation]);
    expect(begin).toThrow(expect.objectContaining({ statusCode: 409 }));
    expect(terminalReads().request({ muxAbandon: { sessionId: 'claimed1' } })).toBe('muxDone');
    expect(terminalState().mux?.mutations).toEqual([]);
  });

  it('owns the attach client, its input and size, and reaps it without ending the pane', async () => {
    const sessionId = 'a77ac001';
    const muxName = 'reverie-a77ac001';
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', muxName,
      'stty -echo; printf "fixture pane ready\\n"; exec cat'));
    let attachment: Awaited<ReturnType<TmuxManager['attachClient']>>;
    try {
      mux.registerSession(row({ sessionId, muxName, pid, workingDir: process.cwd(), createdAt: 9, mode: 'shell', attached: true }));
      const recording = new FrontTerminalRecording(65536, 8192);
      attachment = await mux.attachClient(mux.getSession(sessionId)!, 80, 24, false, {
        policy: 'full',
        recording: recording.displayHandle(),
      });
      if (!attachment) throw new Error('Expected the native front to own the attachment');
      await expect.poll(() => {
        try {
          attachment!.confirmClient();
          return true;
        } catch {
          return false;
        }
      }, { timeout: 5000 }).toBe(true);
      await expect.poll(() => screen(muxName)).toContain('fixture pane ready');
      // No console activity listener has drained this attachment.
      const waits = new FrontSessionWaits(lane, { total: 16, owner: 8, session: 8 });
      const waiting = waits.waitOutput(
        { session: sessionId, timeoutMs: 10_000, aborted: false }, 'native-output-wait', false, undefined,
      );
      if (!('id' in waiting)) throw new Error('Expected a pending wait for the attachment');
      await expect(attachment.writeConfirmed('native-output-wait\n')).resolves.toBe(true);
      await expect(waiting.result).resolves.toMatchObject({ matched: true, immediate: false });
      expect((await recording.snapshot()).match(/native-output-wait/g)).toHaveLength(1);
      let output = '';
      attachment.onData((text) => { output += text; });
      const admission = terminalReads().request({ registerConnection: { sessionId, client: 'desktop-fixture' } }) as
        { connected: { id: number } };
      const connection = admission.connected.id;
      attachment.desktopConnection(String(connection), true);
      expect(attachment.resize(104, 32, 'desktop')).toEqual({ cols: 104, rows: 32 });
      expect(attachment.resize(60, 26, 'mobile', true)).toEqual({ cols: 104, rows: 32 });
      await expect.poll(() => tmux('list-clients', '-t', muxName, '-F', '#{client_width}x#{client_height}').trim())
        .toBe('104x32');
      const paneSize = () => tmux('display-message', '-p', '-t', muxName, '#{pane_width}x#{pane_height}').trim();
      await expect.poll(paneSize).toBe('104x32');
      terminalReads().request({ releaseConnection: { sessionId, connection } });
      expect(attachment.resize(60, 26, 'mobile')).toEqual({ cols: 60, rows: 26 });
      await expect.poll(paneSize).toBe('60x26');
      attachment.write('native-passthrough-✓\n');
      await expect.poll(() => output).toContain('native-passthrough-✓');
      expect((await recording.snapshot()).match(/native-passthrough-✓/g)).toHaveLength(1);
      expect(terminalReads().request({ muxBegin: { sessionId } })).toHaveProperty('muxBegun');
      try {
        expect(() => attachment!.write('must-not-reach-the-pane\n')).toThrow();
        await expect(attachment.writeConfirmed('must-not-reach-the-pane\n')).resolves.toBe(false);
      } finally {
        expect(terminalReads().request({ muxAbandon: { sessionId } })).toBe('muxDone');
      }
      expect(screen(muxName)).not.toContain('must-not-reach-the-pane');
      tmux('respawn-pane', '-k', '-t', `=${muxName}:`, 'stty -echo; exec cat');
      const respawned = pane(muxName);
      expect(respawned).not.toBe(pid);
      await mux.reconcileSessions();
      expect(mux.getSession(sessionId)?.pid).toBe(respawned);
      attachment.confirmClient();
      await expect(attachment.writeConfirmed('same-client-new-pane\n')).resolves.toBe(true);
      await expect.poll(() => output).toContain('same-client-new-pane');

      await Promise.all([attachment.end(), lane.endAttachment(attachment.handle)]);
      await lane.endAttachment(attachment.handle);
      expect(attachment.exitConfirmed).toBe(true);
      expect(tmux('list-clients', '-t', muxName).trim()).toBe('');
      expect(pane(muxName)).toBe(respawned);
    } finally {
      await attachment?.end();
      expect(await mux.killSession(sessionId)).toBe(true);
    }
  });

  it('holds the same sessions after the front restarts, and leaves their panes alone', async () => {
    await waitForSavedRegistry();
    const screens = Object.keys(panes).map(screen);
    const before = JSON.parse(JSON.stringify(mux.getSessions())) as MuxSession[];
    expect(before.map((session) => session.sessionId)).toEqual(['a11ce001', 'restored-0dd0c0de']);
    const bytes = readFileSync(file, 'utf8');
    const writtenAt = statSync(file).mtimeMs;
    lane.close();
    await channel.finish(10_000);
    await attach();
    // A new front and a new owner, on the file the last one left and beside the same tmux server.
    expect(mux.getSessions()).toEqual(before);
    expect(readFileSync(file, 'utf8')).toBe(bytes);
    expect(statSync(file).mtimeMs).toBe(writtenAt);
    for (const [name, pid] of Object.entries(panes)) expect(pane(name)).toBe(pid);
    expect(await mux.reconcileSessions()).toEqual({ alive: ['a11ce001', 'restored-0dd0c0de'], dead: [], discovered: [] });
    // Neither pane was respawned, and no byte was typed into either.
    for (const [name, pid] of Object.entries(panes)) expect(pane(name)).toBe(pid);
    expect(Object.keys(panes).map(screen)).toEqual(screens);
    expect(statSync(file).mtimeMs).toBe(writtenAt);
  });

  it('retires a prior attachment hold and keeps its tag spent across a front restart', async () => {
    const sessionId = 'a77ac002';
    const muxName = 'reverie-a77ac002';
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', muxName,
      'stty -echo; printf "fixture pane ready\\n"; exec cat'));
    const tag = { clientId: '\ud800', seq: 7, fingerprint: 'a'.repeat(64) };
    const open = async () => {
      const client = await mux.attachClient(mux.getSession(sessionId)!, 80, 24, false, { policy: 'full' });
      if (!client) throw new Error('Expected a registered terminal attachment');
      await expect.poll(() => {
        try { client.confirmClient(); return true; } catch { return false; }
      }, { timeout: 5000 }).toBe(true);
      return client;
    };
    let client: Awaited<ReturnType<typeof open>> | undefined;
    try {
      mux.registerSession(row({ sessionId, muxName, pid, workingDir: process.cwd(), createdAt: 9, mode: 'shell', attached: true }));
      client = await open();
      await expect.poll(() => screen(muxName)).toContain('fixture pane ready');
      await expect(client.inputFence(tag)).resolves.toBe(false);
      await expect(client.writeConfirmed('first durable input\n', tag)).resolves.toBe(true);
      await expect.poll(() => screen(muxName)).toContain('first durable input');
      await client.end();
      await waitForSavedRegistry();
      lane.close();
      await channel.finish(10_000);
      // Model an interrupted writer behind a stopped Office. Use the subject
      // minted by the real previous lease and leave only the receipt pending.
      const path = join(frontDataDir(process.env), 'terminal-input-receipts', `${sessionId}.json`);
      const ledger = JSON.parse(readFileSync(path, 'utf8'));
      const interrupted = 'b'.repeat(32);
      ledger.pending = {
        id: interrupted,
        receipt: { ...ledger.recent[0], tag: { ...ledger.recent[0].tag, seq: 8 } },
      };
      writeFileSync(path, JSON.stringify(ledger));
      await attach();

      client = await open();
      expect(JSON.parse(readFileSync(path, 'utf8'))).toMatchObject({ pending: null, last_retired: interrupted });
      await expect(client.inputFence(tag)).resolves.toBe(true);
      await expect(client.writeConfirmed('repeat must be held\n', tag)).resolves.toBe('held');
      await expect(client.writeConfirmed('changed intent must be held\n', { ...tag, fingerprint: 'b'.repeat(64) })).resolves.toBe('held');
      await expect(client.writeConfirmed('interrupted input must be held\n', { ...tag, seq: 8 })).resolves.toBe('held');
      await expect(client.writeConfirmed('next durable input\n', { ...tag, seq: 9 })).resolves.toBe(true);
      await expect.poll(() => screen(muxName)).toContain('next durable input');
      expect(screen(muxName).match(/first durable input/g)).toHaveLength(1);
      expect(screen(muxName)).not.toContain('must be held');
    } finally {
      await client?.end();
      expect(await mux.killSession(sessionId)).toBe(true);
    }
  }, 60_000);

  it('reserves mux keys and revokes an interrupted paste before accepting a new input', async () => {
    const sessionId = 'a77ac003';
    const muxName = 'reverie-a77ac003';
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', muxName,
      'stty -echo; printf "fixture pane ready\\n"; exec cat'));
    const open = async () => {
      const client = await mux.attachClient(mux.getSession(sessionId)!, 80, 24, false, { policy: 'full' });
      if (!client) throw new Error('Expected a registered terminal attachment');
      await expect.poll(() => {
        try { client.confirmClient(); return true; } catch { return false; }
      }, { timeout: 5000 }).toBe(true);
      return client;
    };
    const tag = { clientId: Buffer.from('composer', 'utf16le').toString('base64'), fingerprint: 'c'.repeat(64) };
    const legacyBuffer = 'reverie-aabbccddeeff';
    let client: Awaited<ReturnType<typeof open>> | undefined;
    const begin = (seq: number) => lane.muxInput({ begin: { handle: client!.handle, tag: { ...tag, seq }, expectEnter: true } });
    const reserve = async (seq: number) => {
      const response = await begin(seq) as { opened?: { ticket: string } };
      expect(response.opened?.ticket).toMatch(/^[a-f0-9]{32}$/);
      return response.opened!.ticket;
    };
    const key = (ticket: string, keys: unknown) => lane.muxInput({ key: { handle: client!.handle, ticket, keys } });
    const finish = (ticket: string, outcome: string) => lane.muxInput({ finish: { handle: client!.handle, ticket, outcome } });
    const buffers = () => tmux('list-buffers', '-F', '#{buffer_name}');
    const bindSession = () => {
      const session = new Session({ id: sessionId, workingDir: process.cwd(), mode: 'shell' });
      Object.assign(session, { _mux: mux, _muxSession: mux.getSession(sessionId), ptyProcess: client });
      return session;
    };
    try {
      mux.registerSession(row({ sessionId, muxName, pid, workingDir: process.cwd(), createdAt: 9, mode: 'shell', attached: true }));
      client = await open();
      await expect.poll(() => screen(muxName)).toContain('fixture pane ready');
      const first = await reserve(1);
      await expect(client.inputFence()).resolves.toBe(true);
      await expect(key(first, { stage: { text: 'original mux line', buffer: legacyBuffer } })).resolves.toEqual({ key: { effect: 'applied' } });
      expect(buffers()).toContain(`reverie-${first}`);
      expect(buffers()).not.toContain(legacyBuffer);
      await expect(key(first, { paste: { buffer: legacyBuffer } })).resolves.toEqual({ key: { effect: 'applied' } });
      await expect(key(first, 'enter')).resolves.toEqual({ key: { effect: 'applied' } });
      await expect(finish(first, 'written')).resolves.toEqual({ finished: { outcome: 'written' } });
      await expect.poll(() => screen(muxName)).toContain('original mux line');
      await expect(begin(1)).resolves.toBe('held');
      const retried = await lane.muxInput({ retry: { handle: client.handle, ticket: first } }) as { opened: { ticket: string } };
      const retryTicket = retried.opened.ticket;
      expect(retryTicket).not.toBe(first);
      await expect(key(retryTicket, { literal: { text: 'retry cannot type text' } })).rejects.toThrow();
      await expect(key(retryTicket, 'enter')).resolves.toEqual({ key: { effect: 'applied' } });
      await expect(finish(retryTicket, 'written')).resolves.toEqual({ finished: { outcome: 'written' } });
      const path = join(frontDataDir(process.env), 'terminal-input-receipts', `${sessionId}.json`);
      expect(JSON.parse(readFileSync(path, 'utf8')).recent).toHaveLength(1);
      await expect(client.writeConfirmed('raw write supersedes mux retry\n')).resolves.toBe(true);
      await expect(lane.muxInput({ retry: { handle: client.handle, ticket: retryTicket } })).resolves.toBe('refused');

      const interrupted = await reserve(2);
      await expect(key(interrupted, { stage: { text: 'interrupted paste', buffer: legacyBuffer } })).resolves.toEqual({ key: { effect: 'applied' } });
      await expect(bindSession().writeViaMux('direct write blocked by pending receipt\r')).resolves.toBe(false);
      await client.end();
      await waitForSavedRegistry();
      lane.close();
      await channel.finish(10_000);
      expect(buffers()).toContain(`reverie-${interrupted}`);
      await attach();
      client = await open();
      expect(buffers()).not.toContain(`reverie-${interrupted}`);
      const rawInput = { clientId: 'raw-after-mux-restart', seq: 1, fingerprint: 'd'.repeat(64) };
      await expect(client.writeConfirmed('raw input after mux recovery\n', rawInput)).resolves.toBe(true);
      await expect.poll(() => screen(muxName)).toContain('raw input after mux recovery');
      await expect(begin(2)).resolves.toBe('held');
      const session = bindSession();
      const inputs = new TerminalInputService();
      const intent = { input: 'next mux line\r', clientId: 'composer', seq: 3, useMux: true };
      const admission = inputs.begin(session, intent, () => true);
      if (admission.state !== 'admitted') throw new Error('Expected admitted tagged mux input');
      await expect(admission.operation.writeMux()).resolves.toBe(true);
      await expect.poll(() => screen(muxName)).toContain('next mux line');
      const ledger = () => JSON.parse(readFileSync(path, 'utf8'));
      const savedReceipt = ledger().recent.at(-1);
      expect(savedReceipt).toMatchObject({ tag: { client_id: 'composer', seq: 3 }, subject: expect.stringMatching(/^paired-mux-v1:/) });
      const watermarks = ledger().watermarks;
      await expect(session.writeViaMux('direct Office line\r')).resolves.toBe(true);
      const untagged = inputs.begin(session, { input: 'untagged route line\r', useMux: true }, () => true);
      if (untagged.state !== 'admitted') throw new Error('Expected admitted untagged mux input');
      await expect(untagged.operation.writeMux()).resolves.toBe(true);
      await expect.poll(() => screen(muxName)).toContain('untagged route line');
      expect(screen(muxName)).toContain('direct Office line');
      expect(ledger().watermarks).toEqual(watermarks);
      const internal = ledger().recent.slice(-2);
      for (const receipt of internal) expect(receipt.tag.client_id).toMatch(/^\0office:[a-f0-9]{32}$/);
      expect(internal[0].tag.client_id).not.toBe(internal[1].tag.client_id);
      expect(screen(muxName).match(/original mux line/g)).toHaveLength(1);
      expect(screen(muxName)).not.toContain('interrupted paste');
      expect(screen(muxName)).not.toContain('direct write blocked by pending receipt');
    } finally {
      await client?.end();
      expect(await mux.killSession(sessionId)).toBe(true);
    }
  }, 60_000);

  it('saves the bytes the console saved for the same rows and the same changes', async () => {
    const expectSaved = async (name: string) => {
      const expected = fixture(name);
      await waitForSavedRegistry();
      expect(readFileSync(file, 'utf8')).toBe(expected);
    };
    for (const session of mux.getSessions()) expect(await mux.killSession(session.sessionId)).toBe(true);
    await expectSaved('empty.json');
    const rows = created();
    for (const session of rows) mux.registerSession(session);
    await expectSaved('created.json');
    // The manager's own objects are the rows it was given.
    expect(mux.getSessions()).toEqual(rows);
    for (const [index, session] of rows.entries()) expect(mux.getSessions()[index]).toBe(session);

    const discovered = rows[2];
    const [, replaced, , again] = changed(rows);
    mux.registerSession(replaced);
    expect(await mux.killSession(discovered.sessionId)).toBe(true);
    mux.registerSession(again);
    await expectSaved('changed.json');
    expect(existsSync(`${file}.tmp`)).toBe(false);
  });

  it('retains the registration and leaves a pane outside the local naming scheme alone', async () => {
    const sessionId = 'exited01';
    const muxName = 'reverie-exited01';
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', muxName, 'cat').trim());
    const session = row({ sessionId, muxName, pid, createdAt: 9, workingDir: '/w', mode: 'shell', attached: false });
    mux.registerSession(session);
    expect(await mux.killSession(sessionId)).toBe(false);
    expect(mux.getSession(sessionId)).toBe(session);
    expect(manager().getSession(sessionId)).toStrictEqual(session);
    expect(pane(muxName)).toBe(pid);
    await waitForSavedRegistry();
    expect(JSON.parse(readFileSync(file, 'utf8'))).toContainEqual(session);
  });
});
