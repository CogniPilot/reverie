/** A fake terminal owner for the Docker viewer proof, answering from recorded raw process observations.
 *
 * The Rust terminal owner reads every piece of evidence itself and holds the proof
 * (`reverie_application::office_terminals::viewer`, `reverie_contracts::docker_viewer::Pane`). This helper stands in
 * for it: it answers the manager's `server` and `viewer` effects from a recorded model that tests mutate (`/proc`
 * facts of each process, the socket's stamp, the website clients tmux lists), and answers every other effect as the
 * fake owner of `fake-tmux-effects.ts` does. It never constructs or returns a
 * `DockerViewerPane`; the real handle asks this owner. The local client's own `/proc` and terminal checks still read
 * the recorded facts through `fs` spies. */
import path from 'node:path';
import fs from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import { DockerPlanLocalClient } from '../../src/docker-plan-local-client.js';
import type { IPty } from 'node-pty';
import { onTestFinished, vi } from 'vitest';
import { DockerViewerPane, type DockerViewerCommand } from '../../src/docker-viewer-pane.js';
import type { TerminalMultiplexer, MuxSession } from '../../src/mux-interface.js';
import type { Effect, ViewerQuestion, ViewerRegistration } from '../../src/rust-front/tmux-effects.js';
import { resolveTmuxSocketName } from '../../src/config/instance.js';
import { useTerminalOwner } from '../../src/rust-front/terminal-owner.js';
import { fakeTerminalOwner } from './fake-terminal-owner.js';
import { fakeTmuxEffects } from './fake-tmux-effects.js';
import type {
  DockerViewerExecutableObservation,
  DockerViewerFileStat,
  DockerViewerProcessObservation,
  DockerViewerSocketObservation,
} from './plan-office-viewer-repair.js';

type Mutable<T> = T extends Buffer
  ? Buffer
  : T extends readonly (infer U)[]
    ? Mutable<U>[]
    : T extends object
      ? { -readonly [K in keyof T]: Mutable<T[K]> }
      : T;
export type RecordedDockerViewerProcess = Mutable<DockerViewerProcessObservation>;
export type RecordedDockerViewerSocket = Mutable<DockerViewerSocketObservation>;
export interface RecordedDockerViewerClient {
  pid: number;
  parent: number;
  birth: string;
  tty: string;
  fd0: string;
  device: Mutable<DockerViewerFileStat>;
  alive: boolean;
  listed: boolean;
  // The server and socket the client is actually attached to. tmux lists it only on that server.
  connectedServerPid: number;
  connectedSocketPath: string;
  session: string;
}
/** One capture the console asked the owner for, as the `DockerViewerPane.capture` spy saw it. */
export interface RecordedDockerViewerIssue {
  mux: TerminalMultiplexer;
  row: MuxSession;
  registration: ViewerRegistration;
  command: DockerViewerCommand;
  /** The pane process the row named when it was captured. */
  pane: number;
  serverPid: number;
  socketPath: string;
}
/** The server every recorded Office socket answers with. */
export const RECORDED_DOCKER_VIEWER_SERVER = 500000;
export function recordedDockerViewerSocketPath(socket: string): string {
  return '/fixture/tmux-' + (process.getuid?.() ?? 0) + '/' + socket;
}
export function recordedDockerViewerStat(pid: number, parent: number, birth: string, state = 'S'): string {
  return `${pid} (name with ) parentheses) ${state} ${parent} ${Array(17).fill('0').join(' ')} ${birth} 0\n`;
}
function executable(name: string, ino: number): Mutable<DockerViewerExecutableObservation> {
  const actual = '/nix/store/' + 'a'.repeat(32) + '-synthetic-' + name + '/bin/' + name,
    parents: Array<{ path: string; uid: number; mode: number }> = [];
  for (let parent = path.dirname(actual); ; parent = path.dirname(parent)) {
    parents.push({ path: parent, uid: 0, mode: 0o040555 });
    if (parent === '/') break;
  }
  return {
    path: actual,
    parents,
    stat: {
      dev: '1',
      ino: String(ino),
      rdev: '0',
      uid: 0,
      gid: 0,
      mode: 0o100555,
      size: '4096',
      changed: '123456',
      modified: '123456',
    },
  };
}

/** The row fields a proof is bound to (`viewer.rs` `PLACEMENT`). */
function placement(row: MuxSession): unknown {
  return structuredClone({
    sessionId: row.sessionId,
    muxName: row.muxName,
    owner: row.owner,
    pid: row.pid,
    docker: row.docker,
    remote: row.remote,
    mode: row.mode,
    workingDir: row.workingDir,
    createdAt: row.createdAt,
  });
}

/** `parent` and `birth` of a `/proc/PID/stat` line, as `process.rs` `stat` reads it. */
function procStat(text: string, pid: number): { parent: number; birth: string } | undefined {
  const at = text.lastIndexOf(') ');
  if (at < 0 || text.length > 8192 || text.slice(0, text.indexOf(' (')) !== String(pid)) return undefined;
  const fields = text.slice(at + 2).split(/\s+/).filter(Boolean);
  const state = fields[0],
    parent = Number(fields[1]),
    birth = fields[19];
  if (!state || !/^[A-Za-z]$/.test(state) || 'ZXTtx'.includes(state)) return undefined;
  if (!Number.isSafeInteger(parent) || parent < 0 || !birth || !/^[1-9][0-9]*$/.test(birth)) return undefined;
  return { parent, birth };
}
function statusUid(text: string, uid: number): boolean {
  const rows = text.split('\n').filter((line) => line.startsWith('Uid:'));
  const columns = rows[0]?.slice(4).split(/[ \t]+/).filter(Boolean);
  return rows.length >= 1 && !!columns && columns.length === 4 && columns.every((value) => value === String(uid));
}
const sameFile = (seen: { exe: string; exeStat: unknown }, file: { path: string; stat: unknown }) =>
  seen.exe === file.path && isDeepStrictEqual(seen.exeStat, file.stat);

/** One qualified process read (`reverie_contracts::docker_viewer::Observation`). */
interface Observation {
  identity: string;
  birth: string;
  parent: number;
  pins: string;
  raw: RecordedDockerViewerProcess;
  argv: string[];
}
type ViewerKind = 'docker' | 'shell';
function kind(seen: Observation, argv: readonly string[], shell: string): ViewerKind | undefined {
  const raw = seen.raw,
    docker = raw.executables['/bin/docker'];
  if (sameFile(raw, docker) && seen.argv[0] === docker.argv0 && isDeepStrictEqual(seen.argv.slice(1), argv.slice(1)))
    return 'docker';
  // A packaging wrapper may establish the original birth; only the pinned leaf qualifies a ready viewer.
  if (docker.entry.path !== docker.path && sameFile(raw, docker.entry) && isDeepStrictEqual(seen.argv, [...argv]))
    return 'shell';
  if (sameFile(raw, raw.executables['/bin/bash']) && isDeepStrictEqual(seen.argv, ['/bin/bash', '-c', shell]))
    return 'shell';
  return undefined;
}
const isServer = (seen: Observation) => seen.parent > 0 && sameFile(seen.raw, seen.raw.executables['/bin/tmux']);

/** The proof the fake owner holds for one registration (`viewer.rs` `Proof`, `pane.rs` `Pane`). */
interface Proof {
  issue: RecordedDockerViewerIssue;
  socketName: string;
  placement: unknown;
  argv: string[];
  shell: string;
  server: string;
  serverBirth: string;
  process: string;
  pins: string;
  socketStamp: string;
  dockerObserved: boolean;
  invalid: boolean;
}

export function installRecordedDockerViewer() {
  const rows = new Map<number, RecordedDockerViewerProcess>(),
    commands = new Map<number, DockerViewerCommand>(),
    sockets = new Map<string, RecordedDockerViewerSocket>(),
    proofs = new Map<string, Proof>();
  const uid = process.getuid?.() ?? 0;
  let birth = 300;
  const observation = (
    pid: number,
    parent: number,
    command: DockerViewerCommand | undefined,
    server = false,
    shell = false
  ): RecordedDockerViewerProcess => {
    const entry = executable('docker', 11),
      leaf = executable('docker-leaf', 14),
      bash = executable('bash', 12),
      tmux = executable('tmux', 13);
    const executables = {
      '/bin/docker': { ...leaf, entry, argv0: leaf.path },
      '/bin/bash': { ...bash, entry: structuredClone(bash), argv0: '/bin/bash' },
      '/bin/tmux': { ...tmux, entry: structuredClone(tmux), argv0: '/bin/tmux' },
    };
    const manifestFile = executable('manifest', 15);
    manifestFile.stat.mode = 0o100444;
    const manifest = {
      ...manifestFile,
      text: JSON.stringify({
        version: 1,
        purpose: 'reverie-docker-viewer-executables-v1',
        executables: Object.fromEntries(
          Object.entries(executables).map(([name, value]) => [
            name,
            { entry: value.entry.path, executable: value.path, argv0: value.argv0 },
          ])
        ),
      }),
    };
    const selected = executables[server ? '/bin/tmux' : shell ? '/bin/bash' : '/bin/docker'];
    const stat = recordedDockerViewerStat(pid, parent, String(++birth)),
      status = `Name:\tfixture\nUid:\t${uid}\t${uid}\t${uid}\t${uid}\n`;
    return {
      procfs: 0x9fa0,
      directoryUid: uid,
      namespace: 'pid:[123]',
      selfNamespace: 'pid:[123]',
      selfStat: recordedDockerViewerStat(process.pid, 1, '111'),
      stat,
      statAfter: stat,
      status,
      statusAfter: status,
      namespaceAfter: 'pid:[123]',
      exe: selected.path,
      exeStat: structuredClone(selected.stat),
      executables,
      manifest,
      cmdline: Buffer.from(
        (server
          ? ['tmux: server']
          : shell
            ? ['/bin/bash', '-c', command!.shellCommand]
            : [executables['/bin/docker'].argv0, ...command!.argv.slice(1)]
        ).join('\0') + '\0'
      ),
    };
  };

  // --- The owner's reads of the recorded machine (`viewer.rs` `Evidence`). ---
  /** One qualified read of `pid`, or undefined when it is absent or not of this account and namespace. */
  const read = (pid: number): Observation | undefined => {
    const raw = rows.get(pid);
    if (!raw) return undefined;
    if (
      raw.procfs !== 0x9fa0 ||
      raw.directoryUid !== uid ||
      !/^pid:\[[1-9][0-9]*\]$/.test(raw.namespace) ||
      raw.namespace !== raw.selfNamespace ||
      raw.namespace !== raw.namespaceAfter ||
      !statusUid(raw.status, uid) ||
      !statusUid(raw.statusAfter, uid)
    )
      return undefined;
    const before = procStat(raw.stat, pid),
      after = procStat(raw.statAfter, pid),
      self = procStat(raw.selfStat, process.pid);
    if (!before || !after || !self || !isDeepStrictEqual(before, after)) return undefined;
    const bytes = Buffer.from(raw.cmdline);
    if (bytes.length === 0 || bytes.at(-1) !== 0) return undefined;
    return {
      identity: JSON.stringify([before.parent, before.birth, self.birth, raw.namespace]),
      birth: before.birth,
      parent: before.parent,
      pins: JSON.stringify([raw.manifest, raw.executables]),
      raw,
      argv: bytes.subarray(0, -1).toString('utf8').split('\0'),
    };
  };
  /** The server the Office socket `name` answers with now. */
  const serverOf = (name: string) => ({
    pid: RECORDED_DOCKER_VIEWER_SERVER,
    path: recordedDockerViewerSocketPath(name),
  });
  /** The stamp of the socket at `socketPath` named `name`, with the process that accepts on it. */
  const socketStamp = (socketPath: string, name: string): { stamp: string; peer: number } | undefined => {
    const selected = sockets.get(socketPath),
      server = serverOf(name);
    if (!selected || path.basename(socketPath) !== name || server.path !== socketPath) return undefined;
    const s = selected.stat;
    if ((s.mode & 0o170000) !== 0o140000 || s.uid !== uid) return undefined;
    return { stamp: [s.dev, s.ino, s.rdev, s.uid, s.gid, s.mode & ~0o111].join(':'), peer: server.pid };
  };
  /** The clients the server of socket `name` lists now: those attached to it. */
  const census = (name: string) => {
    const server = serverOf(name);
    return clients
      .filter(
        (value) =>
          value.alive &&
          value.listed &&
          value.connectedServerPid === server.pid &&
          value.connectedSocketPath === server.path
      )
      .map((value) => ({
        pid: value.pid,
        tty: value.tty,
        name: value.tty,
        session: value.session,
        server: value.connectedServerPid,
        socket: value.connectedSocketPath,
        // The recorded session shows one window with one pane: the one last launched there.
        pane: [...issued].reverse().find((row) => row.row.muxName === value.session)?.pane ?? 0,
        windows: 1,
        panes: 1,
      }));
  };
  type Listed = ReturnType<typeof census>[number];
  const only = (listed: Listed[], pid: number, tty: string) => {
    const matches = listed.filter((value) => value.pid === pid || value.tty === tty || value.name === tty);
    const [client] = matches;
    return matches.length === 1 && client!.pid === pid && client!.tty === tty && client!.name === tty
      ? client
      : undefined;
  };

  // --- The proof (`pane.rs`). ---
  /** The capture of exactly `registration` while its row is the one registered. */
  const issueOf = (registration: ViewerRegistration) =>
    [...issued]
      .reverse()
      .find((value) => isDeepStrictEqual(value.registration, registration) &&
        value.mux.getSession(value.row.sessionId) === value.row);
  const scope = (proof: Proof) => {
    const { mux, row } = proof.issue;
    return (
      mux.getSession(row.sessionId) === row &&
      mux.muxSocket === proof.socketName &&
      isDeepStrictEqual(placement(row), proof.placement)
    );
  };
  const proofSocket = (proof: Proof) => {
    const found = socketStamp(proof.issue.socketPath, proof.socketName);
    return found && found.peer === proof.issue.serverPid ? found.stamp : undefined;
  };
  const capture = (registration: ViewerRegistration, launched: unknown): boolean => {
    const issue = issueOf(registration);
    if (!issue || typeof launched !== 'object' || launched === null) return false;
    const { argv, shell } = launched as { argv?: unknown; shell?: unknown };
    if (!Array.isArray(argv) || !argv.every((value) => typeof value === 'string') || typeof shell !== 'string')
      return false;
    const socketName = issue.mux.muxSocket,
      server = serverOf(socketName);
    if (server.pid !== issue.serverPid || server.path !== issue.socketPath) return false;
    if (issue.pane < 2 || issue.pane === issue.serverPid || !/^reverie-[A-Za-z0-9_-]{1,100}$/.test(issue.row.muxName))
      return false;
    const stamp = socketStamp(issue.socketPath, socketName);
    if (!stamp || stamp.peer !== issue.serverPid) return false;
    const a = read(issue.pane),
      s = read(issue.serverPid),
      b = read(issue.pane),
      t = read(issue.serverPid);
    if (!a || !s || !b || !t || !isServer(s) || !isServer(t)) return false;
    const first = kind(a, argv as string[], shell),
      last = kind(b, argv as string[], shell);
    const self = (seen: Observation) => JSON.parse(seen.identity) as [number, string, string, string];
    const stable =
      first !== undefined &&
      last !== undefined &&
      a.parent === issue.serverPid &&
      b.parent === issue.serverPid &&
      a.identity === b.identity &&
      s.identity === t.identity &&
      self(a)[2] === self(s)[2] &&
      self(a)[3] === self(s)[3] &&
      [a, s, t].every((seen) => seen.pins === b.pins) &&
      !(first === 'docker' && last !== 'docker');
    const proof: Proof = {
      issue,
      socketName,
      placement: placement(issue.row),
      argv: argv as string[],
      shell,
      server: t.identity,
      serverBirth: t.birth,
      process: b.identity,
      pins: b.pins,
      socketStamp: stamp.stamp,
      dockerObserved: last === 'docker',
      invalid: false,
    };
    if (!stable || !scope(proof) || proofSocket(proof) !== stamp.stamp) return false;
    proofs.set(registration.sessionId, proof);
    return true;
  };
  /** The proof of exactly `registration`; a proof of an earlier registration is dropped. */
  const proofOf = (registration: ViewerRegistration) => {
    const proof = proofs.get(registration.sessionId);
    if (proof && isDeepStrictEqual(proof.issue.registration, registration)) return proof;
    proofs.delete(registration.sessionId);
    return undefined;
  };
  /** One foreign or unreadable observation retires the proof for good. */
  const retained = <T>(proof: Proof, check: () => T | undefined): T | undefined => {
    if (proof.invalid) return undefined;
    const seen = check();
    proof.invalid = seen === undefined;
    return seen;
  };
  const serverCurrent = (proof: Proof): true | undefined => {
    if (!scope(proof) || proofSocket(proof) !== proof.socketStamp) return undefined;
    const same = (seen: Observation | undefined) =>
      !!seen && isServer(seen) && seen.identity === proof.server && seen.pins === proof.pins;
    return same(read(proof.issue.serverPid)) &&
      same(read(proof.issue.serverPid)) &&
      scope(proof) &&
      proofSocket(proof) === proof.socketStamp
      ? true
      : undefined;
  };
  const issuedNow = (proof: Proof) => retained(proof, () => serverCurrent(proof)) === true;
  const viewerCurrent = (proof: Proof): boolean | undefined => {
    if (!scope(proof)) return undefined;
    const a = read(proof.issue.pane),
      b = read(proof.issue.pane);
    const same = (seen: Observation | undefined): seen is Observation =>
      !!seen && seen.identity === proof.process && seen.pins === proof.pins;
    if (!same(a) || !same(b)) return undefined;
    const first = kind(a, proof.argv, proof.shell),
      last = kind(b, proof.argv, proof.shell);
    // The original shell caught in its exec of Docker reads as neither: not ready, and kept until Docker has run.
    if (first === undefined || last === undefined) return !proof.dockerObserved && scope(proof) ? false : undefined;
    const ready = first === 'docker' && last === 'docker';
    if ((proof.dockerObserved || first === 'docker') && !ready) return undefined;
    proof.dockerObserved ||= first === 'docker' || last === 'docker';
    return scope(proof) ? ready : undefined;
  };
  /** The server and socket the console's client is attached to, when the census shows it alone on the pane. */
  const clientServer = (proof: Proof, pid: number, tty: string) => {
    const client = only(census(proof.socketName), pid, tty);
    if (
      !client ||
      client.session !== proof.issue.row.muxName ||
      client.windows !== 1 ||
      client.panes !== 1 ||
      client.pane !== proof.issue.pane ||
      client.socket !== proof.issue.socketPath
    )
      return undefined;
    const server = read(client.server),
      socket = socketStamp(client.socket, proof.socketName);
    if (!server || !socket || socket.peer !== client.server) return undefined;
    return { server: client.server, birth: server.birth, socketPath: client.socket, socketStamp: socket.stamp };
  };
  const ask = (question: ViewerQuestion): boolean => {
    if ('detach' in question) return false; // Nothing here detaches a client; a test that needs it says so.
    if ('gone' in question) {
      const { registration, pid, tty } = question.gone;
      const issue = issueOf(registration);
      return (
        !!issue && !census(issue.mux.muxSocket).some((value) => value.pid === pid || value.tty === tty || value.name === tty)
      );
    }
    const registration =
      'issued' in question
        ? question.issued.registration
        : 'server' in question
          ? question.server.registration
          : 'attachable' in question
            ? question.attachable.registration
            : question.client.registration;
    const proof = proofOf(registration);
    if (!proof) return false;
    if ('issued' in question) return issuedNow(proof);
    if ('server' in question) return serverCurrent(proof) === true;
    if ('attachable' in question) {
      if (!issuedNow(proof)) return false;
      const ready = retained(proof, () => viewerCurrent(proof));
      return ready !== undefined && issuedNow(proof) && ready;
    }
    const { pid, tty } = question.client;
    for (let census = 0; census < 2; census++) {
      const scope = clientServer(proof, pid, tty);
      if (!issuedNow(proof)) return false;
      const paired =
        !!scope &&
        scope.server === proof.issue.serverPid &&
        scope.birth === proof.serverBirth &&
        scope.socketPath === proof.issue.socketPath &&
        scope.socketStamp === proof.socketStamp;
      if (!paired || !issuedNow(proof)) return false;
    }
    return true;
  };
  const answer = (socket: string, effect: Effect): unknown => {
    if (effect === 'server') {
      const server = serverOf(socket);
      return { text: { part: server.pid + '|' + server.path, rest: null } };
    }
    if (typeof effect !== 'object' || !('viewer' in effect)) return undefined;
    const question = effect.viewer;
    if (!('capture' in question)) return { done: ask(question) };
    const { registration, command } = question.capture;
    if (typeof command !== 'string') return { done: false };
    let launched: unknown;
    try {
      launched = JSON.parse(command);
    } catch {
      return { done: false };
    }
    return { done: capture(registration, launched) };
  };
  // Every manager built from here on asks this owner, which answers the viewer proof from the record and every
  // other effect as the fake owner does.
  const restore = useTerminalOwner(() =>
    fakeTerminalOwner({ effects: fakeTmuxEffects((effect) => answer(resolveTmuxSocketName(), effect)).transport })
  );
  onTestFinished(restore);

  const socket = (name: string) => {
    const selected = sockets.get(name);
    if (!selected) throw Error('Recorded socket is absent');
    return selected;
  };
  const seed = (
    row: MuxSession,
    command: DockerViewerCommand,
    serverPid: number,
    shell = false,
    socketPath = recordedDockerViewerSocketPath('synthetic-office')
  ) => {
    commands.set(row.pid, command);
    const pane = observation(row.pid, serverPid, command, false, shell);
    const server = rows.get(serverPid) ?? observation(serverPid, 1, undefined, true);
    rows.set(row.pid, pane);
    rows.set(serverPid, server);
    if (!sockets.has(socketPath)) {
      const parents: RecordedDockerViewerSocket['parents'] = [];
      for (let parent = path.dirname(socketPath); ; parent = path.dirname(parent)) {
        parents.push({ path: parent, uid: parent === '/' ? 0 : uid, mode: 0o040700 });
        if (parent === '/') break;
      }
      sockets.set(socketPath, {
        path: socketPath,
        parents,
        stat: {
          dev: '2',
          ino: '51',
          rdev: '0',
          uid,
          gid: process.getgid?.() ?? uid,
          mode: 0o140600,
          size: '0',
          changed: '123456',
          modified: '123456',
        },
      });
    }
    return { pane, server, socket: socket(socketPath) };
  };
  const issued: RecordedDockerViewerIssue[] = [];
  /** Seed the pane the console has just launched, running Docker under the Office server, and remember what it
   * asked the owner to capture. */
  const recordCapture = () => {
    const actual = DockerViewerPane.capture;
    return vi
      .spyOn(DockerViewerPane, 'capture')
      .mockImplementation(async (effects, mux, row, registration, command) => {
        const server = serverOf(mux.muxSocket);
        seed(row, command, server.pid, false, server.path);
        issued.push({ mux, row, registration, command, pane: row.pid, serverPid: server.pid, socketPath: server.path });
        return actual(effects, mux, row, registration, command);
      });
  };
  const data = (pid: number) => {
    const result = rows.get(pid);
    if (!result) throw Error('Recorded process is absent');
    return result;
  };
  const execDocker = (pid: number) => {
    const current = data(pid),
      command = commands.get(pid);
    if (!command) throw Error('Recorded command is absent');
    current.exe = current.executables['/bin/docker'].path;
    current.exeStat = structuredClone(current.executables['/bin/docker'].stat);
    current.cmdline = Buffer.from(
      [current.executables['/bin/docker'].argv0, ...command.argv.slice(1)].join('\0') + '\0'
    );
  };
  const clients: RecordedDockerViewerClient[] = [];
  const client = (pid: number) => {
    const selected = clients.find((value) => value.pid === pid);
    if (!selected) throw Error('Recorded website client is absent');
    return selected;
  };
  /** The console's own checks of its PTY child and the server it captured read the recorded facts. */
  const recordLocalClients = (beforeCapture?: (client: RecordedDockerViewerClient) => void) => {
    const original = {
      readFile: fs.readFileSync,
      statfs: fs.statfsSync,
      open: fs.openSync,
      close: fs.closeSync,
      fstat: fs.fstatSync,
      stat: fs.statSync,
      lstat: fs.lstatSync,
      readlink: fs.readlinkSync,
    };
    const descriptors = new Map<number, RecordedDockerViewerClient>();
    let nextFd = 1073741824;
    const big = (value: DockerViewerFileStat): fs.BigIntStats =>
      ({
        dev: BigInt(value.dev),
        ino: BigInt(value.ino),
        rdev: BigInt(value.rdev),
        uid: BigInt(value.uid),
        gid: BigInt(value.gid),
        mode: BigInt(value.mode),
        size: BigInt(value.size),
        ctimeNs: BigInt(value.changed),
        mtimeNs: BigInt(value.modified),
        isCharacterDevice: () => (value.mode & 0o170000) === 0o020000,
        isSocket: () => (value.mode & 0o170000) === 0o140000,
      }) as fs.BigIntStats;
    const missing = (): never => {
      throw Object.assign(Error('Recorded process absent'), { code: 'ENOENT' });
    };
    vi.spyOn(fs, 'readFileSync').mockImplementation(((...args: Parameters<typeof fs.readFileSync>) => {
      const name = String(args[0]);
      if (name === '/proc/self/stat') return recordedDockerViewerStat(process.pid, 1, '111');
      const match = /^\/proc\/([0-9]+)\/stat$/.exec(name);
      if (match) {
        const selected = clients.find((value) => value.pid === Number(match[1]));
        if (selected)
          return selected.alive ? recordedDockerViewerStat(selected.pid, selected.parent, selected.birth) : missing();
        const row = rows.get(Number(match[1]));
        if (row) return row.stat;
      }
      return Reflect.apply(original.readFile, fs, args);
    }) as typeof fs.readFileSync);
    vi.spyOn(fs, 'statfsSync').mockImplementation(((...args: Parameters<typeof fs.statfsSync>) =>
      String(args[0]) === '/proc'
        ? { type: 0x9fa0 }
        : Reflect.apply(original.statfs, fs, args)) as typeof fs.statfsSync);
    vi.spyOn(fs, 'openSync').mockImplementation((...args) => {
      const selected = clients.find((value) => value.tty === String(args[0]));
      if (!selected) return Reflect.apply(original.open, fs, args);
      const required =
        fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK | fs.constants.O_NOCTTY;
      if (args[1] !== required) throw Error('Unexpected website TTY flags');
      const fd = ++nextFd;
      descriptors.set(fd, selected);
      return fd;
    });
    vi.spyOn(fs, 'closeSync').mockImplementation((fd) => {
      if (descriptors.has(fd)) {
        descriptors.delete(fd);
        return;
      }
      if (fd > 1073741824) throw Error('Recorded website TTY descriptor is already closed');
      return original.close(fd);
    });
    vi.spyOn(fs, 'fstatSync').mockImplementation(((...args: Parameters<typeof fs.fstatSync>) => {
      const selected = descriptors.get(args[0]);
      return selected ? big(selected.device) : Reflect.apply(original.fstat, fs, args);
    }) as typeof fs.fstatSync);
    vi.spyOn(fs, 'lstatSync').mockImplementation(((...args: Parameters<typeof fs.lstatSync>) => {
      const selected = sockets.get(String(args[0]));
      return selected ? big(selected.stat) : Reflect.apply(original.lstat, fs, args);
    }) as typeof fs.lstatSync);
    vi.spyOn(fs, 'statSync').mockImplementation(((...args: Parameters<typeof fs.statSync>) => {
      const match = /^\/proc\/([0-9]+)\/fd\/0$/.exec(String(args[0]));
      const selected = match && clients.find((value) => value.pid === Number(match[1]));
      return selected ? (selected.alive ? big(selected.device) : missing()) : Reflect.apply(original.stat, fs, args);
    }) as typeof fs.statSync);
    vi.spyOn(fs, 'readlinkSync').mockImplementation(((...args: Parameters<typeof fs.readlinkSync>) => {
      const match = /^\/proc\/([0-9]+)\/fd\/0$/.exec(String(args[0]));
      const selected = match && clients.find((value) => value.pid === Number(match[1]));
      return selected ? (selected.alive ? selected.fd0 : missing()) : Reflect.apply(original.readlink, fs, args);
    }) as typeof fs.readlinkSync);
    const capture = DockerPlanLocalClient.capture;
    return vi.spyOn(DockerPlanLocalClient, 'capture').mockImplementation((pty: IPty, mux, row) => {
      const own = [...issued].reverse().find((value) => value.mux === mux && value.row === row);
      const tty: unknown = Reflect.get(pty, 'ptsName');
      if (!own || typeof tty !== 'string') throw Error('Recorded client requires actual issued outer placement');
      const selected: RecordedDockerViewerClient = {
        pid: pty.pid,
        parent: process.pid,
        birth: String(1000000 + clients.length),
        tty,
        fd0: tty,
        alive: true,
        listed: true,
        connectedServerPid: own.serverPid,
        connectedSocketPath: own.socketPath,
        session: row.muxName,
        device: {
          dev: '3',
          ino: String(100 + clients.length),
          rdev: String(1000 + clients.length),
          uid,
          gid: process.getgid?.() ?? uid,
          mode: 0o020620,
          size: '0',
          changed: '123456',
          modified: '123456',
        },
      };
      if (clients.some((value) => value.pid === selected.pid || value.tty === selected.tty))
        throw Error('Recorded website clients require distinct PID and TTY identities');
      clients.push(selected);
      beforeCapture?.(selected);
      const result = capture(pty, mux, row);
      pty.onExit(() => {
        selected.alive = false;
        selected.listed = false;
      });
      return result;
    });
  };
  return {
    restore,
    recordLocalClients,
    clients,
    client,
    socket,
    seed,
    recordCapture,
    issued,
    data,
    execDocker,
    remove: (pid: number) => rows.delete(pid),
  };
}
