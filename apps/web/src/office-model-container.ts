/**
 * @fileoverview The model container: the office's local model server and GPU telemetry in a container of their own.
 *
 * Docker refuses to start a container whose GPU (CDI) device it cannot resolve. So that this never keeps the office
 * itself down, an office whose deployment sets `REVERIE_MODEL_CONTAINER_GPU` requests no GPU: its llama.cpp server
 * and GPU telemetry run in the model container, which requests that GPU, and which the office makes, starts and
 * supervises through the same Engine port it uses for laptops (docs/container-gpu.md). A GPU fault is then only a
 * model container that the Engine refuses to start: the office shows the model and the GPU as unavailable with the
 * reason, and tries again later.
 *
 * - **What it is.** Made from the office's own image (it carries llama.cpp and the GPU publisher), as the office's own
 *   user, running `reverie-container-runtime --model-only`. It holds the GPU device request, the office's model
 *   folders read-only, the office's API key file read-only, and the one private directory it shares with the office
 *   (`REVERIE_MODEL_SHARED_DIR`, never mounted into a laptop). No network, no capabilities, a read-only root, no
 *   company data and no other credential. Its name is the office's own with `-model` added, and its labels name the
 *   office and the digest of this definition.
 * - **Kept running.** The office keeps the model container running whether or not the model is loaded. Loaded or not
 *   is the server's business inside it (local-model-on-demand.ts); a running container without the server uses no GPU
 *   memory, keeps GPU telemetry for the status bar, and loads the model for a request without waiting for the office.
 *   The office leaves it running when it stops itself, so that a restarted office finds the model still loaded; the
 *   model container unloads by itself once no office has spoken to it for 15 minutes.
 * - **Supervised.** Missing, it is made; stopped, it is started. A start the Engine refuses, or a model container that
 *   exits, is tried again after 10 seconds, doubling up to 10 minutes, and from 10 seconds again once it has run for
 *   10 minutes. This never ends, and never touches the office or a laptop.
 * - **Replaced.** One made from another definition (the office was updated to another image, or the deployment
 *   selected another GPU) is replaced once its server has no open request: stopped, removed and made again. A container
 *   under that name that the office did not make is never touched.
 *
 * Pure DATA and a small state machine; the Engine adapter is docker-office-model-container.ts.
 */
import { createHash } from 'node:crypto';
import { DockerWorkerGpu } from './docker-worker-gpu.js';

/** The model container's purpose label, and the labels that tie it to its office and its definition. */
export const OFFICE_MODEL_PURPOSE = 'office-model-v1';
export const OFFICE_MODEL_OFFICE_LABEL = 'reverie.office.model.office';
export const OFFICE_MODEL_DEFINITION_LABEL = 'reverie.office.model.definition';
/** Where the model container sees the shared directory and the office's key. */
export const MODEL_SHARED_TARGET = '/run/reverie-model-shared';
export const MODEL_KEY_TARGET = '/run/reverie-model-key/api-key';

const SECOND = 1000;
/** The wait after the first failure. Each further failure doubles it. */
export const MODEL_CONTAINER_RETRY_FIRST_MS = 10 * SECOND;
/** The longest wait between two attempts. */
export const MODEL_CONTAINER_RETRY_LONGEST_MS = 10 * 60 * SECOND;
/** A model container that has run this long has recovered: the next failure waits the first wait again. */
export const MODEL_CONTAINER_STABLE_MS = 10 * 60 * SECOND;

const DEPLOYMENT = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,99}$/;
const RUNTIME =
  /^\/nix\/store\/[0-9abcdfghijklmnpqrsvwxyz]{32}-reverie-container-runtime-\d+\.\d+\.\d+\/bin\/reverie-container-runtime$/;
/** The model's own settings, passed on as the office was given them. */
const MODEL_SETTINGS = [
  'REVERIE_LOCAL_MODEL',
  'REVERIE_LOCAL_MODEL_ALIAS',
  'REVERIE_LOCAL_MODEL_CONTEXT',
  'REVERIE_LOCAL_MODEL_MMPROJ',
  'REVERIE_LOCAL_MODEL_IMAGE_MAX_TOKENS',
  'REVERIE_LOCAL_MODEL_SAMPLING_PROFILE',
  'REVERIE_LOCAL_MODEL_CACHE_TYPE',
  'REVERIE_LOCAL_MODEL_GPU_LAYERS',
  'REVERIE_LOCAL_MODEL_PORT',
  'REVERIE_GPU_TELEMETRY_STALE_SECONDS',
] as const;

export interface OfficeMount {
  readonly Type: string;
  readonly Source: string;
  readonly Destination: string;
  readonly RW: boolean;
}

/** The office's own container, as the Engine describes it. */
export interface OfficeSelf {
  /** The deployment name: the office container's name without its slash. */
  readonly name: string;
  readonly image: string;
  readonly user: string;
  readonly entrypoint: readonly string[];
  readonly mounts: readonly OfficeMount[];
}

/** What this office was told about its model container. */
export interface OfficeModelSettings {
  readonly gpu: string;
  /** The shared directory and the key, as the office sees them. */
  readonly shared: string;
  readonly key: string;
  readonly model: Readonly<Record<string, string>>;
  /** The office's control socket of the model container's server. */
  readonly control: string;
}

/** The settings of an office whose model server runs in the model container, or undefined for any other office. */
export function officeModelSettings(env: NodeJS.ProcessEnv = process.env): OfficeModelSettings | undefined {
  const value = (name: string) => env[name]?.trim() || undefined;
  const gpu = value('REVERIE_MODEL_CONTAINER_GPU'),
    shared = value('REVERIE_MODEL_SHARED_DIR'),
    control = value('REVERIE_MODEL_CONTROL_SOCKET'),
    weights = value('REVERIE_LOCAL_MODEL');
  if (!gpu || !shared?.startsWith('/') || !control?.startsWith('/') || !weights) return undefined;
  const data = value('REVERIE_DATA') ?? '/instances/default';
  const model: Record<string, string> = {};
  for (const name of MODEL_SETTINGS) {
    const setting = value(name);
    if (setting !== undefined) model[name] = setting;
  }
  return { gpu, shared, control, key: value('REVERIE_LOCAL_MODEL_KEY_FILE') ?? data + '/runtime/model/api-key', model };
}

export type OfficeModelDefinition =
  | {
      readonly name: string;
      readonly digest: string;
      readonly configuration: Readonly<Record<string, unknown>>;
    }
  | { readonly refused: string };

function normalized(path: string): boolean {
  return (
    path.startsWith('/') &&
    // eslint-disable-next-line no-control-regex
    !/[\u0000-\u001f\u007f,]/.test(path) &&
    !path.split('/').some((p) => p === '..' || p === '.')
  );
}

/** The office's bind mount that holds `path`, the deepest one, and where `path` is on the host. */
function onHost(path: string, mounts: readonly OfficeMount[]): { mount: OfficeMount; source: string } | undefined {
  if (!normalized(path)) return undefined;
  const holding = mounts
    .filter((m) => m.Type === 'bind' && normalized(m.Source) && normalized(m.Destination))
    .filter((m) => path === m.Destination || path.startsWith(m.Destination.replace(/\/$/, '') + '/'))
    .sort((a, b) => b.Destination.length - a.Destination.length)[0];
  if (!holding) return undefined;
  return {
    mount: holding,
    source: holding.Source.replace(/\/$/, '') + path.slice(holding.Destination.replace(/\/$/, '').length),
  };
}

function bind(source: string, target: string, readOnly: boolean) {
  return { Type: 'bind', Source: source, Target: target, ReadOnly: readOnly, BindOptions: { Propagation: 'rprivate' } };
}

/** The office's model folders, read-only, at the same paths the model's settings name. */
function modelMounts(settings: OfficeModelSettings, self: OfficeSelf): ReturnType<typeof bind>[] | string {
  const inputs = [settings.model.REVERIE_LOCAL_MODEL, settings.model.REVERIE_LOCAL_MODEL_MMPROJ].filter(
    (path): path is string => path !== undefined
  );
  const mounts = new Map<string, ReturnType<typeof bind>>();
  for (const input of inputs) {
    const found = onHost(input, self.mounts);
    if (!found) return `the model file ${input} is on no folder of the office that the model container could be given`;
    mounts.set(found.mount.Destination, bind(found.mount.Source, found.mount.Destination, true));
  }
  return [...mounts.values()];
}

/**
 * The model container as this office makes it, or why it cannot be made. Nothing about it comes from a request: the
 * image, user, runtime and folders are the office's own, and the GPU is the one its deployment selected.
 */
export function officeModelDefinition(self: OfficeSelf, settings: OfficeModelSettings): OfficeModelDefinition {
  if (!DEPLOYMENT.test(self.name))
    return { refused: 'the office container has no name the model container can follow' };
  // The same one NVIDIA device form the laptops' GPU profile accepts.
  if (!DockerWorkerGpu.shape.device.safeParse(settings.gpu).success)
    return { refused: 'the deployment names no valid GPU device for the model container' };
  const [tini, group, signals, end, runtime, start] = self.entrypoint;
  if (
    self.entrypoint.length !== 6 ||
    tini !== '/bin/tini' ||
    group !== '-g' ||
    signals !== '-s' ||
    end !== '--' ||
    !RUNTIME.test(runtime ?? '') ||
    start !== '/usr/local/bin/reverie-start'
  )
    return { refused: 'the office image has no container runtime that can run the model container' };
  const shared = onHost(settings.shared, self.mounts),
    key = onHost(settings.key, self.mounts);
  if (!shared || !shared.mount.RW)
    return { refused: 'the shared model directory is on no writable folder of the office' };
  if (!key) return { refused: 'the model API key is on no folder of the office' };
  const models = modelMounts(settings, self);
  if (typeof models === 'string') return { refused: models };
  const name = self.name + '-model';
  const configuration = {
    Image: self.image,
    User: self.user,
    Entrypoint: [tini, group, signals, end, runtime, '--model-only'],
    Cmd: [],
    Env: [
      ...Object.entries(settings.model).map(([k, v]) => `${k}=${v}`),
      'REVERIE_LOCAL_MODEL_KEY_FILE=' + MODEL_KEY_TARGET,
      'REVERIE_MODEL_SHARED_DIR=' + MODEL_SHARED_TARGET,
      'TMPDIR=/tmp',
    ].sort(),
    Labels: { 'org.reverie.purpose': OFFICE_MODEL_PURPOSE, [OFFICE_MODEL_OFFICE_LABEL]: self.name },
    NetworkDisabled: true,
    StopTimeout: 20,
    HostConfig: {
      DeviceRequests: [{ Driver: 'cdi', Count: 0, DeviceIDs: [settings.gpu], Capabilities: null, Options: null }],
      Mounts: [...models, bind(key.source, MODEL_KEY_TARGET, true), bind(shared.source, MODEL_SHARED_TARGET, false)],
      NetworkMode: 'none',
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges:true'],
      IpcMode: 'private',
      PidsLimit: 512,
      Tmpfs: { '/tmp': 'rw,nosuid,nodev,size=67108864,mode=1777' },
      RestartPolicy: { Name: 'no' },
    },
  };
  const digest = createHash('sha256').update(JSON.stringify(configuration)).digest('hex');
  return {
    name,
    digest,
    configuration: { ...configuration, Labels: { ...configuration.Labels, [OFFICE_MODEL_DEFINITION_LABEL]: digest } },
  };
}

/** The model container as the Engine shows it. */
export interface ModelContainerRow {
  readonly id: string;
  readonly labels: Readonly<Record<string, string>>;
  readonly running: boolean;
  readonly exitCode: number;
  /** The Engine's own words for its last failed start, if any. */
  readonly error: string;
}

export interface OfficeModelContainerPorts {
  self(): Promise<OfficeSelf>;
  /** The container under that name, or null when there is none. */
  find(name: string): Promise<ModelContainerRow | null>;
  create(name: string, configuration: Readonly<Record<string, unknown>>): Promise<string>;
  start(id: string): Promise<void>;
  stop(id: string): Promise<void>;
  remove(id: string): Promise<void>;
  /** The model server inside has no open request, or cannot be asked. */
  idle(): Promise<boolean>;
  /** Why a start was refused, in plain words, when the Engine's words say it was the GPU. */
  gpuRefusal(text: string): string | undefined;
  now(): number;
  log(line: string): void;
  audit(entry: OfficeModelContainerAuditEntry): void;
}

export interface OfficeModelContainerAuditEntry {
  readonly admin: 'office';
  readonly action: 'model_container_create' | 'model_container_start' | 'model_container_replace';
  readonly target: string;
  readonly detail: Record<string, unknown>;
}

export type OfficeModelContainerView =
  | { readonly state: 'running'; readonly name: string }
  | {
      readonly state: 'unavailable';
      readonly reason: string;
      readonly failures: number;
      readonly nextTryAt: number;
    };

/** One sentence for the GPU readout while the model container that holds the GPU is not running. */
export function modelContainerDown(view: OfficeModelContainerView | undefined): string | undefined {
  if (view?.state !== 'unavailable') return undefined;
  const at = new Date(view.nextTryAt).toISOString().slice(11, 19) + ' UTC';
  return `the model container that holds the GPU is not running (${view.reason}); the office tries it again at ${at}`;
}

function message(error: unknown): string {
  const text = error instanceof Error ? error.message : String(error);
  // eslint-disable-next-line no-control-regex
  const line = text.replace(/[\u0000-\u001f\u007f]+/g, ' ').trim();
  return line.length > 300 ? line.slice(0, 299) + '…' : line;
}

/** A step that failed for a reason the owner is shown. */
class Unavailable extends Error {}

export class OfficeModelContainer {
  #self?: OfficeSelf;
  #failures = 0;
  #nextTryAt = 0;
  #reason?: string;
  /** When this process last started the model container, while it is believed to run. */
  #startedAt?: number;

  constructor(
    private readonly settings: OfficeModelSettings,
    private readonly ports: OfficeModelContainerPorts
  ) {}

  /** The last outcome, without asking the Engine. */
  view(): OfficeModelContainerView | undefined {
    if (this.#reason !== undefined)
      return { state: 'unavailable', reason: this.#reason, failures: this.#failures, nextTryAt: this.#nextTryAt };
    return this.#startedAt !== undefined && this.#self
      ? { state: 'running', name: this.#self.name + '-model' }
      : undefined;
  }

  /** Makes sure the model container runs, unless a failure's wait has not passed yet. One call at a time. */
  async ensure(): Promise<OfficeModelContainerView> {
    if (this.#reason !== undefined && this.ports.now() < this.#nextTryAt) return this.view()!;
    try {
      const name = await this.#attempt();
      this.#reason = undefined;
      if (this.#startedAt !== undefined && this.ports.now() - this.#startedAt >= MODEL_CONTAINER_STABLE_MS)
        this.#failures = 0;
      return { state: 'running', name };
    } catch (error) {
      return this.#failed(
        error instanceof Unavailable ? error.message : 'the container engine could not be asked: ' + message(error)
      );
    }
  }

  async #attempt(): Promise<string> {
    const self = (this.#self ??= await this.ports.self());
    const definition = officeModelDefinition(self, this.settings);
    if ('refused' in definition) throw new Unavailable(definition.refused);
    let row = await this.ports.find(definition.name);
    if (
      row &&
      (row.labels['org.reverie.purpose'] !== OFFICE_MODEL_PURPOSE ||
        row.labels[OFFICE_MODEL_OFFICE_LABEL] !== self.name)
    )
      throw new Unavailable(`a container named ${definition.name} that the office did not make is in the way`);
    if (row && row.labels[OFFICE_MODEL_DEFINITION_LABEL] !== definition.digest) {
      // The older one serves until no request is open on it.
      if (row.running && !(await this.ports.idle())) {
        this.#startedAt ??= this.ports.now();
        return definition.name;
      }
      row = await this.#replace(row, definition.name);
    }
    if (!row) row = await this.#create(definition.name, definition.configuration);
    if (row.running) {
      this.#startedAt ??= this.ports.now();
      return definition.name;
    }
    if (this.#startedAt !== undefined) {
      this.#startedAt = undefined;
      throw new Unavailable(
        `the model container exited (status ${row.exitCode})${row.error ? ': ' + message(row.error) : ''}`
      );
    }
    await this.#start(row.id, definition.name);
    return definition.name;
  }

  async #replace(row: ModelContainerRow, name: string): Promise<null> {
    if (row.running) await this.ports.stop(row.id);
    await this.ports.remove(row.id);
    this.#startedAt = undefined;
    this.ports.log(`[model-container] replaced ${name}: it was made from another definition`);
    this.ports.audit({
      admin: 'office',
      action: 'model_container_replace',
      target: name,
      detail: { previous: row.id },
    });
    return null;
  }

  async #create(name: string, configuration: Readonly<Record<string, unknown>>): Promise<ModelContainerRow> {
    const id = await this.ports.create(name, configuration);
    this.ports.audit({ admin: 'office', action: 'model_container_create', target: name, detail: { id } });
    return { id, labels: {}, running: false, exitCode: 0, error: '' };
  }

  async #start(id: string, name: string): Promise<void> {
    try {
      await this.ports.start(id);
    } catch (error) {
      const gpu = this.ports.gpuRefusal(message(error));
      throw new Unavailable(
        gpu ? 'the GPU is unavailable: ' + gpu : 'the container engine did not start it: ' + message(error)
      );
    }
    this.#startedAt = this.ports.now();
    this.ports.log(`[model-container] started ${name}`);
    this.ports.audit({ admin: 'office', action: 'model_container_start', target: name, detail: { id } });
  }

  #failed(reason: string): OfficeModelContainerView {
    const now = this.ports.now();
    this.#failures += 1;
    const wait = Math.min(
      MODEL_CONTAINER_RETRY_FIRST_MS * 2 ** Math.min(this.#failures - 1, 16),
      MODEL_CONTAINER_RETRY_LONGEST_MS
    );
    this.#nextTryAt = now + wait;
    if (reason !== this.#reason)
      this.ports.log(`[model-container] unavailable: ${reason}; tried again in ${Math.round(wait / 1000)}s`);
    this.#reason = reason;
    return this.view()!;
  }
}
