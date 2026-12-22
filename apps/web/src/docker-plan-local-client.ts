/** Linux website-owned tmux attach client only. Never a pane/worker stop. The terminal owner reads the tmux server,
 * the client census and carries out the detach; this module checks the console's own PTY child. */
import fs from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import type { IPty } from 'node-pty';
import type { TerminalMultiplexer, MuxSession } from './mux-interface.js';
import { FrontAttachment } from './rust-front/terminal-attachments.js';
function refuse(): never {
  throw Error('The original local tmux client is unconfirmed');
}
function positive(value: string): number {
  if (!/^[1-9][0-9]*$/.test(value)) return refuse();
  const n = Number(value);
  if (!Number.isSafeInteger(n)) return refuse();
  return n;
}
function proc(pid: number): Readonly<{ parent: number; birth: string }> | undefined {
  if (!Number.isSafeInteger(pid) || pid <= 1) return refuse();
  let text: string;
  try {
    text = fs.readFileSync('/proc/' + pid + '/stat', 'utf8');
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return;
    return refuse();
  }
  const at = text.lastIndexOf(')');
  if (at < 0 || text.slice(0, text.indexOf(' ')) !== String(pid)) return refuse();
  const fields = text
      .slice(at + 2)
      .trim()
      .split(/\s+/),
    birth = fields[19];
  if (!birth || !/^(?:0|[1-9][0-9]{0,19})$/.test(birth) || BigInt(birth) > 18446744073709551615n) return refuse();
  return Object.freeze({ parent: positive(fields[1] ?? ''), birth });
}
function stamp(value: fs.BigIntStats): string {
  return [value.dev, value.ino, value.rdev, value.uid, value.mode].join(':');
}
function socketStamp(value: fs.BigIntStats): string {
  const execute = value.mode & 0o111n,
    attachedExecute = (value.mode & 0o444n) >> 2n;
  // tmux advertises attachment by setting execute bits for readable classes.
  // Only that complete signal is mutable; identity and all other mode bits stay exact.
  if (!value.isSocket() || (execute !== 0n && execute !== attachedExecute)) return refuse();
  return [value.dev, value.ino, value.rdev, value.uid, value.gid, value.mode & ~0o111n].join(':');
}
function stable(record: MuxSession): unknown {
  return {
    sessionId: record.sessionId,
    muxName: record.muxName,
    owner: record.owner,
    docker: record.docker,
    remote: record.remote,
    mode: record.mode,
    workingDir: record.workingDir,
    createdAt: record.createdAt,
  };
}
/** The console's own client of a Docker viewer pane, as the terminal owner checks it. Correlation DATA only. */
export interface DockerLocalClient {
  readonly pid: number;
  readonly tty: string;
}
/** Capture is minted by an actual own PTY child; it supplies no native grant.
 * Session must separately re-require its genuine stopped-source/target proof. */
export class DockerPlanLocalClient {
  readonly #pty: IPty;
  readonly #mux: TerminalMultiplexer;
  readonly #record: MuxSession;
  readonly #stable: unknown;
  readonly #pid: number;
  readonly #birth: string;
  readonly #tty: string;
  readonly #ttyStamp: string;
  readonly #server: number;
  readonly #serverBirth: string;
  readonly #socketPath: string;
  readonly #socketStamp: string;
  readonly #socket: string;
  #fd: number | undefined;
  #exited = false;
  #closeFailed = false;
  private constructor(
    pty: IPty,
    mux: TerminalMultiplexer,
    record: MuxSession,
    pid: number,
    birth: string,
    tty: string,
    fd: number,
    server: number,
    serverBirth: string,
    socketPath: string
  ) {
    this.#pty = pty;
    this.#mux = mux;
    this.#record = record;
    this.#stable = structuredClone(stable(record));
    this.#pid = pid;
    this.#birth = birth;
    this.#tty = tty;
    this.#fd = fd;
    this.#ttyStamp = stamp(fs.fstatSync(fd, { bigint: true }));
    this.#server = server;
    this.#serverBirth = serverBirth;
    this.#socketPath = socketPath;
    this.#socketStamp = socketStamp(fs.lstatSync(socketPath, { bigint: true }));
    this.#socket = mux.muxSocket;
    pty.onExit(() => {
      this.#exited = true;
      const owned = this.#fd;
      this.#fd = undefined;
      if (owned !== undefined)
        try {
          fs.closeSync(owned);
        } catch {
          this.#closeFailed = true;
        }
    });
    Object.freeze(this);
  }
  static capture(pty: IPty, mux: TerminalMultiplexer, record: MuxSession): DockerPlanLocalClient {
    if (
      process.platform !== 'linux' ||
      fs.statfsSync('/proc').type !== 0x9fa0 ||
      mux.getAttachCommand() !== 'tmux' ||
      !/^[A-Za-z0-9_.-]{1,100}$/.test(mux.muxSocket) ||
      !/^reverie-[A-Za-z0-9_-]+$/.test(record.muxName) ||
      !record.docker?.continuation ||
      record.remote ||
      record.discovered
    )
      return refuse();
    const self = fs.readFileSync('/proc/self/stat', 'utf8');
    if (Number(self.match(/^(\d+) \(/)?.[1]) !== process.pid) return refuse();
    if (mux.getSession(record.sessionId) !== record) return refuse();
    if (
      !isDeepStrictEqual(mux.getAttachArgs(record.muxName), [
        '-L',
        mux.muxSocket,
        'attach-session',
        '-t',
        record.muxName,
      ])
    )
      return refuse();
    const pid = pty.pid,
      seen = proc(pid);
    if (!seen || seen.parent !== process.pid) return refuse();
    // node-pty's UnixTerminal exposes this readonly native slave name, although
    // its platform-neutral IPty declaration does not expose the Unix accessor.
    const tty: unknown = Reflect.get(pty, 'ptsName');
    if (typeof tty !== 'string' || !/^\/dev\/pts\/(?:0|[1-9][0-9]*)$/.test(tty)) return refuse();
    let fd: number | undefined;
    try {
      fd = fs.openSync(
        tty,
        fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK | fs.constants.O_NOCTTY
      );
      const device = fs.fstatSync(fd, { bigint: true });
      if (!device.isCharacterDevice() || device.uid !== BigInt(process.getuid?.() ?? -1)) return refuse();
      const fields = (mux.viewerServer?.() ?? '').split('|');
      if (fields.length !== 2 || !fields[1]?.startsWith('/') || /[\0\r\n]/.test(fields[1]) || fields[1].length > 4096)
        return refuse();
      const server = positive(fields[0]!),
        serverProc = proc(server),
        socket = fs.lstatSync(fields[1]!, { bigint: true });
      if (
        !serverProc ||
        !socket.isSocket() ||
        socket.uid !== BigInt(process.getuid?.() ?? -1) ||
        !isDeepStrictEqual(proc(pid), seen)
      )
        return refuse();
      const result = new DockerPlanLocalClient(
        pty,
        mux,
        record,
        pid,
        seen.birth,
        tty,
        fd,
        server,
        serverProc.birth,
        fields[1]!
      );
      fd = undefined;
      return result;
    } finally {
      if (fd !== undefined) fs.closeSync(fd);
    }
  }
  #currency(
    pty: IPty | null,
    mux: TerminalMultiplexer | undefined,
    record: MuxSession | null,
    current: () => void
  ): void {
    current();
    if (
      (pty !== this.#pty && !(pty === null && this.#exited)) ||
      mux !== this.#mux ||
      record !== this.#record ||
      mux.getSession(this.#record.sessionId) !== this.#record ||
      mux.muxSocket !== this.#socket ||
      !isDeepStrictEqual(stable(record), this.#stable) ||
      this.#closeFailed
    )
      return refuse();
    const server = proc(this.#server);
    if (
      !server ||
      server.birth !== this.#serverBirth ||
      socketStamp(fs.lstatSync(this.#socketPath, { bigint: true })) !== this.#socketStamp
    )
      return refuse();
    current();
  }
  #live(): void {
    const seen = proc(this.#pid);
    if (
      !seen ||
      seen.parent !== process.pid ||
      seen.birth !== this.#birth ||
      this.#fd === undefined ||
      stamp(fs.fstatSync(this.#fd, { bigint: true })) !== this.#ttyStamp
    )
      return refuse();
    if (
      fs.readlinkSync('/proc/' + this.#pid + '/fd/0') !== this.#tty ||
      stamp(fs.statSync('/proc/' + this.#pid + '/fd/0', { bigint: true })) !== this.#ttyStamp
    )
      return refuse();
  }
  /** Read-only membership of this exact owned website client. The callback asks the terminal owner, which reads
   * the client census itself and narrows it against its original outer-server proof. */
  requireAttached(pty: IPty | null, mux: TerminalMultiplexer | undefined, record: MuxSession | null,
    current: () => void, pair: (client: DockerLocalClient) => void): void {
    const check = () => this.#currency(pty, mux, record, current);
    check();
    if (this.#exited || pty !== this.#pty) return refuse();
    this.#live();
    pair(Object.freeze({ pid: this.#pid, tty: this.#tty }));
    check();
    this.#live();
    check();
  }
  async detach(
    pty: IPty | null,
    mux: TerminalMultiplexer | undefined,
    record: MuxSession | null,
    current: () => void
  ): Promise<void> {
    const check = () => this.#currency(pty, mux, record, current);
    const client = Object.freeze({ pid: this.#pid, tty: this.#tty });
    check();
    if (!this.#exited) {
      this.#live();
      // The owner detaches this terminal's only client, listed on the server that answers now. Default detach never
      // sends a signal (-P) or selects other clients.
      check();
      if (!(await this.#mux.detachViewerClient?.(this.#record, client))) return refuse();
      check();
    }
    const deadline = performance.now() + 2000;
    while (!this.#exited) {
      check();
      if (performance.now() >= deadline) return refuse();
      await delay(10);
    }
    check();
    if (proc(this.#pid) !== undefined) return refuse();
    if (!(await this.#mux.viewerClientGone?.(this.#record, client))) return refuse();
    check();
  }
}
Object.freeze(DockerPlanLocalClient.prototype);

/** The front proves the original PTY child before the server checks its client census. */
export class FrontDockerPlanLocalClient {
  readonly #placement: unknown;

  constructor(
    private readonly attachment: FrontAttachment,
    private readonly originalMux: TerminalMultiplexer,
    private readonly originalRow: MuxSession,
  ) {
    this.#placement = structuredClone(stable(originalRow));
  }

  private requirePlacement(mux: TerminalMultiplexer, row: MuxSession, current: () => void): void {
    current();
    if (mux !== this.originalMux || row !== this.originalRow ||
      mux.getSession(row.sessionId) !== row || !isDeepStrictEqual(stable(row), this.#placement))
      refuse();
  }

  requireAttached(pty: FrontAttachment | IPty | null, mux: TerminalMultiplexer, row: MuxSession,
    current: () => void, pair: (client: DockerLocalClient) => void): void {
    this.requirePlacement(mux, row, current);
    if (pty !== this.attachment) return refuse();
    this.attachment.confirmClient();
    pair(this.identity());
    this.attachment.confirmClient();
    this.requirePlacement(mux, row, current);
  }

  async detach(
    pty: FrontAttachment | IPty | null,
    mux: TerminalMultiplexer,
    row: MuxSession,
    current: () => void,
  ): Promise<void> {
    this.requirePlacement(mux, row, current);
    const client = this.identity();
    if (!this.attachment.exitConfirmed) {
      if (pty !== this.attachment) return refuse();
      this.attachment.confirmClient();
      if (!(await mux.detachViewerClient?.(row, client))) return refuse();
    }
    const deadline = performance.now() + 2000;
    while (!this.attachment.exitConfirmed) {
      this.requirePlacement(mux, row, current);
      if (performance.now() >= deadline) return refuse();
      await delay(10);
    }
    this.requirePlacement(mux, row, current);
    if (!(await mux.viewerClientGone?.(row, client))) return refuse();
    this.requirePlacement(mux, row, current);
  }

  private identity(): DockerLocalClient {
    return Object.freeze({ pid: this.attachment.pid, tty: this.attachment.tty });
  }
}
Object.freeze(FrontDockerPlanLocalClient.prototype);
