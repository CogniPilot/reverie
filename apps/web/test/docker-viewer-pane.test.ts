/** The console's handle on the Docker viewer proof the Rust terminal owner holds. The proof's own semantics are the
 * owner's (`reverie_contracts::docker_viewer::pane` and `reverie_application::office_terminals::viewer` tests); here
 * a fake owner answers, and the handle must name the registration, send what was launched, and check the caller's
 * admission and the row's registration before it asks and again after the owner answered. */
import { describe, expect, it } from 'vitest';
import { DockerViewerPane, type DockerViewerCommand } from '../src/docker-viewer-pane.js';
import { dockerProviderProbeArguments } from '../src/docker-employee-provider-view-native.js';
import { TmuxEffects, type Effect, type ViewerRegistration } from '../src/rust-front/tmux-effects.js';
import type { MuxSession, TerminalMultiplexer } from '../src/mux-interface.js';
import { fakeTmuxEffects, type FakeAnswer } from './helpers/fake-tmux-effects.js';

const registration: ViewerRegistration = { sessionId: '20000000-0000-4000-8000-000000000002', generation: 7 };
const command: DockerViewerCommand = {
  argv: ['/bin/docker', '--host', 'unix:///run/reverie-engine/docker.sock', 'exec', '-it', 'a'.repeat(64), 'true'],
  shellCommand: "exec '/bin/docker' 'exec'",
};
function row(continuation = true): MuxSession {
  return {
    sessionId: registration.sessionId,
    muxName: 'reverie-20000000',
    pid: 701,
    createdAt: 1,
    workingDir: '/workspace',
    mode: 'claude',
    attached: false,
    docker: {
      hostId: 'boxed',
      label: 'Synthetic',
      engine: 'docker',
      image: 'sha256:' + 'b'.repeat(64),
      containerName: 'a'.repeat(64),
      hostWorkspacePath: '/',
      containerWorkdir: '/workspace',
      network: 'bridge',
      mountCredentials: false,
      hooksEnabled: false,
      resumeOnStart: true,
      owned: false,
      daemonHost: 'unix:///run/reverie-engine/docker.sock',
      ...(continuation
        ? {
            continuation: {
              employeeId: '10000000-0000-4000-8000-000000000001',
              operationId: '30000000-0000-4000-8000-000000000003',
              sessionGeneration: 2,
              clientManifestDigest: 'b'.repeat(64),
              apiUrl: 'http://synthetic:3000',
            },
          }
        : {}),
    },
  };
}
/** A mux that registers `registered` under its session id, and a fake owner that answers viewer effects. */
function fixture(answer: FakeAnswer = () => undefined, continuation = true) {
  const registered: { row: MuxSession | undefined } = { row: row(continuation) };
  const mux = {
    muxSocket: 'synthetic-office',
    getSession: (id: string) => (id === registered.row?.sessionId ? registered.row : undefined),
  } as unknown as TerminalMultiplexer;
  const owner = fakeTmuxEffects((effect) =>
    typeof effect === 'object' && 'viewer' in effect ? (answer(effect) ?? { done: true }) : undefined
  );
  const viewers = () => owner.seen.filter((effect) => typeof effect === 'object' && 'viewer' in effect);
  return { mux, registered, row: registered.row!, owner, effects: new TmuxEffects(owner.transport), viewers };
}
async function captured(answer: FakeAnswer = () => undefined) {
  const f = fixture(answer);
  const pane = await DockerViewerPane.capture(f.effects, f.mux, f.row, registration, command);
  if (!pane) throw Error('The fake owner refused the capture');
  f.owner.seen.length = 0;
  return { ...f, pane };
}

describe('capture', () => {
  it.each([true, false])(
    'names the registration and sends the launched vector, shell and legacy probe (continuation %s)',
    async (continuation) => {
      const f = fixture(() => undefined, continuation);
      const pane = await DockerViewerPane.capture(f.effects, f.mux, f.row, registration, command);
      expect(pane).toBeInstanceOf(DockerViewerPane);
      expect(Object.isFrozen(pane)).toBe(true);
      const seen = f.viewers();
      expect(seen).toHaveLength(1);
      const asked = (seen[0] as Extract<Effect, { viewer: unknown }>).viewer;
      if (!('capture' in asked)) throw Error('Expected a capture');
      expect(asked.capture.registration).toEqual(registration);
      expect(typeof asked.capture.command).toBe('string');
      const principal = f.row.docker?.continuation;
      expect(JSON.parse(asked.capture.command as string)).toEqual({
        argv: command.argv,
        shell: command.shellCommand,
        legacy: principal
          ? dockerProviderProbeArguments('attach', f.row.sessionId, principal.operationId, 'none', undefined, false).slice(
              0,
              -1
            )
          : null,
      });
    }
  );
  it.each([
    ['refused', () => ({ done: false })],
    ['unanswered', () => ({ text: null })],
    [
      'lost',
      () => {
        throw Error('The owner did not answer');
      },
    ],
  ] as const)('an owner that %s issues no handle', async (_, answer) => {
    const f = fixture(answer);
    await expect(DockerViewerPane.capture(f.effects, f.mux, f.row, registration, command)).resolves.toBeUndefined();
    expect(f.viewers()).toHaveLength(1);
  });
  it('asks nothing for a row that is not registered or a registration of another session', async () => {
    const f = fixture();
    const other = { ...f.row };
    await expect(DockerViewerPane.capture(f.effects, f.mux, other, registration, command)).resolves.toBeUndefined();
    await expect(
      DockerViewerPane.capture(f.effects, f.mux, f.row, { ...registration, sessionId: 'other' }, command)
    ).resolves.toBeUndefined();
    expect(f.viewers()).toHaveLength(0);
  });
});

const questions = [
  ['require', 'attachable'],
  ['requireIssued', 'issued'],
  ['requireServer', 'server'],
] as const;
describe('each requirement asks the owner about its registration', () => {
  it.each(questions)('%s asks %s and checks admission on both sides of the answer', async (method, kind) => {
    const f = await captured();
    const order: string[] = [];
    let admissions = 0;
    f.owner.seen.length = 0;
    const effects = f.owner.transport.runSync;
    f.owner.transport.runSync = (effect) => {
      order.push('owner');
      return effects(effect);
    };
    f.pane[method](f.mux, f.row, () => {
      order.push('admitted');
      admissions++;
      return true;
    });
    expect(f.viewers()).toEqual([{ viewer: { [kind]: { registration } } }]);
    expect(order).toEqual(['admitted', 'owner', 'admitted']);
    expect(admissions).toBe(2);
  });
  it('requireClient asks with the client process and terminal', async () => {
    const f = await captured();
    const order: string[] = [];
    const effects = f.owner.transport.runSync;
    f.owner.transport.runSync = (effect) => {
      order.push('owner');
      return effects(effect);
    };
    f.pane.requireClient({ pid: 4242, tty: '/dev/pts/9' }, () => {
      order.push('admitted');
      return true;
    });
    expect(f.viewers()).toEqual([{ viewer: { client: { registration, pid: 4242, tty: '/dev/pts/9' } } }]);
    expect(order).toEqual(['admitted', 'owner', 'admitted']);
  });
  it.each([
    [0, '/dev/pts/9'],
    [1, '/dev/pts/9'],
    [1.5, '/dev/pts/9'],
    [4242, 9],
  ] as const)('requireClient asks nothing for client %j %j', async (pid, tty) => {
    const f = await captured();
    expect(() => f.pane.requireClient({ pid, tty } as never, () => true)).toThrow('unconfirmed');
    expect(f.viewers()).toHaveLength(0);
  });
});

describe('refusals', () => {
  const all = (f: Awaited<ReturnType<typeof captured>>, current: () => boolean) => [
    () => f.pane.require(f.mux, f.row, current),
    () => f.pane.requireIssued(f.mux, f.row, current),
    () => f.pane.requireServer(f.mux, f.row, current),
    () => f.pane.requireClient({ pid: 4242, tty: '/dev/pts/9' }, current),
  ];
  it.each([
    ['refuses', () => ({ done: false })],
    ['answers no verdict', () => ({ text: null })],
    [
      'does not answer',
      () => {
        throw Error('The owner did not answer');
      },
    ],
  ] as const)('an owner that %s refuses every requirement', async (_, answer) => {
    let refusing = false;
    const f = await captured(() => (refusing ? answer() : undefined));
    refusing = true;
    for (const check of all(f, () => true)) expect(check).toThrow('Original Docker viewer pane is unconfirmed');
    expect(f.viewers()).toHaveLength(4);
  });
  it('a caller that is not admitted before is refused without asking', async () => {
    const f = await captured();
    for (const check of all(f, () => false)) expect(check).toThrow('unconfirmed');
    expect(f.viewers()).toHaveLength(0);
  });
  it('a throwing admission is a refusal without asking', async () => {
    const f = await captured();
    for (const check of all(f, () => {
      throw Error('admission detail');
    }))
      expect(check).toThrow('Original Docker viewer pane is unconfirmed');
    expect(f.viewers()).toHaveLength(0);
  });
  it('an admission lost while the owner answered is refused after asking', async () => {
    const f = await captured();
    for (let index = 0; index < 4; index++) {
      let calls = 0;
      expect(all(f, () => ++calls === 1)[index]).toThrow('unconfirmed');
      expect(calls).toBe(2);
    }
    expect(f.viewers()).toHaveLength(4);
  });
  it('a row that is no longer registered is refused without asking', async () => {
    const f = await captured();
    f.registered.row = { ...f.row };
    for (const check of all(f, () => true)) expect(check).toThrow('unconfirmed');
    f.registered.row = undefined;
    for (const check of all(f, () => true)) expect(check).toThrow('unconfirmed');
    expect(f.viewers()).toHaveLength(0);
  });
  it('a row replaced while the owner answered is refused after asking', async () => {
    const f = await captured();
    const original = f.row;
    f.owner.transport.runSync = ((runSync) => (effect: Effect) => {
      const answered = runSync(effect);
      f.registered.row = { ...original };
      return answered;
    })(f.owner.transport.runSync);
    expect(() => f.pane.require(f.mux, original, () => true)).toThrow('unconfirmed');
    expect(f.viewers()).toHaveLength(1);
  });
  it('another mux or row is refused without asking', async () => {
    const f = await captured();
    const other = { ...f.mux } as TerminalMultiplexer;
    expect(() => f.pane.require(other, f.row, () => true)).toThrow('unconfirmed');
    expect(() => f.pane.requireIssued(f.mux, { ...f.row }, () => true)).toThrow('unconfirmed');
    expect(() => f.pane.requireServer(other, f.row, () => true)).toThrow('unconfirmed');
    expect(f.viewers()).toHaveLength(0);
  });
  it('is no handle unless the owner issued it', () => {
    const f = fixture();
    for (const method of ['require', 'requireIssued', 'requireServer'] as const)
      expect(() => DockerViewerPane.prototype[method].call({} as DockerViewerPane, f.mux, f.row, () => true)).toThrow(
        'unconfirmed'
      );
    expect(() =>
      DockerViewerPane.prototype.requireClient.call({} as DockerViewerPane, { pid: 4242, tty: '/dev/pts/9' }, () => true)
    ).toThrow('unconfirmed');
    expect(f.viewers()).toHaveLength(0);
  });
});
