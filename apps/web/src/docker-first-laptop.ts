/**
 * The first laptop of a newly hired employee.
 *
 * Every other laptop operation starts from a laptop record (the continuation's own, or one the rebuild retired into
 * history). A new employee has none. This service makes what a rebuild would make from such a record, the one
 * never-started source laptop, from the hire's request instead (docker-first-laptop-journal.ts); the ordinary
 * continuation then sets the laptop up from that source, exactly as for every other employee: the shared pool, the
 * destination, its limits and identity, and the agent's launch in it. The supervisor drives both: its
 * `start-continuation` step asks for the source first when the employee has none (docker-employee-supervisor-laptops).
 *
 * Nothing here is chosen by the office. What the source is built with is derived once, when the first attempt is
 * made, from what the owner approved for the OTHER employees of the same company, as the standing defaults are
 * (docker-standing-defaults.ts, company setting `supervisorStandingDefaults`):
 *
 * - the private home is `<stateRoot>/employees/<employeeId>/home`, where every other laptop of the office has its home
 *   under the same `<stateRoot>` (their records say where); the shared Nix store is `<stateRoot>/nix`;
 * - the layout is the standing layout: the user and scratch root every other laptop has, and only the drives every
 *   one of them has, read-only;
 * - the plan sign-in is routed as a rebuild routes it (`reprovisionAccount`), to a seat folder inside the new home.
 *   The office places its own signed-in copy of the plan there; a plan the office is not signed in to stays the
 *   owner's to sign in, as it is for a rebuild.
 *
 * An office in which no other employee has a laptop record, or whose other laptops do not agree on these, has nothing
 * approved to build from, and the step is refused with a code that says which.
 *
 * Then, in order, each step idempotent and settled by reading the Engine again:
 *
 * 1. the employee's home and scratch directories, made by the worker image's fixed helper as the laptop user
 *    (docker-new-employee-storage.ts);
 * 2. the employee's office network, made and joined by the office (docker-office-network.ts);
 * 3. the intent to create the source, written before the creation; then the worker image's store preparation, the
 *    seat folder, and the creation under a name derived from the operation, so that a lost reply, an office restart
 *    or a second attempt finds the same container and never makes a second one;
 * 4. the created source, read back and checked against its configuration and against the continuation's own rule
 *    for a source (`boxedOriginal`), then recorded.
 *
 * This never acts for an employee who has, or has had, a laptop record, a published laptop or any container labelled
 * as theirs: those are rebuilt, never made again (SPEC_0007). It never changes the employee record.
 *
 * A hire the office abandoned (the employee was removed, or sent out of the office, before any laptop of theirs was
 * made) leaves the office network of step 2 behind, with the office as its only member. The office takes that bridge
 * down again (`releaseAbandoned`): the employee never had a laptop record or a container labelled as theirs, and the
 * bridge is exactly the one step 2 makes, with nothing but the office attached to it in any state. A hire that is
 * only stuck (an image that is not there yet, a store preparation that failed) is not abandoned: its bridge stays
 * for the next attempt, and an office update carries it (crates/reverie-deployment, `networks/worker.rs`).
 */
import { isDeepStrictEqual } from 'node:util';
import { posix } from 'node:path';
import { z } from 'zod';
import type { CompanyService } from './company-service.js';
import type { CompanyEmployee, CompanyState } from './company-types.js';
import { ownerStopPending } from './owner-stop-journal.js';
import {
  DockerEmployeeContinuationError,
  dockerContinuationDigest,
  type DockerContinuationAuthority,
  type DockerContinuationSubject,
} from './docker-employee-continuation.js';
import { DockerEmployeeInspect, boxedOriginal } from './docker-employee-engine-data.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { reprovisionHeads } from './docker-absent-reprovision-data.js';
import {
  reprovisionAccount,
  reprovisionSourceConfiguration,
  reprovisionStorage,
  requireReprovisionEphemeralLayout,
  requireReprovisionSource,
  type ReprovisionBasis,
  type ReprovisionSourceInput,
} from './docker-absent-reprovision-source.js';
import {
  prepareReprovisionSeat,
  reprovisionImage,
  reprovisionImagePath,
  type DockerAbsentReprovisionConfiguration,
  type DockerAbsentReprovisionSeatAccounts,
  type DockerAbsentReprovisionSessions,
} from './docker-absent-reprovision.js';
import { standingLayout } from './docker-standing-defaults.js';
import type {
  DockerFirstLaptopEntry,
  DockerFirstLaptopJournal,
  DockerFirstLaptopPlan,
} from './docker-first-laptop-journal.js';

function refuse(code: string, cause?: unknown): never {
  throw new DockerEmployeeContinuationError(code, 409, cause === undefined ? undefined : { cause });
}
const cid = /^[a-f0-9]{64}$/;

export interface DockerFirstLaptopDeps {
  readonly company: CompanyService;
  readonly command: Pick<
    DockerEngineCommand,
    | 'run'
    | 'create'
    | 'prepareWorkerStore'
    | 'prepareSeatDirectory'
    | 'prepareNewEmployeeStorage'
    | 'prepareOfficeNetwork'
    | 'releaseOfficeNetwork'
    | 'removeCreatedSource'
  >;
  readonly configuration: DockerAbsentReprovisionConfiguration;
  readonly sessions: Pick<DockerAbsentReprovisionSessions, 'saved' | 'live' | 'overrides'>;
  readonly journal: DockerFirstLaptopJournal;
  /** Another laptop operation of this employee (a set-up step, a rebuild, a limits repair) is in flight. */
  busy(employeeId: string): boolean;
  runtimeCurrent(): void;
  seatAccounts(): DockerAbsentReprovisionSeatAccounts | undefined;
}

export interface DockerFirstLaptopResult {
  readonly operationId: string;
  readonly sourceContainerId: string;
}

/** The source name of one first-laptop operation. Deterministic, so the Engine itself refuses a second one. */
export function firstLaptopSourceName(boxId: string, operationId: string): string {
  return 'reverie-boxed-source-' + dockerContinuationDigest([boxId, 'first-laptop-source', operationId]);
}

/** Where every other laptop keeps its employee's home, when they all agree: the `<stateRoot>` of
 * `<stateRoot>/employees/<employeeId>/home`. Undefined when any of them differs or none is given. */
export function firstLaptopStateRoot(homes: readonly { employeeId: string; source: string }[]): string | undefined {
  const roots = new Set<string>();
  for (const { employeeId, source } of homes) {
    const suffix = `/employees/${employeeId}/home`;
    if (posix.normalize(source) !== source || !source.endsWith(suffix)) return undefined;
    roots.add(source.slice(0, -suffix.length));
  }
  const [root] = roots;
  return roots.size === 1 && root && root.startsWith('/') ? root : undefined;
}

/** The record-shaped facts a source is built from, for an employee who has no record. */
export function firstLaptopBasis(employeeId: string, sessionId: string, stateRoot: string): ReprovisionBasis {
  return {
    employeeId,
    original: {
      home: {
        type: 'bind',
        source: `${stateRoot}/employees/${employeeId}/home`,
        destination: '/home/agent',
        readWrite: true,
      },
    },
    request: { sessionId },
  };
}

export class DockerFirstLaptop {
  readonly #flights = new Map<string, number>();
  constructor(private readonly deps: DockerFirstLaptopDeps) {
    if (!cid.test(deps.configuration.boxId)) throw Error('Fixed boxed namespace required');
  }

  /** The hire's request, written before the employee is published. */
  request(sessionId: string, owner: string | undefined): Promise<DockerFirstLaptopEntry> {
    return this.deps.journal.request(sessionId, owner, () => this.deps.runtimeCurrent());
  }

  flightActive(employeeId: string): boolean {
    return this.#flights.has(employeeId);
  }

  /** Whether the employee was hired into the laptop runtime and has no laptop of their own on record yet. From the
   * journal and the company store only; no Engine call. A journal that cannot be read says no. */
  pending(employeeId: string): boolean {
    const state = this.deps.company.store.snapshot(),
      employee = state.employees.find((value) => value.id === employeeId);
    if (!employee || this.#hasLaptop(employee, state)) return false;
    try {
      return this.deps.journal.entry(employee.sessionId) !== undefined;
    } catch {
      return false;
    }
  }

  #hasLaptop(employee: CompanyEmployee, state: CompanyState): boolean {
    return (
      !!employee.dockerBinding ||
      !!state.dockerEmployeeContinuations?.some((row) => row.employeeId === employee.id) ||
      !!state.retiredDockerEmployeeContinuations?.some((row) => row.employeeId === employee.id)
    );
  }

  /** Synchronous canonical facts; read again before and after every await. */
  #facts(employeeId: string, authority: DockerContinuationAuthority) {
    this.deps.runtimeCurrent();
    authority.require();
    const company = this.deps.company;
    if (company.store.publicationUnconfirmed) refuse('DOCKER_FIRST_LAPTOP_PUBLICATION_UNCONFIRMED');
    const state = company.store.snapshot(),
      rows = state.employees.filter((value) => value.id === employeeId),
      employee = rows[0];
    if (
      rows.length !== 1 ||
      !employee ||
      employee.owner !== authority.owner ||
      employee.bindingMigration ||
      state.employees.filter((value) => value.sessionId === employee.sessionId).length !== 1
    )
      return refuse('DOCKER_FIRST_LAPTOP_TARGET_CHANGED');
    if (employee.onVacation || employee.desiredRunning === false) refuse('DOCKER_FIRST_LAPTOP_EMPLOYEE_NOT_ELIGIBLE');
    if (ownerStopPending(employee.sessionId)) refuse('DOCKER_FIRST_LAPTOP_OWNER_STOP_PENDING');
    if (!company.employeeRecoveryAvailable(employeeId, employee.owner, state))
      refuse('DOCKER_FIRST_LAPTOP_RECOVERY_PENDING');
    // Never a second first laptop, and never one for an employee who has had a laptop: that one is rebuilt.
    if (this.#hasLaptop(employee, state)) refuse('DOCKER_FIRST_LAPTOP_LAPTOP_ON_RECORD');
    const saved = this.deps.sessions.saved(employee.sessionId);
    if (!saved || saved.id !== employee.sessionId || saved.owner !== employee.owner || saved.remote || saved.docker)
      refuse('DOCKER_FIRST_LAPTOP_SAVED_SESSION_REQUIRED');
    if (saved!.nativePlanRetiredBy !== undefined) refuse('DOCKER_FIRST_LAPTOP_SAVED_SESSION_REQUIRED');
    if (this.deps.sessions.live(employee.sessionId)?.inert === false) refuse('DOCKER_FIRST_LAPTOP_SESSION_ACTIVE');
    const entry = this.deps.journal.entry(employee.sessionId);
    if (!entry || entry.owner !== employee.owner) return refuse('DOCKER_FIRST_LAPTOP_NOT_REQUESTED');
    if (
      entry.plan &&
      (entry.plan.employeeId !== employeeId || entry.plan.sessionGeneration !== employee.sessionGeneration)
    )
      refuse('DOCKER_FIRST_LAPTOP_TARGET_CHANGED');
    return { employee, entry, state };
  }

  /** What the owner approved for the other employees of the company, reduced as the standing defaults are. */
  async #plan(employee: CompanyEmployee, state: CompanyState): Promise<DockerFirstLaptopPlan> {
    if (state.settings.find((row) => row.owner === employee.owner)?.supervisorStandingDefaults === false)
      refuse('DOCKER_FIRST_LAPTOP_STANDING_DEFAULTS_OFF');
    const others = new Set(
      state.employees
        .filter((value) => value.id !== employee.id && value.owner === employee.owner)
        .map((value) => value.id)
    );
    const homes = (state.dockerEmployeeContinuations ?? [])
      .filter((row) => others.has(row.employeeId))
      .map((row) => ({ employeeId: row.employeeId, source: row.original.home.source }));
    const stateRoot = firstLaptopStateRoot(homes);
    if (!stateRoot) refuse('DOCKER_FIRST_LAPTOP_NO_STORAGE_ROOT');
    const layouts = [...others].flatMap((id) => {
      const heads = reprovisionHeads(state.retiredDockerEmployeeContinuations, id);
      return heads.length === 1 ? [heads[0]!.template] : [];
    });
    const template = standingLayout(layouts);
    if (!template) return refuse('DOCKER_FIRST_LAPTOP_NO_STANDING_LAYOUT');
    const basis = firstLaptopBasis(employee.id, employee.sessionId, stateRoot!);
    reprovisionStorage(basis, template);
    const selected = employee.runtimeRecipe?.subscriptionProfile,
      mode = this.deps.sessions.saved(employee.sessionId)?.mode ?? 'claude';
    const account = reprovisionAccount(
      basis,
      selected ? { id: selected.id, provider: selected.provider, mode } : undefined,
      await this.deps.sessions.overrides(employee.sessionId),
      template,
      undefined
    );
    return {
      employeeId: employee.id,
      sessionGeneration: employee.sessionGeneration,
      stateRoot: stateRoot!,
      template,
      account,
    };
  }

  /** The source of the newly hired employee, made when it is missing. See the file comment. */
  async ensure(employeeId: string, authority: DockerContinuationAuthority): Promise<DockerFirstLaptopResult> {
    if (this.#flights.has(employeeId) || this.deps.busy(employeeId)) refuse('DOCKER_FIRST_LAPTOP_BUSY');
    this.#flights.set(employeeId, Date.now());
    try {
      // Before anything is made for the hire: the laptop image is one in which an agent can run.
      await this.deps.configuration.requireUsableWorkerImage?.();
      const facts = this.#facts(employeeId, authority);
      const current = () => {
        const again = this.#facts(employeeId, authority);
        if (again.entry.sessionId !== facts.entry.sessionId) refuse('DOCKER_FIRST_LAPTOP_TARGET_CHANGED');
      };
      let entry = facts.entry;
      if (!entry.plan) {
        const plan = await this.#plan(facts.employee, facts.state);
        current();
        entry = await this.deps.journal.advance(entry, { ...entry, plan }, current);
      }
      if (entry.source.phase === 'created') {
        const kept = await this.#kept(entry, current);
        if (kept) return kept;
        entry = await this.deps.journal.follow(entry, current);
      }
      return await this.#source(entry, facts.employee.name, current);
    } finally {
      this.#flights.delete(employeeId);
    }
  }

  /**
   * The office network of every hire the office abandoned, taken down (see the file comment). `allowed` is the
   * owner's switch for repairs, asked for the owner the hire was made for. Returns the hires whose bridge was
   * removed; a bridge that is absent, or a step that is refused, changes nothing and is asked again by the next call.
   */
  async releaseAbandoned(
    allowed: (owner: string | undefined) => boolean
  ): Promise<{ readonly employeeId: string; readonly owner?: string }[]> {
    const release = this.deps.command.releaseOfficeNetwork?.bind(this.deps.command);
    if (!release) return [];
    this.deps.runtimeCurrent();
    const removed: { employeeId: string; owner?: string }[] = [];
    for (const entry of this.deps.journal.planned()) {
      const employeeId = entry.plan!.employeeId;
      if (!allowed(entry.owner) || !this.#abandoned(entry) || this.#flights.has(employeeId)) continue;
      if (this.deps.busy(employeeId)) continue;
      this.#flights.set(employeeId, Date.now());
      try {
        const current = () => {
          this.deps.runtimeCurrent();
          if (!allowed(entry.owner) || !this.#abandoned(entry)) refuse('DOCKER_FIRST_LAPTOP_TARGET_CHANGED');
        };
        if ((await this.#sources(employeeId)).length) continue;
        current();
        const outcome = await release(employeeId, this.deps.configuration.deployment, current);
        if (outcome === 'removed')
          removed.push({ employeeId, ...(entry.owner === undefined ? {} : { owner: entry.owner }) });
      } catch {
        // Refused or unconfirmed: nothing was taken down that is not proved; the next call asks again.
      } finally {
        this.#flights.delete(employeeId);
      }
    }
    return removed;
  }

  /** The hire of this journal entry was abandoned before any laptop of the employee was made. From the records only. */
  #abandoned(entry: DockerFirstLaptopEntry): boolean {
    const state = this.deps.company.store.snapshot(),
      employeeId = entry.plan!.employeeId;
    if (state.employees.filter((value) => value.id === employeeId).length > 1) return false;
    if (
      state.dockerEmployeeContinuations?.some((row) => row.employeeId === employeeId) ||
      state.retiredDockerEmployeeContinuations?.some((row) => row.employeeId === employeeId)
    )
      return false;
    const employee = state.employees.find((value) => value.id === employeeId);
    if (!employee) return true;
    if (employee.dockerBinding || employee.sessionId !== entry.sessionId) return false;
    return employee.onVacation === true || employee.desiredRunning === false;
  }

  /** Containers labelled as this employee's laptop. Positive inventory only: a failed listing is unknown. */
  async #sources(employeeId: string): Promise<string[]> {
    let text: string;
    try {
      text = await this.deps.command.run([
        'container',
        'ls',
        '--all',
        '--no-trunc',
        '--filter',
        'label=reverie.employee=' + employeeId,
        '--filter',
        'label=reverie.worker=' + this.deps.configuration.deployment,
        '--format',
        '{{.ID}}',
      ]);
    } catch (cause) {
      return refuse('DOCKER_FIRST_LAPTOP_INVENTORY_UNCONFIRMED', cause);
    }
    const ids = text
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line !== '');
    if (ids.some((id) => !cid.test(id))) refuse('DOCKER_FIRST_LAPTOP_INVENTORY_UNCONFIRMED');
    return ids;
  }

  async #inspect(id: string): Promise<DockerEmployeeInspect> {
    const rows = z
      .array(DockerEmployeeInspect)
      .length(1)
      .parse(JSON.parse(await this.deps.command.run(['container', 'inspect', id])));
    if (rows[0]!.Id !== id) refuse('DOCKER_FIRST_LAPTOP_SOURCE_CHANGED');
    return rows[0]!;
  }

  #input(
    entry: DockerFirstLaptopEntry,
    plan: DockerFirstLaptopPlan,
    name: string,
    image: { imageId: string; path: string },
    network: string
  ): ReprovisionSourceInput {
    return {
      row: firstLaptopBasis(plan.employeeId, entry.sessionId, plan.stateRoot),
      sessionId: entry.sessionId,
      template: plan.template,
      operationId: entry.operationId,
      deployment: this.deps.configuration.deployment,
      employeeName: name,
      imageId: image.imageId,
      imagePath: image.path,
      network,
      apiUrl: this.deps.configuration.apiUrl,
      account: plan.account,
    };
  }

  /** Steps 1 to 4 of the file comment, for an operation whose source is not created yet. */
  async #source(
    initial: DockerFirstLaptopEntry,
    employeeName: string,
    current: () => void
  ): Promise<DockerFirstLaptopResult> {
    let entry = initial;
    const plan = entry.plan!,
      employeeId = plan.employeeId,
      name = firstLaptopSourceName(this.deps.configuration.boxId, entry.operationId);
    await this.#storage(plan, entry.operationId, current);
    const network = await this.#network(employeeId, current);
    let image: { imageId: string; path: string };
    if (entry.source.phase === 'issued') {
      const path = await reprovisionImagePath(this.deps.command, entry.source.imageId);
      current();
      if (!path) refuse('DOCKER_FIRST_LAPTOP_SOURCE_IMAGE_UNAVAILABLE');
      if (entry.source.network.name !== network.name) refuse('DOCKER_FIRST_LAPTOP_SOURCE_INTENT_CHANGED');
      image = { imageId: entry.source.imageId, path: path! };
    } else {
      image = await reprovisionImage(this.deps.command, this.deps.configuration);
      current();
    }
    const input = this.#input(entry, plan, employeeName, image, network.name),
      configuration = reprovisionSourceConfiguration(input),
      configurationDigest = dockerContinuationDigest(configuration);
    if (entry.source.phase === 'pending') {
      requireReprovisionEphemeralLayout(input);
      if ((await this.#sources(employeeId)).length) refuse('DOCKER_FIRST_LAPTOP_CONTAINERS_PRESENT');
      current();
      entry = await this.deps.journal.advance(
        entry,
        { ...entry, source: { phase: 'issued', name, imageId: image.imageId, network, configurationDigest } },
        current
      );
    } else if (entry.source.name !== name || entry.source.configurationDigest !== configurationDigest)
      refuse('DOCKER_FIRST_LAPTOP_SOURCE_INTENT_CHANGED');
    const seen = await this.#sources(employeeId);
    current();
    if (seen.length > 1) refuse('DOCKER_FIRST_LAPTOP_SOURCE_AMBIGUOUS');
    // The name is unique in the Engine, so a positively empty listing after an issued intent hides no success.
    if (!seen.length) await this.#beforeCreate(entry, plan, current);
    const id = seen[0] ?? (await this.deps.command.create(name, configuration, current));
    current();
    await this.#requireSource(id, name, configuration, entry, plan);
    current();
    if (entry.source.phase !== 'issued') refuse('DOCKER_FIRST_LAPTOP_JOURNAL_CHANGED');
    entry = await this.deps.journal.advance(
      entry,
      { ...entry, source: { ...entry.source, phase: 'created', containerId: id } },
      current
    );
    return { operationId: entry.operationId, sourceContainerId: id };
  }

  async #storage(plan: DockerFirstLaptopPlan, operationId: string, current: () => void): Promise<void> {
    if (!this.deps.command.prepareNewEmployeeStorage) return refuse('DOCKER_FIRST_LAPTOP_STORAGE_UNAVAILABLE');
    try {
      await this.deps.command.prepareNewEmployeeStorage(
        'reverie-boxed-home-prepare-' + operationId.replaceAll('-', ''),
        {
          imageId: this.deps.configuration.workerImageId,
          user: plan.template.user,
          employeesRoot: plan.stateRoot + '/employees',
          scratchRoot: plan.template.scratchRoot,
          employeeId: plan.employeeId,
        },
        current
      );
    } catch (cause) {
      if (cause instanceof DockerEmployeeContinuationError) throw cause;
      refuse('DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED', cause);
    }
    current();
  }

  async #network(employeeId: string, current: () => void): Promise<{ name: string; id: string }> {
    if (!this.deps.command.prepareOfficeNetwork) return refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNAVAILABLE');
    try {
      const network = await this.deps.command.prepareOfficeNetwork(
        employeeId,
        this.deps.configuration.deployment,
        current
      );
      current();
      return { name: network.name, id: network.id };
    } catch (cause) {
      if (cause instanceof DockerEmployeeContinuationError) throw cause;
      return refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED', cause);
    }
  }

  /** The worker image's store preparation and the seat folder, as a rebuild runs them before its creation. */
  async #beforeCreate(entry: DockerFirstLaptopEntry, plan: DockerFirstLaptopPlan, current: () => void): Promise<void> {
    if (!this.deps.command.prepareWorkerStore) return refuse('DOCKER_FIRST_LAPTOP_STORE_PREPARATION_UNAVAILABLE');
    const storage = reprovisionStorage(
      firstLaptopBasis(plan.employeeId, entry.sessionId, plan.stateRoot),
      plan.template
    );
    try {
      await this.deps.command.prepareWorkerStore(
        'reverie-boxed-nix-prepare-' + entry.operationId.replaceAll('-', ''),
        { imageId: this.deps.configuration.workerImageId, user: plan.template.user, nixSource: storage.nix },
        current
      );
    } catch (cause) {
      if (cause instanceof DockerEmployeeContinuationError) throw cause;
      refuse('DOCKER_FIRST_LAPTOP_STORE_PREPARATION_UNCONFIRMED', cause);
    }
    current();
    await prepareReprovisionSeat(
      {
        command: this.deps.command,
        workerImageId: this.deps.configuration.workerImageId,
        seatAccounts: this.deps.seatAccounts(),
        company: this.deps.company,
      },
      entry.operationId,
      plan.account,
      storage.home,
      plan.template,
      current
    );
  }

  /** The created container is exactly the configured source, and the continuation will accept it as one. */
  async #requireSource(
    id: string,
    name: string,
    configuration: Record<string, unknown>,
    entry: DockerFirstLaptopEntry,
    plan: DockerFirstLaptopPlan
  ): Promise<DockerEmployeeInspect> {
    const raw = await this.#inspect(id);
    requireReprovisionSource(raw, name, configuration);
    const original = boxedOriginal(
      raw,
      { employeeId: plan.employeeId, sessionId: entry.sessionId } as DockerContinuationSubject,
      this.deps.configuration.deployment
    );
    if (
      !isDeepStrictEqual(
        original.home,
        firstLaptopBasis(plan.employeeId, entry.sessionId, plan.stateRoot).original.home
      )
    )
      refuse('DOCKER_FIRST_LAPTOP_SOURCE_CHANGED');
    return raw;
  }

  /**
   * A created source that is still there and still made from an accepted image: the result, read again. One that
   * the Engine positively lists as gone, or one made for an image the office no longer accepts and never started
   * (that one is removed first, under the same proof as a rebuild's), is followed by a new operation: undefined.
   */
  async #kept(entry: DockerFirstLaptopEntry, current: () => void): Promise<DockerFirstLaptopResult | undefined> {
    if (entry.source.phase !== 'created') return undefined;
    const source = entry.source,
      plan = entry.plan!,
      seen = await this.#sources(plan.employeeId);
    current();
    if (seen.length > 1) refuse('DOCKER_FIRST_LAPTOP_SOURCE_AMBIGUOUS');
    if (!seen.length) return undefined;
    if (seen[0] !== source.containerId) return refuse('DOCKER_FIRST_LAPTOP_SOURCE_CHANGED');
    const raw = await this.#inspect(source.containerId);
    current();
    const accepted = [this.deps.configuration.workerImageId, ...this.deps.configuration.sourceImageIds];
    if (accepted.includes(raw.Image)) return { operationId: entry.operationId, sourceContainerId: source.containerId };
    if (!this.deps.command.removeCreatedSource) return refuse('DOCKER_FIRST_LAPTOP_SOURCE_IMAGE_OUTDATED');
    await this.deps.command.removeCreatedSource(source.name, source.containerId, current);
    current();
    if ((await this.#sources(plan.employeeId)).length) refuse('DOCKER_FIRST_LAPTOP_REMOVAL_UNCONFIRMED');
    return undefined;
  }
}
