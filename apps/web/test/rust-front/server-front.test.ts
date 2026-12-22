/**
 * The real WebServer behind a fake Rust front: start() binds through the front and takes its port from
 * `bound`, serves the front's connections with every hook in place, fails as listen() would on
 * `bind_failed`, binds the docker bridge through the front, and unbinds on stop(). The suite's setup gives
 * it a temporary HOME.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { existsSync, mkdirSync, mkdtempSync, utimesSync, writeFileSync } from 'node:fs';
import { Server as HttpsServer } from 'node:https';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { FastifyInstance } from 'fastify';
import { WebServer, frontFromEnvironment } from '../../src/web/server.js';
import { FrontChannel } from '../../src/rust-front/front.js';
import { dataPath } from '../../src/config/instance.js';
import { FakeFront } from './fake-front.js';
import {
  execFront,
  frontBinary,
  frontEnvironment,
  frontLaunch,
  frontWorkspace,
  restoreNodeOptions,
} from '../../src/rust-front/launch.js';

type Internal = { app: FastifyInstance; _startDockerBridgeHooksListener(): Promise<void> };
type Fronted = { server: WebServer; fake: FakeFront; front: FrontChannel };
const running: WebServer[] = [];
const env = { ...process.env };

afterEach(async () => {
  for (const server of running.splice(0)) await server.stop().catch(() => undefined);
  for (const key of ['REVERIE_DOCKER_BRIDGE_HOOKS', 'REVERIE_DOCKER_BRIDGE_HOST', 'REVERIE_API_URL'])
    if (env[key] === undefined) delete process.env[key];
    else process.env[key] = env[key];
});

/** A test-mode WebServer and the fake front it will start behind; `bound` answers main's bind with `port`. */
function fronted(https = false): Fronted {
  const fake = new FakeFront();
  const front = new FrontChannel(fake.channel);
  const server = new WebServer(0, https, true);
  running.push(server);
  return { server, fake, front };
}

async function start({ fake, server, front }: Fronted, port = 41235): Promise<void> {
  const started = server.start(front);
  await fake.next('bind_request');
  fake.send(0n, { kind: 'bound', listener: 'main', port });
  await started;
}

describe('WebServer behind the Rust front', () => {
  it('binds through the front, takes its port from bound, then accepts and reports service_ready', async () => {
    const office = fronted();
    const { server, fake } = office;
    await start(office);
    expect(fake.frames[0].body).toEqual({
      kind: 'bind_request',
      listener: 'main',
      tls: false,
      port: 0,
      host: '127.0.0.1',
    });
    expect(fake.frames.map((frame) => frame.body.kind)).toEqual(['bind_request', 'accepting', 'service_ready']);
    expect(server.boundPort).toBe(41235);
    expect(process.env.REVERIE_API_URL).toBe('http://127.0.0.1:41235');
    expect((server as unknown as Internal).app.server.listening).toBe(false);
  });

  it("serves the front's connections through every hook", async () => {
    const office = fronted();
    const { server, fake } = office;
    await start(office);
    const response = await fake.request(
      'GET /api/no-such-route HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n'
    );
    expect(response).toMatch(/^HTTP\/1\.1 \d{3} /);
    // The security-header hook ran, so the request went through Fastify's own hooks, not around them.
    expect(response.toLowerCase()).toContain('x-content-type-options: nosniff');
  });

  it('keeps TLS out of Fastify when https is on, and leaves the certificate for the front', async () => {
    const office = fronted(true);
    const { server, fake } = office;
    await start(office);
    expect(fake.frames[0].body).toMatchObject({ kind: 'bind_request', tls: true });
    expect((server as unknown as Internal).app.server).not.toBeInstanceOf(HttpsServer);
    expect(existsSync(join(dataPath('certs'), 'server.key'))).toBe(true);
    expect(existsSync(join(dataPath('certs'), 'server.crt'))).toBe(true);
    expect(process.env.REVERIE_API_URL).toBe('https://127.0.0.1:41235');
  });

  it('rejects start() with the errno code on bind_failed, as listen() would', async () => {
    const { server, fake, front } = fronted();
    const started = server.start(front);
    await fake.next('bind_request');
    fake.send(0n, { kind: 'bind_failed', listener: 'main', errno: 'EADDRINUSE', message: 'address already in use' });
    await expect(started).rejects.toMatchObject({ code: 'EADDRINUSE' });
    expect(fake.frames.some((frame) => frame.body.kind === 'accepting')).toBe(false);
  });

  it('unbinds main when it stops', async () => {
    const office = fronted();
    const { server, fake } = office;
    await start(office);
    await server.stop();
    running.splice(running.indexOf(server), 1);
    expect(fake.frames.at(-1)?.body).toEqual({ kind: 'unbind', listener: 'main' });
  });

  it('binds the docker bridge through the front, refuses non-hook paths with its 403, and unbinds it', async () => {
    process.env.REVERIE_DOCKER_BRIDGE_HOOKS = '1';
    process.env.REVERIE_DOCKER_BRIDGE_HOST = '172.17.0.1';
    const office = fronted();
    const { server, fake } = office;
    await start(office);
    // Test mode skips the bridge in start(); run the same step it runs outside test mode.
    const bridge = (server as unknown as Internal)._startDockerBridgeHooksListener();
    const request = await fake.next('bind_request', 1);
    expect(request.body).toEqual({
      kind: 'bind_request',
      listener: 'bridge',
      tls: false,
      port: 41235,
      host: '172.17.0.1',
    });
    fake.send(0n, { kind: 'bound', listener: 'bridge', port: 41235 });
    await bridge;
    await fake.next('accepting', fake.frames.indexOf(request));
    const refused = await fake.request('GET /api/sessions HTTP/1.1\r\nHost: 172.17.0.1\r\nConnection: close\r\n\r\n', {
      listener: 'bridge',
      peer: { address: '172.17.0.2', port: 40000 },
      local: { address: '172.17.0.1', port: 41235 },
    });
    expect(refused.split('\r\n')[0]).toBe('HTTP/1.1 403 Forbidden');
    expect(refused).toContain('forbidden: the docker bridge listener serves hook endpoints only');
    await server.stop();
    running.splice(running.indexOf(server), 1);
    const unbinds = fake.frames.filter((frame) => frame.body.kind === 'unbind').map((frame) => frame.body);
    expect(unbinds).toEqual([
      { kind: 'unbind', listener: 'bridge' },
      { kind: 'unbind', listener: 'main' },
    ]);
  });
});

describe('production start under the native front', () => {
  it('opens the inherited channel only when started as the front child', () => {
    const opened: string[] = [];
    const open = () => {
      opened.push('fd3');
      return new FrontChannel(new FakeFront().channel);
    };
    expect(frontFromEnvironment({}, open)).toBeUndefined();
    expect(frontFromEnvironment({ REVERIE_FRONT_CHILD: '0' }, open)).toBeUndefined();
    expect(opened).toEqual([]);
    expect(frontFromEnvironment({ REVERIE_FRONT_CHILD: '1' }, open)).toBeInstanceOf(FrontChannel);
    expect(opened).toEqual(['fd3']);
  });

  it('never listens on its own: start() needs the channel, once', async () => {
    const office = fronted();
    const { server, front } = office;
    await expect((server as unknown as { start(): Promise<void> }).start()).rejects.toThrow(/never listens on its own/);
    await start(office);
    await expect(server.start(front)).rejects.toThrow(/already been started/);
    expect((server as unknown as Internal).app.server.listening).toBe(false);
  });

  it('stop() finishes the channel, and fails when it cannot flush', async () => {
    const office = fronted();
    const { server, front } = office;
    await start(office);
    const finish = vi.spyOn(front, 'finish').mockRejectedValueOnce(new Error('front channel did not flush'));
    await expect(server.stop()).rejects.toThrow('did not flush');
    expect(finish).toHaveBeenCalledTimes(1);
  });
});

describe('reverie web behind the native front', () => {
  const argv = ['/store/node', '/store/reverie/dist/index.js', 'web', '--host', '127.0.0.1', '--port', '3100'];
  const packaged = { REVERIE_NATIVE_FRONT_BIN: '/store/front/bin/reverie-front', REVERIE_DATA_DIR: '/fixture/data' };

  it('always runs the front, with the same Node, entry and web arguments, the data directory and its certificate', () => {
    const launch = {
      command: '/store/front/bin/reverie-front',
      args: [
        '--node',
        '/store/node',
        '--entrypoint',
        '/store/reverie/dist/index.js',
        '--data-dir',
        '/fixture/data',
        '--tls-cert',
        '/fixture/data/certs/server.crt',
        '--tls-key',
        '/fixture/data/certs/server.key',
        '--',
        'web',
        '--host',
        '127.0.0.1',
        '--port',
        '3100',
      ],
    };
    expect(frontLaunch(packaged, argv, '/store/node', null)).toEqual(launch);
    // The image's REVERIE_NATIVE_FRONT, and a unit written by the old `--native-front`, select nothing any more.
    for (const selected of ['1', '0', ''])
      expect(frontLaunch({ ...packaged, REVERIE_NATIVE_FRONT: selected }, argv, '/store/node', null)).toEqual(launch);
    // The front's own child runs the server itself: no recursion.
    expect(frontLaunch({ ...packaged, REVERIE_FRONT_CHILD: '1' }, argv, '/store/node', null)).toBeUndefined();
    expect(() => frontLaunch(packaged, ['/store/node'], '/store/node', null)).toThrow(/entry script is unknown/);
  });

  it('refuses without a front: an installed copy needs REVERIE_NATIVE_FRONT_BIN, a checkout its own Cargo build', () => {
    expect(() => frontLaunch({}, argv, '/store/node', null)).toThrow(/REVERIE_NATIVE_FRONT_BIN names no front binary/);
    const workspace = mkdtempSync(join(tmpdir(), 'front-workspace-'));
    const target = join(workspace, 'elsewhere');
    expect(() => frontBinary({}, workspace)).toThrow(/cargo build -p reverie-front/);
    expect(() => frontBinary({}, workspace)).toThrow(join(workspace, 'target', 'debug', 'reverie-front'));
    const build = (root: string, profile: string, at: number) => {
      mkdirSync(join(root, profile), { recursive: true });
      const binary = join(root, profile, 'reverie-front');
      writeFileSync(binary, '', { mode: 0o755 });
      utimesSync(binary, at, at);
      return binary;
    };
    const debug = build(join(workspace, 'target'), 'debug', 2000);
    expect(frontBinary({}, workspace)).toBe(debug);
    const release = build(join(workspace, 'target'), 'release', 1000);
    // The newer build wins, whichever profile it is.
    expect(frontBinary({}, workspace)).toBe(debug);
    utimesSync(release, 3000, 3000);
    expect(frontBinary({}, workspace)).toBe(release);
    // CARGO_TARGET_DIR moves the builds; the launcher's binary outranks any build.
    expect(() => frontBinary({ CARGO_TARGET_DIR: target }, workspace)).toThrow(join(target, 'release', 'reverie-front'));
    expect(frontBinary({ CARGO_TARGET_DIR: target, ...packaged }, workspace)).toBe(packaged.REVERIE_NATIVE_FRONT_BIN);
    // A relative CARGO_TARGET_DIR is the workspace's, as Cargo reads it there.
    const moved = build(join(workspace, 'elsewhere'), 'debug', 1000);
    expect(frontBinary({ CARGO_TARGET_DIR: 'elsewhere' }, workspace)).toBe(moved);
  });

  it('finds the Cargo workspace above a source tree and none above an installed copy', () => {
    const root = mkdtempSync(join(tmpdir(), 'front-source-'));
    const workspace = join(root, 'checkout');
    const source = join(workspace, 'apps', 'web', 'src', 'rust-front');
    const installed = join(root, 'package', 'dist', 'rust-front');
    for (const directory of [source, installed, join(workspace, 'crates', 'reverie-front')])
      mkdirSync(directory, { recursive: true });
    writeFileSync(join(workspace, 'Cargo.toml'), '[workspace]\n');
    expect(frontWorkspace(source)).toBe(workspace);
    expect(frontWorkspace(installed)).toBeNull();
  });

  it('replaces the process with the front, marking its child, or refuses when it cannot', () => {
    const launch = { command: '/store/front/bin/reverie-front', args: ['--node', '/store/node', '--', 'web'] };
    const calls: Array<{ file: string; args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
    const execve = ((file: string, args: readonly string[] = [], env: NodeJS.ProcessEnv = {}) => {
      calls.push({ file, args, env });
      throw new Error('replaced');
    }) as (file: string, args?: readonly string[], env?: NodeJS.ProcessEnv) => never;
    expect(() => execFront(launch, { KEEP: 'yes' }, execve, [])).toThrow('replaced');
    expect(calls).toEqual([
      {
        file: '/store/front/bin/reverie-front',
        args: ['/store/front/bin/reverie-front', '--node', '/store/node', '--', 'web'],
        env: { KEEP: 'yes', REVERIE_FRONT_CHILD: '1' },
      },
    ]);
    // A Node without process.execve refuses: there is no supervisor to fall back to and no listener of its own.
    expect(() => execFront(launch, {}, null, [])).toThrow(/cannot replace its process/);
  });

  it('carries a development run\'s Node flags to the server only', () => {
    // The front runs `node <entry>`; the TypeScript loader this Node was started with travels in NODE_OPTIONS.
    const flags = ['--require', '/dev/tsx/preflight.cjs', '--import', 'file:///dev/my tsx/loader.mjs'];
    const child = frontEnvironment({ NODE_OPTIONS: '--max-old-space-size=4096', KEEP: 'yes' }, flags);
    expect(child).toEqual({
      KEEP: 'yes',
      REVERIE_FRONT_CHILD: '1',
      REVERIE_FRONT_INHERITED_NODE_OPTIONS: '--max-old-space-size=4096',
      NODE_OPTIONS:
        '--max-old-space-size=4096 --require /dev/tsx/preflight.cjs --import "file:///dev/my tsx/loader.mjs"',
    });
    // The server puts the operator's own value back before it starts anything, so its children do not load the flags.
    restoreNodeOptions(child);
    expect(child).toEqual({ KEEP: 'yes', REVERIE_FRONT_CHILD: '1', NODE_OPTIONS: '--max-old-space-size=4096' });
    const bare = frontEnvironment({}, ['--import', 'tsx']);
    expect(bare.NODE_OPTIONS).toBe('--import tsx');
    restoreNodeOptions(bare);
    expect(bare).toEqual({ REVERIE_FRONT_CHILD: '1' });
    // A packaged start has no Node flags: nothing is added and nothing is restored.
    const plain = frontEnvironment({ NODE_OPTIONS: '--max-old-space-size=4096' }, []);
    expect(plain).toEqual({ NODE_OPTIONS: '--max-old-space-size=4096', REVERIE_FRONT_CHILD: '1' });
    restoreNodeOptions(plain);
    expect(plain.NODE_OPTIONS).toBe('--max-old-space-size=4096');
  });
});
