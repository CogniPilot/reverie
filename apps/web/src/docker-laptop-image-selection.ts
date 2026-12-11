/**
 * @fileoverview Which image this office makes laptops from, decided so that no laptop is made from an image in which
 * no agent can run.
 *
 * The office image names one laptop image (`workerImageId` in its runtime configuration). On 2026-12-10 an office was
 * installed whose laptop image had been built without the worker tools (tmux). Every laptop it made started and
 * could then never be read; the laptops made by the office before it kept working. A rebuild or a plan move replaced
 * a working laptop by an unusable one, and the owner had to find out why.
 *
 * THE DECISION. Before a laptop is made, and before anything is discarded for one, the laptop image is shown usable:
 *
 * 1. the Engine has it, and it carries the worker-tools label (`DOCKER_WORKER_TOOLS_LABEL`) the image builder writes
 *    with a verified capsule, and the worker-client label the office expects of it;
 * 2. an agent can be started and read in it: either a laptop of this image has answered the office's presence read
 *    before (the record below), or a probe of the image says so now (docker-worker-tools-probe.ts). A probe that could
 *    not run leaves the label to decide; a laptop of the image that answers that it has no tmux overrules both.
 *
 * The configured image is used when it is usable. When it is not, the office does not stop making laptops and does
 * not ask anyone: it uses the newest laptop image it has used before that is still usable by the same two checks
 * (`known-good`). Candidates are the images of this record, newest confirmation first, then the images of the laptop
 * records the office holds. Only when there is none does it hold (`held`), and the refusal says exactly why.
 *
 * THE RECORD (`docker-laptop-images.json` beside the company store, private, replaced whole). An image is written
 * to it when a laptop of that image answers the presence read: that is the one proof that an agent can run in it. It
 * also keeps the images a laptop refuted and what the office last told the owner, so that a restart neither trusts a
 * refuted image again nor says the same thing twice. A record that cannot be read is an empty record; nothing here
 * ever stops the office.
 *
 * WHAT IS SAID. Each change of the decision is logged. A decision other than the configured image is also told once
 * in the owner's office room, in words (`laptopImageNotice`): what the office found, what it did, and that nothing
 * needs doing now.
 */
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { z } from 'zod';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { DOCKER_WORKER_TOOLS_LABEL } from './docker-worker-tools-probe.js';

const sha = z.string().regex(/^sha256:[a-f0-9]{64}$/),
  digest = z.string().regex(/^[a-f0-9]{64}$/);
/** A laptop image and the worker client it was built with: what a laptop record keeps of its image. */
export interface DockerLaptopImage {
  readonly imageId: string;
  readonly clientManifestDigest: string;
}
const KNOWN_GOOD_LIMIT = 8,
  REFUTED_LIMIT = 16;
const LaptopImages = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-laptop-images-v1'),
    /** Images a laptop of which answered the presence read, newest confirmation first. */
    knownGood: z
      .array(
        z
          .object({
            imageId: sha,
            clientManifestDigest: digest,
            toolsManifestDigest: digest,
            confirmedAt: z.number().int().nonnegative(),
          })
          .strict()
      )
      .max(KNOWN_GOOD_LIMIT),
    /** Images that have no tmux: a laptop of the image answered so, or the office's probe of the image did. */
    refuted: z.array(sha).max(REFUTED_LIMIT),
    /** The decision the owner was last told about, as `laptopImageDecisionKey` names it. */
    told: z.string().max(256).optional(),
  })
  .strict();
type LaptopImages = z.infer<typeof LaptopImages>;
export type DockerKnownGoodLaptopImage = LaptopImages['knownGood'][number];
/** How long a confirmation stands before the same image is written again. It only orders the candidates. */
const CONFIRM_AGAIN_MS = 6 * 60 * 60_000;

/** The private record of the laptop images this office has seen work, and seen fail. Never throws. */
export class DockerLaptopImageRecord {
  #value: LaptopImages;
  constructor(
    private readonly file: string,
    private readonly log: (line: string) => void = (line) => console.warn(line)
  ) {
    this.#value = this.#read();
  }
  #read(): LaptopImages {
    const empty: LaptopImages = { version: 1, purpose: 'reverie-laptop-images-v1', knownGood: [], refuted: [] };
    try {
      if (!existsSync(this.file)) return empty;
      return LaptopImages.parse(JSON.parse(readFileSync(this.file, 'utf8')));
    } catch {
      this.log('[docker] the record of laptop images that worked cannot be read; the office starts it again');
      return empty;
    }
  }
  #write(next: LaptopImages): void {
    this.#value = next;
    try {
      mkdirSync(dirname(this.file), { recursive: true });
      const temporary = this.file + '.tmp';
      writeFileSync(temporary, JSON.stringify(next) + '\n', { mode: 0o600 });
      chmodSync(temporary, 0o600);
      renameSync(temporary, this.file);
    } catch {
      // Kept in memory for this office process; the next confirmation writes it again.
      this.log('[docker] the record of laptop images that worked could not be written');
    }
  }
  knownGood(): readonly DockerKnownGoodLaptopImage[] {
    return this.#value.knownGood;
  }
  refuted(imageId: string): boolean {
    return this.#value.refuted.includes(imageId);
  }
  told(): string | undefined {
    return this.#value.told;
  }
  /** A laptop of this image answered the presence read at `at`. */
  confirm(image: DockerLaptopImage & { toolsManifestDigest: string }, at: number): void {
    // An image that was found without tmux stays out: nothing that answers later makes it one that works.
    if (this.refuted(image.imageId)) return;
    const before = this.#value.knownGood.find((entry) => entry.imageId === image.imageId);
    if (
      before &&
      before.clientManifestDigest === image.clientManifestDigest &&
      before.toolsManifestDigest === image.toolsManifestDigest &&
      at - before.confirmedAt < CONFIRM_AGAIN_MS
    )
      return;
    const entry = LaptopImages.shape.knownGood.element.safeParse({
      ...image,
      confirmedAt: Math.max(0, Math.floor(at)),
    });
    if (!entry.success) return;
    this.#write({
      ...this.#value,
      knownGood: [entry.data, ...this.#value.knownGood.filter((value) => value.imageId !== image.imageId)]
        .sort((left, right) => right.confirmedAt - left.confirmedAt)
        .slice(0, KNOWN_GOOD_LIMIT),
    });
  }
  /** This image has no tmux: a laptop of it answered so, or the office's probe of it did. */
  refute(imageId: string): void {
    if (
      !sha.safeParse(imageId).success ||
      (this.refuted(imageId) && !this.#value.knownGood.some((entry) => entry.imageId === imageId))
    )
      return;
    this.#write({
      ...this.#value,
      knownGood: this.#value.knownGood.filter((entry) => entry.imageId !== imageId),
      refuted: [imageId, ...this.#value.refuted.filter((value) => value !== imageId)].slice(0, REFUTED_LIMIT),
    });
  }
  tell(key: string | undefined): void {
    if (this.#value.told === key) return;
    const { told: _told, ...rest } = this.#value;
    this.#write(key === undefined ? rest : { ...rest, told: key });
  }
}

export type DockerLaptopImageDecision =
  /** The image the office is configured with is usable. */
  | { readonly kind: 'configured'; readonly image: DockerLaptopImage; readonly toolsManifestDigest: string }
  /** The configured image is not usable; laptops are made from an earlier image that is. `why`: of the configured one. */
  | {
      readonly kind: 'known-good';
      readonly image: DockerLaptopImage;
      readonly toolsManifestDigest: string;
      readonly configured: DockerLaptopImage;
      readonly why: string;
      /** When a laptop of the image used instead last answered the presence read, where the record has it. */
      readonly confirmedAt?: number;
    }
  /** No usable laptop image exists on this host. `why`: of the configured one. `tried`: each other image and why not. */
  | {
      readonly kind: 'held';
      readonly configured: DockerLaptopImage;
      readonly why: string;
      readonly tried: readonly { readonly imageId: string; readonly why: string }[];
    };

type Check =
  | { readonly usable: true; readonly toolsManifestDigest: string }
  | { readonly usable: false; readonly why: string };

const short = (imageId: string) => imageId.slice(0, 19);
/** Names one decision, for telling the owner once per decision and not once per office start. */
export function laptopImageDecisionKey(decision: DockerLaptopImageDecision): string | undefined {
  return decision.kind === 'configured'
    ? undefined
    : decision.kind +
        '|' +
        decision.configured.imageId +
        '|' +
        (decision.kind === 'known-good' ? decision.image.imageId : '');
}
/** The one message in the owner's office room about a decision other than the configured image. */
export function laptopImageNotice(decision: DockerLaptopImageDecision): string | undefined {
  if (decision.kind === 'configured') return undefined;
  const configured = `The laptop image this office is configured with (${short(decision.configured.imageId)}) cannot be used: ${decision.why}.`;
  if (decision.kind === 'known-good')
    return (
      `${configured} The office makes every new laptop from the last laptop image that worked instead ` +
      `(${short(decision.image.imageId)}` +
      (decision.confirmedAt === undefined
        ? ''
        : `, last confirmed ${new Date(decision.confirmedAt).toISOString().slice(0, 16).replace('T', ' ')} UTC`) +
      '), and rebuilds any laptop that was made from the other one. Nothing needs doing now. Plan moves wait if ' +
      'that earlier image carries another worker client than this office; rebuilds do not. The next office ' +
      'release should name a laptop image that carries the worker tools.'
    );
  const tried = decision.tried.length
    ? ' It looked at ' + decision.tried.map((entry) => `${short(entry.imageId)} (${entry.why})`).join(', ') + '.'
    : ' It has used no other laptop image.';
  return (
    `${configured} No earlier laptop image that works is left on this host.${tried} The office makes no new laptop ` +
    'until one is: nobody is rebuilt or moved to another plan, and every laptop that runs is left as it is. It needs ' +
    'an office release whose laptop image carries the worker tools (tmux under /opt/reverie-worker-tools).'
  );
}

export interface DockerLaptopImageSelectionDeps {
  readonly command: Pick<DockerEngineCommand, 'run' | 'probeWorkerTools'>;
  /** The image the office image names. */
  readonly configured: DockerLaptopImage;
  readonly record: DockerLaptopImageRecord;
  /** The images of the laptop records the office holds: candidates after the record's own. */
  readonly used: () => readonly DockerLaptopImage[];
  /** The boxed runtime is still the one that was started; throws otherwise. */
  readonly runtimeCurrent: () => void;
  /** One message in the owner's office room. True once it is posted; false while there is no room to post it in. */
  readonly tell?: (text: string) => boolean;
  readonly log?: (line: string) => void;
  readonly now?: () => number;
}
/** A decision that names another image than the configured one is looked at again this often. */
const RECHECK_MS = { 'known-good': 10 * 60_000, held: 60_000 } as const;

export class DockerLaptopImageSelection {
  #decision?: { readonly value: DockerLaptopImageDecision; readonly at: number };
  #resolving?: Promise<DockerLaptopImageDecision>;
  /** Raised whenever what a decision rests on changes, so a resolution that began before it is not kept. */
  #epoch = 0;
  /** The worker-tools label of images whose laptops were confirmed, as read once: null for none or still reading. */
  readonly #labels = new Map<string, string | null>();
  /** Images this office process has probed and not found without tools. An image is probed once. */
  readonly #probed = new Set<string>();
  readonly #now: () => number;
  readonly #log: (line: string) => void;
  constructor(private readonly deps: DockerLaptopImageSelectionDeps) {
    if (
      !sha.safeParse(deps.configured.imageId).success ||
      !digest.safeParse(deps.configured.clientManifestDigest).success
    )
      throw Error('Fixed qualified worker image required');
    this.#now = deps.now ?? Date.now;
    this.#log = deps.log ?? ((line) => console.log(line));
  }
  /** The images the office has seen an agent run in: what it could make laptops from. Never cleaned up as leftovers. */
  knownGoodImageIds(): readonly string[] {
    return this.deps.record.knownGood().map((entry) => entry.imageId);
  }
  /** The decision as last made, without asking the Engine. Undefined before the first one. */
  decision(): DockerLaptopImageDecision | undefined {
    return this.#decision?.value;
  }
  /**
   * The image a new laptop is made from, as last decided, without asking the Engine. Before the first decision, and
   * while the office holds, this is the configured image: every path that makes a laptop asks `require` first.
   */
  effective(): DockerLaptopImage {
    const decision = this.#decision?.value;
    return decision?.kind === 'known-good' ? decision.image : this.deps.configured;
  }
  /**
   * The image to make a laptop from, shown usable. Refuses `DOCKER_CONTINUATION_WORKER_TOOLS_MISSING` while no
   * usable image exists, and `DOCKER_CONTINUATION_WORKER_IMAGE_UNCONFIRMED` while the Engine cannot say. Called
   * before anything is discarded for a new laptop.
   */
  async require(): Promise<DockerLaptopImage> {
    let decision: DockerLaptopImageDecision;
    try {
      decision = await this.resolve();
    } catch (cause) {
      if (cause instanceof DockerEmployeeContinuationError) throw cause;
      throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_WORKER_IMAGE_UNCONFIRMED', 409, { cause });
    }
    if (decision.kind === 'held')
      throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_WORKER_TOOLS_MISSING', 409, {
        cause: Error(laptopImageNotice(decision)),
      });
    return decision.image;
  }
  /** Decides, or returns the decision that still stands. One resolution at a time. */
  resolve(): Promise<DockerLaptopImageDecision> {
    const held = this.#decision;
    if (held && (held.value.kind === 'configured' || this.#now() - held.at < RECHECK_MS[held.value.kind]))
      return Promise.resolve(held.value);
    if (this.#resolving) return this.#resolving;
    const epoch = this.#epoch;
    const work = this.#decide().then((value) => {
      // A laptop refuted an image while this was being decided: decided again at the next ask.
      if (epoch === this.#epoch) this.#accept(value);
      return value;
    });
    const settled = work.finally(() => {
      if (this.#resolving === settled) this.#resolving = undefined;
    });
    this.#resolving = settled;
    return settled;
  }
  #accept(value: DockerLaptopImageDecision): void {
    const before = this.#decision?.value;
    this.#decision = { value, at: this.#now() };
    const key = laptopImageDecisionKey(value),
      notice = laptopImageNotice(value);
    if (!before || before.kind !== value.kind || laptopImageDecisionKey(before) !== key)
      this.#log(
        value.kind === 'configured'
          ? `[docker] laptop image ${short(value.image.imageId)} carries the worker tools (${value.toolsManifestDigest.slice(0, 12)})`
          : '[docker] ' + notice
      );
    if (this.deps.record.told() === key) return;
    if (notice === undefined) {
      this.deps.record.tell(undefined);
      return;
    }
    // Told once per decision. A room that is not there yet is tried again when the decision is next looked at.
    let said = false;
    try {
      said = this.deps.tell?.(notice) === true;
    } catch {
      said = false;
    }
    if (said) this.deps.record.tell(key);
  }
  /**
   * A laptop of this image answered the office's presence read: an agent can run in it. It is recorded as an image
   * the office could use again, once its worker-tools label has been read: from the decision, from the record, or
   * by one read of the image that this starts and does not wait for.
   */
  confirmed(image: DockerLaptopImage): void {
    if (this.deps.record.refuted(image.imageId)) return;
    const decision = this.#decision?.value;
    const known =
      decision && decision.kind !== 'held' && decision.image.imageId === image.imageId
        ? decision.toolsManifestDigest
        : (this.deps.record.knownGood().find((entry) => entry.imageId === image.imageId)?.toolsManifestDigest ??
          this.#labels.get(image.imageId));
    if (known === null) return;
    if (known !== undefined) {
      this.deps.record.confirm({ ...image, toolsManifestDigest: known }, this.#now());
      return;
    }
    if (this.#labels.size >= 64) return;
    // Held as "no label" while it is read, so the many presence reads of one laptop start one read of its image.
    this.#labels.set(image.imageId, null);
    void this.#check(image, false)
      .then((check) => {
        if (!check.usable) return;
        this.#labels.set(image.imageId, check.toolsManifestDigest);
        this.deps.record.confirm({ ...image, toolsManifestDigest: check.toolsManifestDigest }, this.#now());
      })
      // The Engine could not say: asked again at a later confirmation.
      .catch(() => void this.#labels.delete(image.imageId));
  }
  /**
   * A laptop of this image answered that it has no tmux. That overrules the label and the probe. The decision is
   * dropped when it rests on this image and made again in the background, so the next ask names another image.
   */
  withoutTools(imageId: string): void {
    if (this.deps.record.refuted(imageId)) return;
    this.deps.record.refute(imageId);
    const decision = this.#decision?.value;
    if (!decision || (decision.kind !== 'held' && decision.image.imageId === imageId)) {
      this.#epoch++;
      this.#decision = undefined;
      this.#resolving = undefined;
    }
    void this.resolve().catch(() => {});
  }
  async #listed(imageId: string): Promise<boolean> {
    const listed = await this.deps.command.run(['image', 'ls', '--all', '--no-trunc', '--format', '{{.ID}}']);
    return listed.split('\n').includes(imageId);
  }
  /** Throws when the Engine cannot say; a refusal is `usable: false` with the reason in words. */
  async #check(image: DockerLaptopImage, withProbe = true): Promise<Check> {
    this.deps.runtimeCurrent();
    if (this.deps.record.refuted(image.imageId))
      return {
        usable: false,
        why: 'it has no tmux: a laptop made from it, or a check of the image by the office, said so',
      };
    // A failed inspect says nothing. Only a listing without the image shows that the Engine does not have it.
    if (!(await this.#listed(image.imageId))) return { usable: false, why: 'the container engine does not have it' };
    const rows = z
      .array(z.object({ Id: z.string(), Config: z.object({ Labels: z.record(z.string(), z.string()).nullable() }) }))
      .length(1)
      .parse(JSON.parse(await this.deps.command.run(['image', 'inspect', image.imageId])));
    this.deps.runtimeCurrent();
    const labels = rows[0]!.Config.Labels ?? {},
      tools = labels[DOCKER_WORKER_TOOLS_LABEL];
    if (rows[0]!.Id !== image.imageId) throw Error('Laptop image identity changed');
    if (tools === undefined || !digest.safeParse(tools).success)
      return {
        usable: false,
        why: 'it was built without the worker tools (it has no ' + DOCKER_WORKER_TOOLS_LABEL + ' label)',
      };
    if (labels['org.reverie.worker-client.manifest'] !== image.clientManifestDigest)
      return { usable: false, why: 'it carries another worker client than the one on record for it' };
    const seen = this.deps.record
      .knownGood()
      .some((entry) => entry.imageId === image.imageId && entry.toolsManifestDigest === tools);
    if (withProbe && !seen && !this.#probed.has(image.imageId) && this.deps.command.probeWorkerTools) {
      const answer = await this.deps.command.probeWorkerTools(image.imageId, this.deps.runtimeCurrent);
      this.deps.runtimeCurrent();
      if (answer.kind === 'no-tools') {
        // An image is what it is: that answer stands for good, and no second container is made to hear it again.
        this.deps.record.refute(image.imageId);
        return { usable: false, why: answer.why };
      }
      // One probe of an image per office process, whatever it answered.
      this.#probed.add(image.imageId);
      if (answer.kind === 'unknown')
        this.#log(
          `[docker] the check of laptop image ${short(image.imageId)} did not run to an answer (${answer.why}); its label decides`
        );
    }
    return { usable: true, toolsManifestDigest: tools };
  }
  async #decide(): Promise<DockerLaptopImageDecision> {
    const configured = this.deps.configured,
      first = await this.#check(configured);
    if (first.usable) return { kind: 'configured', image: configured, toolsManifestDigest: first.toolsManifestDigest };
    const candidates = new Map<string, DockerLaptopImage & { confirmedAt?: number }>();
    for (const entry of this.deps.record.knownGood())
      if (!candidates.has(entry.imageId))
        candidates.set(entry.imageId, {
          imageId: entry.imageId,
          clientManifestDigest: entry.clientManifestDigest,
          confirmedAt: entry.confirmedAt,
        });
    for (const entry of this.deps.used())
      if (
        sha.safeParse(entry.imageId).success &&
        digest.safeParse(entry.clientManifestDigest).success &&
        !candidates.has(entry.imageId)
      )
        candidates.set(entry.imageId, { imageId: entry.imageId, clientManifestDigest: entry.clientManifestDigest });
    candidates.delete(configured.imageId);
    const tried: { imageId: string; why: string }[] = [];
    for (const candidate of candidates.values()) {
      let check: Check;
      try {
        check = await this.#check(candidate);
      } catch (error) {
        if (error instanceof DockerEmployeeContinuationError) throw error;
        // The Engine could not say of this one. The next candidate is asked; this one again at the next decision.
        check = { usable: false, why: 'the container engine could not show it just now' };
      }
      if (check.usable)
        return {
          kind: 'known-good',
          image: { imageId: candidate.imageId, clientManifestDigest: candidate.clientManifestDigest },
          toolsManifestDigest: check.toolsManifestDigest,
          configured,
          why: first.why,
          ...(candidate.confirmedAt === undefined ? {} : { confirmedAt: candidate.confirmedAt }),
        };
      tried.push({ imageId: candidate.imageId, why: check.why });
    }
    return { kind: 'held', configured, why: first.why, tried };
  }
}
