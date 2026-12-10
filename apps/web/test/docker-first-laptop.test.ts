/** The first laptop of a newly hired employee: the source a rebuild would make, from the hire's request. Over the
 * canonical CompanyStore and an in-memory Engine (helpers/docker-first-laptop-fixture.ts). */
import { execFile } from 'node:child_process';
import fs from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { afterEach, describe, expect, it } from 'vitest';
import { DockerEmployeeContinuationError } from '../src/docker-employee-continuation.js';
import { DockerFirstLaptopEntry } from '../src/docker-first-laptop-journal.js';
import { firstLaptopSourceName, firstLaptopStateRoot } from '../src/docker-first-laptop.js';
import {
  DOCKER_NEW_EMPLOYEE_STORAGE_PROGRAM,
  readNewEmployeeStorageResult,
} from '../src/docker-new-employee-storage.js';
import { officeNetworkName } from '../src/docker-office-network.js';
import {
  FakeEngine,
  boxId,
  deployment,
  firstLaptopFixture,
  hireId,
  hireSid,
  office,
  otherId,
  otherSid,
  stateRoot,
  workerImage,
} from './helpers/docker-first-laptop-fixture.js';

const cleanups: Array<() => Promise<unknown>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});
async function fixture(options: Parameters<typeof firstLaptopFixture>[0] = {}) {
  const f = await firstLaptopFixture(options);
  if (!options.directory) cleanups.push(f.cleanup);
  return f;
}
async function refusal(work: Promise<unknown>): Promise<string> {
  const error = await work.then(
    () => undefined,
    (cause: unknown) => cause
  );
  expect(error).toBeInstanceOf(DockerEmployeeContinuationError);
  return (error as DockerEmployeeContinuationError).code;
}
type Json = Record<string, unknown>;
const mounts = (configuration: Json) =>
  ((configuration.HostConfig as Json).Mounts as Json[]).map((mount) => [
    mount.Source ?? mount.Type,
    mount.Target,
    mount.ReadOnly === true,
  ]);

describe('a newly hired employee is given a first laptop by the office', () => {
  it('makes the home, the office network and one inert source from what the other laptops have', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    const result = await f.laptop.ensure(hireId, f.authority);
    // The private directories, made by the worker image's helper as the laptop user.
    expect([...f.engine.directories].sort()).toEqual([
      `/synthetic-scratch/laptops/employees`,
      `/synthetic-scratch/laptops/employees/${hireId}`,
      `/synthetic-scratch/laptops/employees/${hireId}/tmp`,
      `${stateRoot}/employees/${hireId}`,
      `${stateRoot}/employees/${hireId}/home`,
    ]);
    // The employee's own bridge, with the office as its one member under the deployment name.
    const network = [...f.engine.networks.values()][0]!;
    expect(network).toMatchObject({
      Name: officeNetworkName(hireId),
      Labels: { 'reverie.boxed.employee': hireId },
      Containers: { [office]: { Name: deployment } },
    });
    expect(f.engine.officeNetworks[officeNetworkName(hireId)]?.Aliases).toEqual([deployment]);
    // One source, never started, bound to the new home and to the drives every laptop has, read-only.
    expect(f.engine.created.filter((row) => row.name.startsWith('reverie-boxed-source-'))).toHaveLength(1);
    const source = f.engine.containers.get(result.sourceContainerId)!;
    expect(source.Name).toBe('/' + firstLaptopSourceName(boxId, result.operationId));
    expect((source.State as Json).Status).toBe('created');
    expect((source.Config as Json).Labels).toMatchObject({
      'reverie.worker': deployment,
      'reverie.employee': hireId,
      'reverie.session': hireSid,
    });
    const created = f.engine.created.find((row) => row.name === firstLaptopSourceName(boxId, result.operationId))!;
    expect(mounts(created.configuration)).toEqual([
      [`${stateRoot}/employees/${hireId}/home`, '/home/agent', false],
      [`${stateRoot}/nix`, '/nix', false],
      [`/synthetic-scratch/laptops/employees/${hireId}/tmp`, '/tmp', false],
      [`/synthetic-scratch/laptops/employees/${hireId}`, '/scratch', false],
      ['/synthetic-drives/workspace', '/reverie_workspace', true],
      ['/synthetic-drives/tools', '/instances/default/tools', true],
      ['/synthetic-drives/workspace', '/workspace', true],
      ['tmpfs', '/reverie_workspace/attachments', true],
      ['tmpfs', '/workspace/attachments', true],
    ]);
    expect((created.configuration.HostConfig as Json).NetworkMode).toBe(officeNetworkName(hireId));
    expect(created.configuration.User).toBe('1000:100');
    // The worker image's store preparation ran first, on the shared store.
    expect(f.engine.stores).toEqual([expect.objectContaining({ nixSource: `${stateRoot}/nix`, imageId: workerImage })]);
    // The record says what was made, and the employee record is unchanged.
    const entry = f.journal.entry(hireSid)!;
    expect(entry.source).toMatchObject({ phase: 'created', containerId: result.sourceContainerId });
    expect(entry.plan).toMatchObject({ employeeId: hireId, stateRoot, account: { kind: 'none' } });
    expect(f.companyStore.snapshot().employees.find((e) => e.id === hireId)?.dockerBinding).toBeUndefined();
  });

  it('asked again, reads the same source back and makes nothing', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    const first = await f.laptop.ensure(hireId, f.authority);
    const effects = f.engine.commands.filter((args) => ['create', 'connect', 'start'].includes(args[1]!)).length;
    expect(await f.laptop.ensure(hireId, f.authority)).toEqual(first);
    // A second office process, as after a restart, reads the same record.
    expect(await f.make().ensure(hireId, f.authority)).toEqual(first);
    expect(f.engine.created.filter((row) => row.name.startsWith('reverie-boxed-source-'))).toHaveLength(1);
    expect(f.engine.commands.filter((args) => ['create', 'connect', 'start'].includes(args[1]!)).length).toBe(effects);
  });

  it('the hire asking twice for the same session records one request', async () => {
    const f = await fixture();
    const a = await f.laptop.request(hireSid, undefined),
      b = await f.laptop.request(hireSid, undefined);
    expect(b).toEqual(a);
    expect(fs.readFileSync(join(f.directory, 'docker-first-laptop.jsonl'), 'utf8').trim().split('\n')).toHaveLength(1);
  });

  it.each(['lost-reply', 'not-sent'] as const)(
    'finishes a creation whose reply was %s after an office restart, with one source',
    async (outcome) => {
      const f = await fixture();
      await f.laptop.request(hireSid, undefined);
      f.engine.createOutcome = outcome;
      await expect(f.laptop.ensure(hireId, f.authority)).rejects.toThrow(/synthetic/);
      expect(f.journal.entry(hireSid)!.source.phase).toBe('issued');
      f.engine.createOutcome = 'ok';
      // A new office process: a fresh service over the same journal and Engine.
      const result = await f.make().ensure(hireId, f.authority);
      expect(f.engine.sources(hireId)).toHaveLength(1);
      expect(f.engine.sources(hireId)[0]!.Id).toBe(result.sourceContainerId);
      expect(f.journal.entry(hireSid)!.source.phase).toBe('created');
    }
  );

  it('resumes an office restart between the plan and the creation from the same plan', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    f.engine.createOutcome = 'not-sent';
    await f.laptop.ensure(hireId, f.authority).catch(() => undefined);
    const planned = f.journal.entry(hireSid)!.plan;
    f.engine.createOutcome = 'ok';
    // The other employee's layout changed meanwhile; the first laptop keeps the plan it was given.
    await f.companyStore.update((state) => {
      state.retiredDockerEmployeeContinuations![0]!.template.user = '1001:100';
    });
    await f.make().ensure(hireId, f.authority);
    expect(f.journal.entry(hireSid)!.plan).toEqual(planned);
  });

  it('makes a new source once when the recorded one is positively gone, and never a second one beside it', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    const first = await f.laptop.ensure(hireId, f.authority);
    f.engine.containers.delete(first.sourceContainerId);
    const next = await f.laptop.ensure(hireId, f.authority);
    expect(next.operationId).not.toBe(first.operationId);
    expect(f.engine.sources(hireId).map((row) => row.Id)).toEqual([next.sourceContainerId]);
    expect(f.journal.entry(hireSid)).toMatchObject({ previous: first.operationId, source: { phase: 'created' } });
  });

  it('replaces its own never-started source that was made for an image the office no longer accepts', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    const first = await f.laptop.ensure(hireId, f.authority);
    f.engine.containers.get(first.sourceContainerId)!.Image = 'sha256:' + '0'.repeat(64);
    const next = await f.laptop.ensure(hireId, f.authority);
    expect(f.engine.removed).toEqual([first.sourceContainerId]);
    expect(f.engine.sources(hireId).map((row) => row.Id)).toEqual([next.sourceContainerId]);
  });

  it('places the office sign-in in a seat inside the new home for a plan that launches natively', async () => {
    const f = await fixture({ profile: 'synthetic-plan' });
    await f.laptop.request(hireSid, undefined);
    const result = await f.laptop.ensure(hireId, f.authority);
    expect(f.engine.seats).toEqual([
      expect.objectContaining({
        homeSource: `${stateRoot}/employees/${hireId}/home`,
        profileId: 'synthetic-plan',
        provider: 'anthropic',
        auth: expect.stringContaining('SYNTHETIC'),
      }),
    ]);
    const created = f.engine.created.find((row) => row.name === firstLaptopSourceName(boxId, result.operationId))!;
    expect(mounts(created.configuration)).toContainEqual([
      `${stateRoot}/employees/${hireId}/home/.reverie/seat-auth/synthetic-plan`,
      '/instances/default/console/accounts/synthetic-plan',
      false,
    ]);
    expect(created.configuration.Env).toContain('CLAUDE_CONFIG_DIR=/instances/default/console/accounts/synthetic-plan');
  });

  it('never makes a laptop for an employee the hire did not ask for, or who has had one', async () => {
    const f = await fixture();
    expect(await refusal(f.laptop.ensure(hireId, f.authority))).toBe('DOCKER_FIRST_LAPTOP_NOT_REQUESTED');
    expect(f.laptop.pending(hireId)).toBe(false);
    // The other employee has a laptop record: a request for their session changes nothing.
    await f.laptop.request('bbbbbbbb-2222-4222-8222-222222222222', undefined);
    expect(f.laptop.pending(otherId)).toBe(false);
    expect(await refusal(f.laptop.ensure(otherId, f.authority))).toBe('DOCKER_FIRST_LAPTOP_LAPTOP_ON_RECORD');
    expect(f.engine.created).toEqual([]);
    expect(f.engine.networks.size).toBe(0);
  });

  it('an office with no other laptop has nothing approved to build from, and the Engine is not touched', async () => {
    const f = await fixture({ other: false });
    await f.laptop.request(hireSid, undefined);
    expect(f.laptop.pending(hireId)).toBe(true);
    expect(await refusal(f.laptop.ensure(hireId, f.authority))).toBe('DOCKER_FIRST_LAPTOP_NO_STORAGE_ROOT');
    expect(f.engine.commands).toEqual([]);
    expect(f.journal.entry(hireSid)!.plan).toBeUndefined();
  });

  it('makes nothing for a hire while no laptop image can host an agent, and makes the laptop once one can', async () => {
    let usable = false;
    const f = await fixture({
      usableImage: async () => {
        if (!usable) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_WORKER_TOOLS_MISSING');
      },
    });
    await f.laptop.request(hireSid, undefined);
    expect(await refusal(f.laptop.ensure(hireId, f.authority))).toBe('DOCKER_CONTINUATION_WORKER_TOOLS_MISSING');
    // No home, no office network, no source: the hire waits with nothing half made.
    expect(f.engine.commands).toEqual([]);
    expect(f.journal.entry(hireSid)!.plan).toBeUndefined();
    expect(f.laptop.pending(hireId)).toBe(true);
    usable = true;
    await expect(f.laptop.ensure(hireId, f.authority)).resolves.toMatchObject({ sourceContainerId: expect.any(String) });
  });

  it('respects the standing defaults switch', async () => {
    const f = await fixture({ standingDefaults: false });
    await f.laptop.request(hireSid, undefined);
    expect(await refusal(f.laptop.ensure(hireId, f.authority))).toBe('DOCKER_FIRST_LAPTOP_STANDING_DEFAULTS_OFF');
    expect(f.engine.commands).toEqual([]);
  });

  it('stands aside while another laptop operation of the employee runs', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    f.busy.add(hireId);
    expect(await refusal(f.laptop.ensure(hireId, f.authority))).toBe('DOCKER_FIRST_LAPTOP_BUSY');
    expect(f.engine.commands).toEqual([]);
  });

  it('uses the bridge it made earlier, and refuses one that is not exactly the employee’s', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    const engine = new FakeEngine();
    const name = officeNetworkName(hireId);
    engine.networks.set('c'.repeat(64), {
      Id: 'c'.repeat(64),
      Name: name,
      Driver: 'bridge',
      Scope: 'local',
      Internal: false,
      Labels: { 'reverie.boxed.employee': hireId },
      Containers: { ['d'.repeat(64)]: { Name: 'someone-else' } },
    });
    const g = await fixture({ engine, directory: f.directory });
    expect(await refusal(g.make().ensure(hireId, g.authority))).toBe('DOCKER_FIRST_LAPTOP_NETWORK_OCCUPIED');
    expect(engine.created.filter((row) => row.name.startsWith('reverie-boxed-source-'))).toEqual([]);
    engine.networks.get('c'.repeat(64))!.Containers = {};
    engine.networks.get('c'.repeat(64))!.Labels = { 'reverie.boxed.employee': otherId };
    expect(await refusal(g.make().ensure(hireId, g.authority))).toBe('DOCKER_FIRST_LAPTOP_NETWORK_FOREIGN');
    engine.networks.get('c'.repeat(64))!.Labels = { 'reverie.boxed.employee': hireId };
    await g.make().ensure(hireId, g.authority);
    expect(engine.commands.filter((args) => args[0] === 'network' && args[1] === 'create')).toEqual([]);
    expect(engine.networks.get('c'.repeat(64))!.Containers).toEqual({ [office]: { Name: deployment } });
  });

  it('takes down the office network of a hire it abandoned, and only that', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    // The source is never made: the bridge was made and joined first.
    f.engine.createOutcome = 'not-sent';
    await f.laptop.ensure(hireId, f.authority).catch(() => undefined);
    const name = officeNetworkName(hireId);
    const bridge = () => [...f.engine.networks.values()].find((row) => row.Name === name);
    expect(bridge()?.Containers).toEqual({ [office]: { Name: deployment } });
    // A hire that is only stuck is not abandoned: its bridge stays for the next attempt.
    expect(await f.laptop.releaseAbandoned(() => true)).toEqual([]);
    expect(bridge()).toBeDefined();
    // Sent out of the office before any laptop was made: abandoned, but not while repairs are switched off.
    await f.companyStore.update((state) => {
      state.employees.find((row) => row.id === hireId)!.desiredRunning = false;
    });
    expect(await f.laptop.releaseAbandoned(() => false)).toEqual([]);
    expect(bridge()).toBeDefined();
    expect(await f.laptop.releaseAbandoned(() => true)).toEqual([{ employeeId: hireId }]);
    expect(bridge()).toBeUndefined();
    expect(f.engine.officeNetworks[name]).toBeUndefined();
    expect(
      f.engine.commands.filter((args) => args[0] === 'network' && ['disconnect', 'rm'].includes(args[1]!))
    ).toEqual([
      ['network', 'disconnect', expect.any(String), office],
      ['network', 'rm', expect.any(String)],
    ]);
    // Asked again, there is nothing left to do.
    expect(await f.laptop.releaseAbandoned(() => true)).toEqual([]);
  });

  it('never takes down a bridge with anything else attached, or of an employee who has a laptop', async () => {
    const f = await fixture();
    await f.laptop.request(hireSid, undefined);
    // The source was made: it is attached to the bridge although it never ran.
    await f.laptop.ensure(hireId, f.authority);
    await f.companyStore.update((state) => {
      state.employees = state.employees.filter((row) => row.id !== hireId);
    });
    const name = officeNetworkName(hireId);
    expect(await f.laptop.releaseAbandoned(() => true)).toEqual([]);
    expect([...f.engine.networks.values()].map((row) => row.Name)).toEqual([name]);
    // Without the source, but with another member: refused.
    for (const id of [...f.engine.containers.keys()]) f.engine.containers.delete(id);
    const network = [...f.engine.networks.values()][0]!;
    network.Containers = { ...(network.Containers as Json), ['d'.repeat(64)]: { Name: 'someone-else' } };
    expect(await f.laptop.releaseAbandoned(() => true)).toEqual([]);
    expect(f.engine.networks.size).toBe(1);
    // An employee who has a laptop record, sent out of the office, with a bridge of the same form: never.
    const entry = f.journal.entry(hireSid)!;
    fs.appendFileSync(
      join(f.directory, 'docker-first-laptop.jsonl'),
      JSON.stringify({
        ...entry,
        operationId: '99999999-9999-4999-8999-999999999999',
        sessionId: otherSid,
        plan: { ...entry.plan!, employeeId: otherId },
        source: { phase: 'pending' },
      }) + '\n'
    );
    await f.engine.prepareOfficeNetwork(otherId, deployment, () => {});
    await f.companyStore.update((state) => {
      state.employees.find((row) => row.id === otherId)!.desiredRunning = false;
    });
    expect(await f.laptop.releaseAbandoned(() => true)).toEqual([]);
    expect(f.engine.networks.size).toBe(2);
    expect(
      f.engine.commands.filter((args) => args[0] === 'network' && ['disconnect', 'rm'].includes(args[1]!))
    ).toEqual([]);
  });

  it('reads the storage root only where every other laptop agrees on it', () => {
    const a = { employeeId: otherId, source: `/state/employees/${otherId}/home` };
    expect(firstLaptopStateRoot([a])).toBe('/state');
    expect(firstLaptopStateRoot([])).toBeUndefined();
    expect(
      firstLaptopStateRoot([a, { employeeId: hireId, source: `/elsewhere/employees/${hireId}/home` }])
    ).toBeUndefined();
    expect(firstLaptopStateRoot([{ employeeId: otherId, source: `/state/${otherId}/home` }])).toBeUndefined();
    expect(
      firstLaptopStateRoot([{ employeeId: otherId, source: `/state/x/../employees/${otherId}/home` }])
    ).toBeUndefined();
  });

  it('keeps a journal line that does not fit its rules out', () => {
    const entry = {
      version: 1,
      purpose: 'docker-first-laptop-v1',
      boxId,
      operationId: '99999999-9999-4999-8999-999999999999',
      sessionId: hireSid,
      requestedAt: 1,
      source: { phase: 'pending' },
    };
    expect(DockerFirstLaptopEntry.safeParse(entry).success).toBe(true);
    // A source intent needs its plan, and an operation cannot follow itself.
    const issued = {
      phase: 'issued',
      name: 'reverie-boxed-source-' + 'a'.repeat(64),
      imageId: workerImage,
      network: { name: officeNetworkName(hireId), id: 'b'.repeat(64) },
      configurationDigest: 'c'.repeat(64),
    };
    expect(DockerFirstLaptopEntry.safeParse({ ...entry, source: issued }).success).toBe(false);
    expect(DockerFirstLaptopEntry.safeParse({ ...entry, previous: entry.operationId }).success).toBe(false);
  });
});

describe('the storage helper program', () => {
  const run = promisify(execFile);
  /** The fixed program, with its two bind targets pointed at directories of this test. */
  async function helper(employees: string, laptops: string, id: string) {
    const program = DOCKER_NEW_EMPLOYEE_STORAGE_PROGRAM.replace("'/employees'", JSON.stringify(employees)).replace(
      "'/laptops'",
      JSON.stringify(laptops)
    );
    const answer = await run(process.execPath, ['--input-type=commonjs', '-e', program, '--', id]).then(
      ({ stdout }) => ({ code: 0, stdout }),
      (error: { code: number; stdout: string }) => ({ code: error.code, stdout: error.stdout })
    );
    return answer;
  }
  async function roots() {
    const root = await mkdtemp(join(tmpdir(), 'new-employee-storage-'));
    cleanups.push(() => rm(root, { recursive: true, force: true }));
    const employees = join(root, 'state', 'employees'),
      laptops = join(root, 'scratch', 'laptops');
    fs.mkdirSync(employees, { recursive: true, mode: 0o700 });
    fs.mkdirSync(laptops, { recursive: true, mode: 0o700 });
    fs.chmodSync(employees, 0o700);
    fs.chmodSync(laptops, 0o700);
    return { employees, laptops };
  }
  it('makes the home, scratch and tmp directories with mode 0700, and only adds what is missing', async () => {
    const { employees, laptops } = await roots();
    const first = await helper(employees, laptops, hireId);
    const receipt = readNewEmployeeStorageResult(first.code, first.stdout, hireId);
    expect(receipt.created).toEqual(['employee', 'home', 'scratch-employees', 'scratch', 'tmp']);
    for (const path of [
      join(employees, hireId),
      join(employees, hireId, 'home'),
      join(laptops, 'employees'),
      join(laptops, 'employees', hireId),
      join(laptops, 'employees', hireId, 'tmp'),
    ]) {
      const stat = fs.lstatSync(path);
      expect(stat.isDirectory()).toBe(true);
      expect(stat.mode & 0o7777).toBe(0o700);
      expect(stat.uid).toBe(process.getuid!());
    }
    fs.writeFileSync(join(employees, hireId, 'home', 'kept.txt'), 'kept');
    const again = await helper(employees, laptops, hireId);
    expect(readNewEmployeeStorageResult(again.code, again.stdout, hireId).created).toEqual([]);
    expect(fs.readFileSync(join(employees, hireId, 'home', 'kept.txt'), 'utf8')).toBe('kept');
  });
  it('refuses a home that is a link or more open than 0700, and changes nothing', async () => {
    const { employees, laptops } = await roots();
    fs.mkdirSync(join(employees, hireId), { mode: 0o700 });
    fs.symlinkSync('/tmp', join(employees, hireId, 'home'));
    const linked = await helper(employees, laptops, hireId);
    expect(() => readNewEmployeeStorageResult(linked.code, linked.stdout, hireId)).toThrow(
      'DOCKER_FIRST_LAPTOP_STORAGE_FOREIGN'
    );
    fs.unlinkSync(join(employees, hireId, 'home'));
    fs.mkdirSync(join(employees, hireId, 'home'), { mode: 0o700 });
    fs.chmodSync(join(employees, hireId, 'home'), 0o755);
    const open = await helper(employees, laptops, hireId);
    expect(() => readNewEmployeeStorageResult(open.code, open.stdout, hireId)).toThrow(
      'DOCKER_FIRST_LAPTOP_STORAGE_FOREIGN'
    );
    expect(fs.statSync(join(employees, hireId, 'home')).mode & 0o7777).toBe(0o755);
    expect(fs.existsSync(join(laptops, 'employees'))).toBe(false);
  });
  it('refuses any argument but one canonical employee ID', async () => {
    const { employees, laptops } = await roots();
    const bad = await helper(employees, laptops, '../escape');
    expect(() => readNewEmployeeStorageResult(bad.code, bad.stdout, '../escape')).toThrow(
      'DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED'
    );
    expect(fs.readdirSync(employees)).toEqual([]);
  });
});
