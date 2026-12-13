/** A newly hired employee beside one employee who already has a laptop, over the canonical CompanyStore, and an
 * in-memory Engine behind the packaged command port. No socket, host path, provider or live data is touched. */
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CompanyService, type CompanyServiceDeps } from '../../src/company-service.js';
import { CompanyStore } from '../../src/company-store.js';
import { CompanySettingsSchema, EmployeeSchema } from '../../src/company-types.js';
import { CompanyDockerContinuationStore } from '../../src/docker-employee-store.js';
import {
  DockerEmployeeContinuationError,
  dockerContinuationDigest,
  type DockerContinuationAuthority,
} from '../../src/docker-employee-continuation.js';
import { DockerEmployeeContinuationRecord } from '../../src/docker-employee-continuation-data.js';
import { DockerFirstLaptop } from '../../src/docker-first-laptop.js';
import { DockerFirstLaptopJournal } from '../../src/docker-first-laptop-journal.js';
import { prepareNewEmployeeStorage } from '../../src/docker-new-employee-storage.js';
import { prepareOfficeNetwork, releaseOfficeNetwork } from '../../src/docker-office-network.js';
import type { DockerSeatDirectorySpec } from '../../src/docker-seat-directory.js';
import type { SessionState } from '../../src/types.js';

type Json = Record<string, unknown>;
export const hireId = '11111111-1111-4111-8111-111111111111';
export const hireSid = 'aaaaaaaa-1111-4111-8111-111111111111';
export const otherId = '22222222-2222-4222-8222-222222222222';
export const otherSid = 'bbbbbbbb-2222-4222-8222-222222222222';
export const deployment = 'synthetic-office';
export const boxId = '7'.repeat(64);
export const workerImage = 'sha256:' + 'e'.repeat(64);
export const manifest = '4'.repeat(64);
export const office = 'f'.repeat(64);
export const stateRoot = '/synthetic-state';
export const policy = {
  memoryMaxBytes: 48 * 1024 ** 3,
  memoryHighBytes: 16 * 1024 ** 3,
  swapMaxBytes: 0,
  pidsMax: 512,
  cpuWeight: 100,
  allowedCpus: [0, 1],
  pool: { memoryMaxBytes: 48 * 1024 ** 3, swapMaxBytes: 0, pidsMax: 8192, cpuWeight: 100, allowedCpus: [0, 1] },
};
/** The layout the owner approved for the other employee's laptop. */
export const otherTemplate = {
  user: '1000:100',
  scratchRoot: '/synthetic-scratch/laptops',
  mounts: [
    { source: '/synthetic-drives/workspace', destination: '/reverie_workspace', readOnly: false },
    { source: '/synthetic-drives/tools', destination: '/instances/default/tools', readOnly: true },
  ],
  workspaceAlias: true,
};
const fast = { waitMs: 1000, pollMs: 1, sleep: async () => {}, now: Date.now };

/** In-memory Engine inventory. The two new port methods run the product's own code against it. */
export class FakeEngine {
  readonly containers = new Map<string, Json>();
  readonly networks = new Map<string, Json>();
  readonly images = new Map<string, Json>();
  readonly created: Array<{ name: string; configuration: Json }> = [];
  readonly commands: string[][] = [];
  /** Host directories the storage helper made, by path. */
  readonly directories = new Set<string>();
  readonly stores: Json[] = [];
  readonly seats: Json[] = [];
  readonly removed: string[] = [];
  createOutcome: 'ok' | 'lost-reply' | 'not-sent' = 'ok';
  /** The office's own endpoint aliases on each network it joined. */
  readonly officeNetworks: Record<string, { NetworkID: string; Aliases: string[] }> = {};
  #next = 1;
  constructor() {
    this.images.set(workerImage, {
      Id: workerImage,
      Config: {
        Env: ['PATH=/opt/reverie/bin:/usr/bin', 'LANG=C.UTF-8'],
        Labels: { 'org.reverie.worker-client.manifest': manifest },
      },
    });
  }
  #id(): string {
    return (this.#next++).toString(16).padStart(64, '0');
  }
  #list(kind: 'container' | 'network', args: readonly string[]): string {
    const filters = args.flatMap((value, index) => (args[index - 1] === '--filter' ? [value] : []));
    const rows = [...(kind === 'network' ? this.networks : this.containers).values()].filter((row) =>
      filters.every((filter) => {
        if (filter.startsWith('network=')) return this.#attachedTo(row, filter.slice('network='.length));
        if (filter.startsWith('name=^/')) return row.Name === '/' + filter.slice(7, -1);
        if (filter.startsWith('name=')) return String(row.Name).includes(filter.slice(5));
        const [key, ...value] = filter.slice('label='.length).split('=');
        const labels = (kind === 'network' ? row.Labels : (row.Config as Json).Labels) as Record<string, string>;
        return labels?.[key!] === value.join('=');
      })
    );
    const network = filters.find((filter) => filter.startsWith('network='))?.slice('network='.length);
    // The office's own container is not in the inventory; it is listed where it is a member.
    const officeRow = network && (this.networks.get(network)?.Containers as Json | undefined)?.[office] ? [office] : [];
    return (
      [...rows.map((row) => (kind === 'network' ? `${row.Id} ${row.Name}` : String(row.Id))), ...officeRow].join('\n') +
      '\n'
    );
  }
  /** A container of any state the network is configured on: by its network mode, the way a created source has it. */
  #attachedTo(row: Json, networkId: string): boolean {
    const name = this.networks.get(networkId)?.Name;
    const mode = (row.HostConfig as Json | undefined)?.NetworkMode;
    return mode !== undefined && (mode === name || mode === networkId);
  }
  async run(args: readonly string[]): Promise<string> {
    this.commands.push([...args]);
    const [kind, verb] = args;
    if (verb === 'ls') return this.#list(kind as 'container' | 'network', args);
    if (kind === 'network') return this.#network(args);
    if (kind === 'image' && verb === 'inspect') {
      const row = this.images.get(args[2]!);
      if (!row) throw Error('No such image');
      return JSON.stringify([row]);
    }
    if (kind === 'container') return this.#container(args);
    throw Error('Unexpected synthetic Engine command: ' + args.join(' '));
  }
  #container(args: readonly string[]): string {
    const verb = args[1],
      id = args[args.length - 1]!;
    if (verb === 'inspect' && args[2] === '--format') {
      if (id !== office) throw Error('No such container');
      return args[3] === '{{.Id}} {{.Name}}' ? `${office} /${deployment}\n` : JSON.stringify(this.officeNetworks);
    }
    const row = this.containers.get(id);
    if (!row) throw Error('No such container');
    if (verb === 'inspect') return JSON.stringify([row]);
    if (verb === 'start') return this.#start(row);
    if (verb === 'logs') return String(row.Logs ?? '');
    if (verb === 'rm') {
      this.containers.delete(id);
      return '';
    }
    throw Error('Unexpected synthetic container command: ' + args.join(' '));
  }
  /** What the storage helper's program does, on the inventory of host directories. */
  #start(row: Json): string {
    const config = row.Config as Json,
      employee = (config.Cmd as string[]).at(-1)!,
      created: string[] = [];
    const mounts = row.Mounts as Array<{ Source: string; Destination: string }>,
      employees = mounts.find((mount) => mount.Destination === '/employees')!.Source,
      laptops = mounts.find((mount) => mount.Destination === '/laptops')!.Source;
    for (const [label, path] of [
      ['employee', `${employees}/${employee}`],
      ['home', `${employees}/${employee}/home`],
      ['scratch-employees', `${laptops}/employees`],
      ['scratch', `${laptops}/employees/${employee}`],
      ['tmp', `${laptops}/employees/${employee}/tmp`],
    ] as const)
      if (!this.directories.has(path)) {
        this.directories.add(path);
        created.push(label);
      }
    const id = (n: number) => ({ dev: '64', ino: String(n) });
    row.State = { Status: 'exited', Running: false, ExitCode: 0 };
    row.Logs =
      JSON.stringify({
        version: 1,
        purpose: 'reverie-new-employee-storage-ready-v1',
        employee,
        created,
        home: id(10),
        scratch: id(11),
        tmp: id(12),
      }) + '\n';
    return '';
  }
  #network(args: readonly string[]): string {
    const verb = args[1];
    if (verb === 'create') {
      const name = args.at(-1)!,
        label = args[args.indexOf('--label') + 1]!.split('=');
      const id = 'b'.repeat(56) + this.#id().slice(-8);
      this.networks.set(id, {
        Id: id,
        Name: name,
        Driver: 'bridge',
        Scope: 'local',
        Internal: false,
        Ingress: false,
        ConfigOnly: false,
        Labels: { [label[0]!]: label.slice(1).join('=') },
        Containers: {},
      });
      return id + '\n';
    }
    const row = this.networks.get(args.at(verb === 'connect' || verb === 'disconnect' ? -2 : -1)!);
    if (!row) throw Error('No such network');
    if (verb === 'inspect') return JSON.stringify([row]);
    if (verb === 'disconnect') {
      delete (row.Containers as Json)[args.at(-1)!];
      if (args.at(-1) === office) delete this.officeNetworks[row.Name as string];
      return '';
    }
    if (verb === 'rm') {
      if (Object.keys((row.Containers as Json | null) ?? {}).length) throw Error('network has active endpoints');
      this.networks.delete(row.Id as string);
      return '';
    }
    if (verb === 'connect') {
      (row.Containers as Json)[office] = { Name: deployment };
      this.officeNetworks[row.Name as string] = { NetworkID: row.Id as string, Aliases: [args[3]!] };
      return '';
    }
    throw Error('Unexpected synthetic network command: ' + args.join(' '));
  }
  async create(name: string, configuration: Json, current: () => void): Promise<string> {
    current();
    this.created.push({ name, configuration: structuredClone(configuration) });
    const source = name.startsWith('reverie-boxed-source-');
    if (source && this.createOutcome === 'not-sent') throw Error('synthetic create transport failure');
    if ([...this.containers.values()].some((row) => row.Name === '/' + name)) throw Error('synthetic name conflict');
    const host = configuration.HostConfig as Json,
      image = this.images.get(configuration.Image as string);
    if (!image) throw Error('synthetic missing image');
    const binds = (host.Mounts as Json[]).filter((mount) => mount.Type === 'bind');
    // The Engine refuses a bind whose host directory is missing; the helper and the seat make the private ones.
    for (const mount of binds) {
      const source = String(mount.Source);
      if (source.includes('/employees/') && !this.directories.has(source) && !source.includes('/seat-auth/'))
        throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_CREATE_BIND_SOURCE_MISSING');
    }
    const chosen = configuration.Env as string[] | undefined,
      keys = new Set((chosen ?? []).map((value) => value.split('=')[0]));
    const id = this.#id();
    this.containers.set(id, {
      Id: id,
      Name: '/' + name,
      Image: configuration.Image,
      State: { Running: false, Paused: false, Restarting: false, Dead: false, Status: 'created', Pid: 0 },
      Config: {
        User: configuration.User,
        Entrypoint: configuration.Entrypoint,
        Cmd: configuration.Cmd ?? null,
        Env: [
          ...(chosen ?? []),
          ...((image.Config as Json).Env as string[]).filter((value) => !keys.has(value.split('=')[0])),
        ],
        Labels: configuration.Labels,
        Hostname: configuration.Hostname,
        WorkingDir: '',
      },
      Mounts: (host.Mounts as Json[]).map((mount) => ({
        Type: mount.Type,
        Source: mount.Type === 'bind' ? mount.Source : '',
        Destination: mount.Target,
        RW: mount.ReadOnly !== true,
      })),
      HostConfig: { ...structuredClone(host), OomKillDisable: false, DeviceRequests: null },
    });
    if (source && this.createOutcome === 'lost-reply') throw Error('synthetic lost create reply');
    return id;
  }
  prepareNewEmployeeStorage(name: string, spec: Parameters<typeof prepareNewEmployeeStorage>[2], current: () => void) {
    return prepareNewEmployeeStorage(this, name, spec, current, fast);
  }
  prepareOfficeNetwork(employeeId: string, name: string, current: () => void) {
    return prepareOfficeNetwork(this, { employeeId, deployment: name, office }, current);
  }
  releaseOfficeNetwork(employeeId: string, _deployment: string, current: () => void) {
    return releaseOfficeNetwork(this, { employeeId, office }, current);
  }
  async prepareWorkerStore(name: string, spec: Json, current: () => void): Promise<void> {
    current();
    this.stores.push({ name, ...spec });
  }
  async prepareSeatDirectory(name: string, spec: DockerSeatDirectorySpec, current: () => void, auth?: string) {
    current();
    this.seats.push({ name, ...spec, auth });
    return {
      version: 1 as const,
      purpose: 'reverie-seat-directory-ready-v1' as const,
      profile: spec.profileId,
      provider: spec.provider,
      created: ['state', 'seats', 'seat'] as Array<'state' | 'seats' | 'seat'>,
      tightened: [],
      credential: (auth ? 'installed' : 'absent') as 'installed' | 'absent',
      ...(auth ? { credentialDigest: 'c'.repeat(64) } : {}),
      home: { dev: '64', ino: '10' },
      seat: { dev: '64', ino: '13' },
    };
  }
  async removeCreatedSource(name: string, id: string, current: () => void): Promise<void> {
    current();
    const row = this.containers.get(id);
    if (row?.Name !== '/' + name || (row.State as Json).Status !== 'created') throw Error('synthetic removal refused');
    this.removed.push(id);
    this.containers.delete(id);
  }
  /** The never-started sources labelled for one employee. */
  sources(employeeId: string): Json[] {
    return [...this.containers.values()].filter(
      (row) => ((row.Config as Json).Labels as Record<string, string>)['reverie.employee'] === employeeId
    );
  }
}

function original(employeeId: string, sessionId: string, containerId: string) {
  return {
    containerId,
    imageId: workerImage,
    deployment,
    employeeId,
    sessionId,
    home: {
      type: 'bind',
      source: `${stateRoot}/employees/${employeeId}/home`,
      destination: '/home/agent',
      readWrite: true,
    },
    mountDigest: '1'.repeat(64),
    storageDigest: '2'.repeat(64),
    configurationDigest: '3'.repeat(64),
  };
}

/** The other employee's finished laptop: its record, and the rebuild entry that holds its approved layout. */
function otherRecord() {
  return DockerEmployeeContinuationRecord.parse({
    version: 2,
    purpose: 'docker-employee-continuation-v2',
    employeeId: otherId,
    request: {
      operationId: '55555555-5555-4555-8555-555555555555',
      sessionId: otherSid,
      sessionGeneration: 3,
      containerId: 'c'.repeat(64),
      imageId: workerImage,
      expectedPolicyDigest: dockerContinuationDigest(policy),
      expectedDestinationImageId: workerImage,
      enterOffice: false,
    },
    sourceDigest: '5'.repeat(64),
    providerSourceDigest: '6'.repeat(64),
    original: original(otherId, otherSid, 'c'.repeat(64)),
    workerImage: { imageId: workerImage, sourceImageId: workerImage, clientManifestDigest: manifest },
    policy,
    credentialId: '33333333-3333-4333-8333-333333333333',
    phase: 'ready',
    pool: {
      containerId: '9'.repeat(64),
      cgroupParent: 'synthetic.slice',
      policyDigest: dockerContinuationDigest(policy.pool),
      physicalDigest: 'f'.repeat(64),
    },
    destination: { ...original(otherId, otherSid, 'a'.repeat(64)) },
  });
}

export interface FirstLaptopOptions {
  /** Whether another employee of the company has a laptop (record, approved layout and limits). */
  readonly other?: boolean;
  readonly standingDefaults?: boolean;
  /** The new hire's subscription plan, when they are on one. */
  readonly profile?: string;
  readonly engine?: FakeEngine;
  readonly directory?: string;
  /** The office's check that the laptop image a new laptop is made from can host an agent. */
  readonly usableImage?: () => Promise<unknown>;
}

export async function firstLaptopFixture(options: FirstLaptopOptions = {}) {
  const directory = options.directory ?? (await mkdtemp(join(tmpdir(), 'first-laptop-')));
  const companyStore = new CompanyStore(join(directory, 'company.json'));
  await companyStore.init();
  const company = new CompanyService(companyStore, {
    getSession: () => undefined,
    chatrooms: { rooms: () => [] },
    research: {},
  } as unknown as CompanyServiceDeps);
  const other = options.other ?? true;
  if (!options.directory)
    await companyStore.update((state) => {
      const employee = (id: string, sessionId: string, patch: Record<string, unknown>) =>
        EmployeeSchema.parse({
          id,
          sessionId,
          sessionGeneration: 1,
          name: id === hireId ? 'Grace Hopper' : 'Ada Lovelace',
          icon: id === hireId ? 'G' : 'A',
          position: 'Engineer',
          expertise: ['synthetic testing'],
          createdAt: 1,
          onVacation: false,
          desiredRunning: true,
          runtimeRecipe: {
            mode: 'claude',
            workingDir: '/projects/cases/demo',
            ...(id === hireId && options.profile
              ? { subscriptionProfile: { id: options.profile, label: 'Synthetic plan', provider: 'anthropic' } }
              : {}),
          },
          ...patch,
        });
      state.employees = [
        ...(other ? [employee(otherId, otherSid, { sessionGeneration: 3, dockerResourcePolicy: policy })] : []),
        employee(hireId, hireSid, {}),
      ];
      if (other) {
        const record = otherRecord();
        state.dockerEmployeeContinuations = [record];
        state.retiredDockerEmployeeContinuations = [
          {
            version: 1,
            purpose: 'docker-absent-continuation-retirement-v1',
            retiredAt: 1,
            operationId: '66666666-6666-4666-8666-666666666666',
            reason: 'recorded-containers-absent',
            employeeId: otherId,
            sessionId: otherSid,
            sessionGeneration: 3,
            scopeDigest: '7'.repeat(64),
            templateDigest: '8'.repeat(64),
            template: otherTemplate,
            absent: { containerIds: ['d'.repeat(64)], planMoveIds: [] },
            record: { ...record, request: { ...record.request, operationId: '44444444-4444-4444-8444-444444444444' } },
            binding: null,
            session: { phase: 'cleared', containerName: null },
            source: { phase: 'pending' },
          },
        ] as never;
      }
      if (options.standingDefaults === false)
        state.settings = [CompanySettingsSchema.parse({ supervisorStandingDefaults: false })];
    });
  const saved = new Map<string, SessionState>([
    [hireSid, { id: hireSid, mode: 'claude', workingDir: '/projects/cases/grace', status: 'idle', pid: null } as never],
    [
      otherSid,
      { id: otherSid, mode: 'claude', workingDir: '/projects/cases/demo', status: 'idle', pid: null } as never,
    ],
  ]);
  const engine = options.engine ?? new FakeEngine();
  const journal = new DockerFirstLaptopJournal(join(directory, 'docker-first-laptop.jsonl'), boxId);
  const store = new CompanyDockerContinuationStore(company, (id) => saved.get(id));
  const busy = new Set<string>();
  const make = () =>
    new DockerFirstLaptop({
      company,
      command: engine,
      configuration: {
        deployment,
        boxId,
        apiUrl: 'http://synthetic-office:3000',
        workerImageId: workerImage,
        sourceImageIds: [workerImage],
        ...(options.usableImage ? { requireUsableWorkerImage: options.usableImage } : {}),
      },
      sessions: { saved: (id) => saved.get(id), live: () => undefined, overrides: async () => undefined },
      journal,
      busy: (id) => busy.has(id),
      runtimeCurrent: () => {},
      seatAccounts: () => ({
        capture: async () => ({
          authText: () => JSON.stringify({ claudeAiOauth: { accessToken: 'SYNTHETIC' } }),
          close: () => {},
        }),
      }),
    });
  const authority: DockerContinuationAuthority = { owner: undefined, require: () => {}, requireOffice: () => {} };
  return {
    directory,
    cleanup: () => rm(directory, { recursive: true, force: true }),
    company,
    companyStore,
    store,
    saved,
    engine,
    journal,
    busy,
    make,
    authority,
    laptop: make(),
  };
}
