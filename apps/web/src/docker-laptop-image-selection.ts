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
 * 1. the Engine has it, and it carries the worker-tools label the image builder writes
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
import { z } from 'zod';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { nativeOffice } from './owner-auth/native-module.js';

const sha = z.string().regex(/^sha256:[a-f0-9]{64}$/),
  digest = z.string().regex(/^[a-f0-9]{64}$/);
/** A laptop image and the worker client it was built with: what a laptop record keeps of its image. */
export interface DockerLaptopImage {
  readonly imageId: string;
  readonly clientManifestDigest: string;
}
export type DockerKnownGoodLaptopImage = DockerLaptopImage & {
  readonly toolsManifestDigest: string;
  readonly confirmedAt: number;
};

interface LaptopImages {
  readonly knownGood: readonly DockerKnownGoodLaptopImage[];
  readonly refuted: readonly string[];
  readonly told?: string;
}

/** Paired consumers use the Rust store's installed image confirmations and refutations. */
export class DockerLaptopImageRecord {
  readonly #native: InstanceType<ReturnType<typeof nativeOffice>['OfficeLaptopImageHistory']>;
  #value: LaptopImages;
  constructor(
    root: string,
    private readonly log: (line: string) => void = (line) => console.warn(line)
  ) {
    this.#native = new (nativeOffice().OfficeLaptopImageHistory)(root);
    if (!this.#native.readable())
      this.log('[docker] the record of laptop images that worked cannot be read; the office starts it again');
    this.#value = JSON.parse(this.#native.snapshot()) as LaptopImages;
  }
  #apply(change: object): void {
    if (!this.#native.update(JSON.stringify(change)))
      this.log('[docker] the record of laptop images that worked could not be written');
    this.#value = JSON.parse(this.#native.snapshot()) as LaptopImages;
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
    this.#apply({ kind: 'confirm', entry: { ...image, confirmedAt: Math.max(0, Math.floor(at)) } });
  }
  /** This image has no tmux: a laptop of it answered so, or the office's probe of it did. */
  refute(imageId: string): void {
    this.#apply({ kind: 'refute', imageId });
  }
  tell(key?: string): void {
    this.#apply({ kind: 'tell', key });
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
  | { readonly kind: 'usable'; readonly toolsManifestDigest: string }
  | { readonly kind: 'refused'; readonly why: string };

type ImageMetadata =
  | Extract<Check, { kind: 'refused' }>
  | { readonly kind: 'labelled'; readonly toolsManifestDigest: string; readonly nativeProbe: boolean };

type SelectionEffect =
  | { readonly kind: 'check'; readonly image: DockerLaptopImage; readonly configured: boolean }
  | { readonly kind: 'candidates' };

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
      this.deps.runtimeCurrent();
      decision = await this.resolve();
      this.deps.runtimeCurrent();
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
      if (epoch !== this.#epoch) return this.resolve();
      this.deps.runtimeCurrent();
      this.#accept(value);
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
        if (check.kind !== 'usable') return;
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
    if (decision?.kind !== 'held' && decision?.image.imageId === imageId) {
      this.#decision = undefined;
    }
    this.#epoch++;
    this.#resolving = undefined;
    void this.resolve().catch(() => {});
  }
  async #observe(image: DockerLaptopImage): Promise<ImageMetadata> {
    let failure: { error: unknown } | undefined;
    try {
      const wire = await nativeOffice().officeObserveLaptopImage(JSON.stringify(image), async (args) => {
        try {
          this.deps.runtimeCurrent();
          const evidence = await this.deps.command.run(args);
          this.deps.runtimeCurrent();
          return evidence;
        } catch (error) {
          failure = { error };
          return '';
        }
      });
      if (failure) throw failure.error;
      return JSON.parse(wire) as ImageMetadata;
    } catch (error) {
      throw failure ? failure.error : error;
    }
  }
  /** An unavailable Engine read throws. A refusal carries the reason in words. */
  async #check(image: DockerLaptopImage, withProbe = true): Promise<Check> {
    this.deps.runtimeCurrent();
    if (this.deps.record.refuted(image.imageId))
      return {
        kind: 'refused',
        why: 'it has no tmux: a laptop made from it, or a check of the image by the office, said so',
      };
    const metadata = await this.#observe(image);
    if (metadata.kind === 'refused') return metadata;
    const { toolsManifestDigest: tools, nativeProbe: native } = metadata;
    const seen = this.deps.record
      .knownGood()
      .some((entry) => entry.imageId === image.imageId && entry.toolsManifestDigest === tools);
    if (withProbe && !seen && !this.#probed.has(image.imageId) && this.deps.command.probeWorkerTools) {
      const answer = await this.deps.command.probeWorkerTools(image.imageId, this.deps.runtimeCurrent, native);
      this.deps.runtimeCurrent();
      if (answer.kind === 'no-tools') {
        // An image is what it is: that answer stands for good, and no second container is made to hear it again.
        this.deps.record.refute(image.imageId);
        return { kind: 'refused', why: answer.why };
      }
      if (native && answer.kind === 'unknown') return { kind: 'refused', why: answer.why };
      // One probe of an image per office process, whatever it answered.
      this.#probed.add(image.imageId);
      if (answer.kind === 'unknown')
        this.#log(
          `[docker] the check of laptop image ${short(image.imageId)} did not run to an answer (${answer.why}); its label decides`
        );
    }
    return { kind: 'usable', toolsManifestDigest: tools };
  }
  async #decide(): Promise<DockerLaptopImageDecision> {
    let failure: { error: unknown } | undefined;
    try {
      const result = await nativeOffice().officeSelectLaptopImage(JSON.stringify(this.deps.configured), async (wire) => {
        const effect = JSON.parse(wire) as SelectionEffect;
        try {
          this.deps.runtimeCurrent();
          if (effect.kind === 'candidates')
            return JSON.stringify({ knownGood: this.deps.record.knownGood(), used: this.deps.used() });
          return JSON.stringify(await this.#check(effect.image));
        } catch (error) {
          if (effect.kind === 'check' && !effect.configured && !(error instanceof DockerEmployeeContinuationError))
            return 'null';
          failure = { error };
          return '';
        }
      });
      return JSON.parse(result) as DockerLaptopImageDecision;
    } catch (error) {
      throw failure ? failure.error : error;
    }
  }
}
