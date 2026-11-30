/**
 * @fileoverview The Engine side of the model container (office-model-container.ts), through the office's own
 * packaged Engine port: the office's own container as the mount table names it, and the one model container under
 * its fixed name. Every effect is on that container alone. Stops give it its grace period; removals take no force
 * and no volumes, and come only after a stop that the Engine confirmed.
 */
import { readFileSync } from 'node:fs';
import { z } from 'zod';
import type { PackagedDockerEngineCommand } from './docker-engine-command.js';
import { dockerGpuRefusal } from './docker-worker-gpu-availability.js';
import { orderLocalModel } from './local-model-server.js';
import { ownContainerId } from './office-self-restart.js';
import {
  OfficeModelContainer,
  officeModelSettings,
  type ModelContainerRow,
  type OfficeModelContainerAuditEntry,
  type OfficeSelf,
} from './office-model-container.js';

const cid = /^[a-f0-9]{64}$/;

const Inspected = z
  .array(
    z
      .object({
        Id: z.string().regex(cid),
        Name: z.string(),
        Image: z.string(),
        Config: z
          .object({
            User: z.string().optional(),
            Entrypoint: z.array(z.string()).nullable().optional(),
            Labels: z.record(z.string(), z.string()).nullable().optional(),
          })
          .passthrough(),
        State: z
          .object({ Running: z.boolean(), ExitCode: z.number().int().optional(), Error: z.string().optional() })
          .passthrough(),
        Mounts: z
          .array(
            z.object({ Type: z.string(), Source: z.string(), Destination: z.string(), RW: z.boolean() }).passthrough()
          )
          .nullable()
          .optional(),
      })
      .passthrough()
  )
  .length(1);
type Inspected = z.infer<typeof Inspected>[number];

type Engine = Pick<PackagedDockerEngineCommand, 'run' | 'createOfficeModel'>;

async function inspect(engine: Engine, id: string): Promise<Inspected> {
  const [row] = Inspected.parse(JSON.parse(await engine.run(['container', 'inspect', id])));
  return row!;
}

/** The office's own container: the one the mount table names, as the Engine describes it. */
export async function officeSelf(engine: Engine, mountinfo: string): Promise<OfficeSelf> {
  const id = ownContainerId(mountinfo);
  if (!id) throw Error('the office cannot tell which container it runs in');
  const row = await inspect(engine, id);
  if (row.Id !== id || !row.Name.startsWith('/')) throw Error('the Engine describes another container');
  return {
    name: row.Name.slice(1),
    image: row.Image,
    user: row.Config.User ?? '',
    entrypoint: row.Config.Entrypoint ?? [],
    mounts: row.Mounts ?? [],
  };
}

/** The container under exactly that name, or null when there is none. */
export async function findContainer(engine: Engine, name: string): Promise<ModelContainerRow | null> {
  const listed = (
    await engine.run([
      'container',
      'ls',
      '--all',
      '--no-trunc',
      '--filter',
      'name=^/' + name + '$',
      '--format',
      '{{.ID}}',
    ])
  )
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line !== '');
  if (listed.length === 0) return null;
  if (listed.length > 1 || !cid.test(listed[0]!)) throw Error('the Engine lists more than one container under ' + name);
  const row = await inspect(engine, listed[0]!);
  if (row.Name !== '/' + name) throw Error('the Engine describes another container than ' + name);
  return {
    id: row.Id,
    labels: row.Config.Labels ?? {},
    running: row.State.Running,
    exitCode: row.State.ExitCode ?? 0,
    error: row.State.Error ?? '',
  };
}

export interface OfficeModelContainerSources {
  log(line: string): void;
  audit(entry: OfficeModelContainerAuditEntry): void;
}

/** The model container of this office, or nothing where its model server does not run in one. */
export function officeModelContainer(
  engine: Engine,
  sources: OfficeModelContainerSources,
  env: NodeJS.ProcessEnv = process.env
): OfficeModelContainer | undefined {
  const settings = officeModelSettings(env);
  if (!settings) return undefined;
  return new OfficeModelContainer(settings, {
    self: () => officeSelf(engine, readFileSync('/proc/self/mountinfo', 'utf8')),
    find: (name) => findContainer(engine, name),
    create: (name, configuration) => engine.createOfficeModel(name, configuration),
    start: async (id) => void (await engine.run(['container', 'start', id])),
    stop: async (id) => void (await engine.run(['container', 'stop', '--time', '20', id])),
    remove: async (id) => void (await engine.run(['container', 'rm', id])),
    idle: async () => {
      try {
        return (await orderLocalModel(settings.control, 'status')).connections === 0;
      } catch {
        return true;
      }
    },
    gpuRefusal: dockerGpuRefusal,
    now: Date.now,
    log: sources.log,
    audit: sources.audit,
  });
}
