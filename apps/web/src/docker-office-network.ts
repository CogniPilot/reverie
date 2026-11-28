/**
 * The per-employee office network of a first laptop.
 *
 * Every laptop has exactly one network: a bridge of its own, on which the only other member is the office, reachable
 * there under the office's deployment name. That is how the laptop reaches the office API and nothing else of the
 * office's: two laptops never share a bridge. The bridges of the employees who were in the office before the laptop
 * runtime were made outside this repository, when those laptops were first set up. The deployment tooling never
 * makes one; it only checks each bridge it finds and carries it across an office update (crates/reverie-deployment,
 * `networks/worker.rs`), and it accepts a bridge the office gained while it ran only in exactly this form:
 *
 * - named `reverie-boxed-api-<employee id without dashes>`, labelled `reverie.boxed.employee=<employee id>`;
 * - a plain local bridge, as the others are;
 * - the office attached under its deployment name as its only alias, and later the employee's one laptop.
 *
 * So the office makes the bridge of a newly hired employee itself, through its own Engine port, in that form and in
 * no other. Nothing about the isolation changes: the bridge is the employee's alone, the laptop is attached to it
 * and to nothing else (the laptop's own configuration says so), and the office joins it as it joins every other one.
 *
 * Each step is settled by reading the Engine: a bridge that exists is used as it is when it is exactly this one, and
 * refused otherwise; an office that is already attached is not attached again. A bridge with any member other than
 * the office is refused, because a first laptop is made only before the employee has any laptop.
 */
import { z } from 'zod';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { ownContainerId } from './office-self-restart.js';

const cid = /^[a-f0-9]{64}$/;
const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const DEPLOYMENT = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,99}$/;
export const OFFICE_NETWORK_EMPLOYEE_LABEL = 'reverie.boxed.employee';

function refuse(code: string, cause?: unknown): never {
  throw new DockerEmployeeContinuationError(code, 409, cause === undefined ? undefined : { cause });
}

/** The one bridge name of an employee's office network. */
export function officeNetworkName(employeeId: string): string {
  if (!uuid.test(employeeId)) throw Error('Canonical employee ID required');
  return 'reverie-boxed-api-' + employeeId.replaceAll('-', '');
}

const Inspected = z
  .array(
    z
      .object({
        Id: z.string().regex(cid),
        Name: z.string(),
        Driver: z.string(),
        Scope: z.string(),
        Internal: z.boolean(),
        Ingress: z.boolean().optional(),
        ConfigOnly: z.boolean().optional(),
        Labels: z.record(z.string(), z.string()).nullable(),
        Containers: z.record(z.string(), z.object({ Name: z.string().optional() }).passthrough()).nullable(),
      })
      .passthrough()
  )
  .length(1);

export interface OfficeNetwork {
  readonly name: string;
  readonly id: string;
}

/**
 * The office's own container: the one this process runs in, as the mount table names it, which the Engine must
 * describe under the deployment name. Anything else is unconfirmed: the office never attaches another container.
 */
export async function officeContainer(
  command: Pick<DockerEngineCommand, 'run'>,
  deployment: string,
  mountinfo: string
): Promise<string> {
  const id = ownContainerId(mountinfo);
  if (!id || !DEPLOYMENT.test(deployment)) return refuse('DOCKER_FIRST_LAPTOP_OFFICE_UNCONFIRMED');
  let answer: string;
  try {
    answer = await command.run(['container', 'inspect', '--format', '{{.Id}} {{.Name}}', id]);
  } catch (cause) {
    return refuse('DOCKER_FIRST_LAPTOP_OFFICE_UNCONFIRMED', cause);
  }
  if (answer.trim() !== `${id} /${deployment}`) return refuse('DOCKER_FIRST_LAPTOP_OFFICE_UNCONFIRMED');
  return id;
}

async function listed(command: Pick<DockerEngineCommand, 'run'>, name: string): Promise<string[]> {
  let text: string;
  try {
    text = await command.run([
      'network',
      'ls',
      '--no-trunc',
      '--filter',
      'name=' + name,
      '--format',
      '{{.ID}} {{.Name}}',
    ]);
  } catch (cause) {
    return refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED', cause);
  }
  // The name filter matches parts of names; only the exact name counts.
  const rows = text
    .split('\n')
    .map((line) => line.trim().split(' '))
    .filter((parts) => parts.length === 2 && parts[1] === name);
  if (rows.some(([id]) => !cid.test(id!)) || rows.length > 1) refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED');
  return rows.map(([id]) => id!);
}

/** The bridge as the Engine describes it, and its members; refused unless it is exactly this employee's bridge. */
async function inspected(
  command: Pick<DockerEngineCommand, 'run'>,
  id: string,
  name: string,
  employeeId: string
): Promise<string[]> {
  let rows: z.infer<typeof Inspected>;
  try {
    rows = Inspected.parse(JSON.parse(await command.run(['network', 'inspect', id])));
  } catch (cause) {
    return refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED', cause);
  }
  const row = rows[0]!,
    labels = row.Labels ?? {};
  if (
    row.Id !== id ||
    row.Name !== name ||
    row.Driver !== 'bridge' ||
    row.Scope !== 'local' ||
    row.Internal ||
    row.Ingress === true ||
    row.ConfigOnly === true ||
    Object.keys(labels).length !== 1 ||
    labels[OFFICE_NETWORK_EMPLOYEE_LABEL] !== employeeId
  )
    refuse('DOCKER_FIRST_LAPTOP_NETWORK_FOREIGN');
  return Object.keys(row.Containers ?? {});
}

/**
 * The employee's office network, made and joined by the office when it is missing. `office` is the office's own
 * container ID (`officeContainer`). The answer is the bridge with the office as its one member.
 */
export async function prepareOfficeNetwork(
  command: Pick<DockerEngineCommand, 'run'>,
  input: { readonly employeeId: string; readonly deployment: string; readonly office: string },
  requireCurrent: () => void
): Promise<OfficeNetwork> {
  const name = officeNetworkName(input.employeeId);
  if (!DEPLOYMENT.test(input.deployment) || !cid.test(input.office)) throw Error('Fixed office network input required');
  requireCurrent();
  let id = (await listed(command, name))[0];
  if (!id) {
    requireCurrent();
    try {
      await command.run([
        'network',
        'create',
        '--driver',
        'bridge',
        '--label',
        `${OFFICE_NETWORK_EMPLOYEE_LABEL}=${input.employeeId}`,
        '--opt',
        'com.docker.network.bridge.enable_icc=true',
        name,
      ]);
    } catch {
      // A reply that was lost is settled by the listing below; a refusal lists nothing.
    }
    requireCurrent();
    id = (await listed(command, name))[0];
    if (!id) return refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED');
  }
  let members = await inspected(command, id, name, input.employeeId);
  if (members.some((member) => member !== input.office)) refuse('DOCKER_FIRST_LAPTOP_NETWORK_OCCUPIED');
  if (!members.length) {
    requireCurrent();
    try {
      await command.run(['network', 'connect', '--alias', input.deployment, id, input.office]);
    } catch {
      // Settled by the read below, as the creation is.
    }
    requireCurrent();
    members = await inspected(command, id, name, input.employeeId);
  }
  if (members.length !== 1 || members[0] !== input.office) refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED');
  await requireOfficeAlias(command, input.office, name, id, input.deployment);
  return { name, id };
}

const Endpoints = z.record(
  z.string(),
  z.object({ NetworkID: z.string().optional(), Aliases: z.array(z.string()).nullable().optional() }).passthrough()
);

/** The laptop finds the office by its deployment name; the deployment tooling accepts only that one alias. */
async function requireOfficeAlias(
  command: Pick<DockerEngineCommand, 'run'>,
  office: string,
  name: string,
  id: string,
  deployment: string
): Promise<void> {
  let endpoints: z.infer<typeof Endpoints>;
  try {
    endpoints = Endpoints.parse(
      JSON.parse(await command.run(['container', 'inspect', '--format', '{{json .NetworkSettings.Networks}}', office]))
    );
  } catch (cause) {
    return refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED', cause);
  }
  const endpoint = endpoints[name];
  if (!endpoint || endpoint.NetworkID !== id || JSON.stringify(endpoint.Aliases ?? []) !== JSON.stringify([deployment]))
    refuse('DOCKER_FIRST_LAPTOP_NETWORK_ALIAS_CHANGED');
}

/** Every container the Engine has attached to the bridge, stopped ones included: `network inspect` lists only running
 * members, and a stopped laptop keeps its endpoint configuration. Positive inventory only. */
async function attached(command: Pick<DockerEngineCommand, 'run'>, id: string): Promise<string[]> {
  let text: string;
  try {
    text = await command.run([
      'container',
      'ls',
      '--all',
      '--no-trunc',
      '--filter',
      'network=' + id,
      '--format',
      '{{.ID}}',
    ]);
  } catch (cause) {
    return refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED', cause);
  }
  const ids = text
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line !== '');
  if (ids.some((value) => !cid.test(value))) refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED');
  return ids;
}

/**
 * The office network of a hire the office abandoned, taken down again: the office leaves it, then it is removed.
 * Only exactly the bridge `prepareOfficeNetwork` makes for this employee (its name, its one label, a plain local
 * bridge), and only while no container but the office is attached to it in any state; anything else is refused and
 * nothing is changed. Never by force. The caller proves that the hire was abandoned and that the employee never had a
 * laptop. Each step is settled by reading the Engine again. `absent` when there was no such bridge.
 */
export async function releaseOfficeNetwork(
  command: Pick<DockerEngineCommand, 'run'>,
  input: { readonly employeeId: string; readonly office: string },
  requireCurrent: () => void
): Promise<'removed' | 'absent'> {
  const name = officeNetworkName(input.employeeId);
  if (!cid.test(input.office)) throw Error('Fixed office network input required');
  requireCurrent();
  const id = (await listed(command, name))[0];
  if (!id) return 'absent';
  const alone = async () => {
    const members = await inspected(command, id, name, input.employeeId),
      all = await attached(command, id);
    if ([...members, ...all].some((member) => member !== input.office)) refuse('DOCKER_FIRST_LAPTOP_NETWORK_OCCUPIED');
    return members.length > 0 || all.length > 0;
  };
  if (await alone()) {
    requireCurrent();
    try {
      await command.run(['network', 'disconnect', id, input.office]);
    } catch {
      // Settled by the read below.
    }
    if (await alone()) refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED');
  }
  requireCurrent();
  try {
    await command.run(['network', 'rm', id]);
  } catch {
    // Settled by the listing below.
  }
  if ((await listed(command, name)).length) refuse('DOCKER_FIRST_LAPTOP_NETWORK_UNCONFIRMED');
  return 'removed';
}
