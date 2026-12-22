import { afterEach, describe, expect, it } from 'vitest';
import { mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { DockerEmployeeContinuationError } from '../src/docker-employee-continuation.js';
import { DOCKER_PROVIDER_PROBE_LABEL } from '../src/docker-employee-provider-view-native.js';
import {
  DockerLaptopImageRecord,
  DockerLaptopImageSelection,
  laptopImageNotice,
  type DockerLaptopImage,
} from '../src/docker-laptop-image-selection.js';
import type { DockerWorkerToolsProbeResult } from '../src/docker-worker-tools-probe.js';

const TOOLS = 'org.reverie.worker-tools.manifest',
  CLIENT = 'org.reverie.worker-client.manifest';
// The two laptop images of 2026-12-10: the one the new office named, built without the worker tools, and the one the
// office before it made every working laptop from.
const without: DockerLaptopImage = { imageId: 'sha256:4ce5bfeb7db3' + '0'.repeat(52), clientManifestDigest: '9'.repeat(64) },
  earlier: DockerLaptopImage = { imageId: 'sha256:32b1ecc7ef0f' + '0'.repeat(52), clientManifestDigest: '4'.repeat(64) },
  older: DockerLaptopImage = { imageId: 'sha256:' + '1'.repeat(64), clientManifestDigest: '3'.repeat(64) },
  manifest = '253a0de8' + 'e'.repeat(56);

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) await cleanup();
});

interface Engine {
  /** The images the Engine has, with their labels. */
  images: Map<string, Record<string, string> | null>;
  /** What a probe of each image answers; an image that is not listed is never probed. */
  probes: Map<string, DockerWorkerToolsProbeResult | (() => Promise<DockerWorkerToolsProbeResult>)>;
  /** Whether the Engine answers at all. */
  down: boolean;
  calls: string[];
}
function labelled(image: DockerLaptopImage, tools: string | null = manifest): Record<string, string> {
  return { [CLIENT]: image.clientManifestDigest, ...(tools === null ? {} : { [TOOLS]: tools }) };
}
async function office(
  configured: DockerLaptopImage,
  images: [DockerLaptopImage, Record<string, string> | null][],
  options: { used?: DockerLaptopImage[]; probe?: boolean; file?: string } = {}
) {
  const directory = options.file ? undefined : await mkdtemp(join(tmpdir(), 'laptop-images-'));
  if (directory) cleanups.push(() => rm(directory, { recursive: true, force: true }));
  const file = options.file ?? join(directory!, 'docker-laptop-images.json');
  const engine: Engine = {
    images: new Map(images.map(([image, labels]) => [image.imageId, labels])),
    probes: new Map(),
    down: false,
    calls: [],
  };
  const told: string[] = [],
    logged: string[] = [];
  let now = 1_800_000_000_000,
    room = true;
  const record = new DockerLaptopImageRecord(dirname(file), (line) => logged.push(line));
  const selection = new DockerLaptopImageSelection({
    command: {
      run: async (args) => {
        engine.calls.push(args.join(' '));
        if (engine.down) throw Error('Cannot connect to the Docker daemon');
        if (args[0] === 'image' && args[1] === 'ls') return [...engine.images.keys()].join('\n') + '\n';
        if (args[0] === 'image' && args[1] === 'inspect') {
          if (!engine.images.has(args[2]!)) throw Error('No such image');
          return JSON.stringify([{ Id: args[2], Config: { Labels: engine.images.get(args[2]!) } }]);
        }
        throw Error('unexpected command ' + args.join(' '));
      },
      ...(options.probe === false
        ? {}
        : {
            probeWorkerTools: async (imageId: string) => {
              engine.calls.push('probe ' + imageId);
              const probe = engine.probes.get(imageId);
              return typeof probe === 'function' ? probe() :
                (probe ?? { kind: 'usable' as const, tmux: 'tmux 3.6a' });
            },
          }),
    },
    configured,
    record,
    used: () => options.used ?? [],
    runtimeCurrent: () => {},
    tell: (text) => {
      if (!room) return false;
      told.push(text);
      return true;
    },
    log: (line) => logged.push(line),
    now: () => now,
  });
  return {
    selection,
    record,
    engine,
    told,
    logged,
    file,
    advance: (ms: number) => void (now += ms),
    setRoom: (value: boolean) => void (room = value),
  };
}

describe('the laptop image an office makes laptops from', () => {
  it('is the configured image when that carries the worker tools and an agent can be started in it', async () => {
    const f = await office(earlier, [[earlier, labelled(earlier)]]);
    await expect(f.selection.require()).resolves.toEqual(earlier);
    expect(f.selection.decision()).toEqual({ kind: 'configured', image: earlier, toolsManifestDigest: manifest });
    expect(f.selection.effective()).toEqual(earlier);
    expect(f.engine.calls).toContain('probe ' + earlier.imageId);
    // Nothing is said to the owner about an office that is as it should be, and it is not asked again.
    expect(f.told).toEqual([]);
    const asked = f.engine.calls.length;
    await f.selection.require();
    f.advance(24 * 60 * 60_000);
    await f.selection.require();
    expect(f.engine.calls).toHaveLength(asked);
  });

  it('re-resolves a waiting placement when the image is refuted during its probe', async () => {
    const f = await office(earlier, [[earlier, labelled(earlier)], [older, labelled(older)]], { used: [older] });
    const started = Promise.withResolvers<void>();
    const probe = Promise.withResolvers<DockerWorkerToolsProbeResult>();
    f.engine.probes.set(earlier.imageId, () => {
      started.resolve();
      return probe.promise;
    });
    const pending = f.selection.require();
    await Promise.race([started.promise, pending]);
    f.selection.withoutTools(earlier.imageId);
    probe.resolve({ kind: 'usable', tmux: 'tmux 3.6a' });
    await expect(pending).resolves.toEqual(older);
    expect(f.selection.decision()).toMatchObject({ kind: 'known-good', image: older });
    expect(f.engine.calls.filter((call) => call === 'probe ' + earlier.imageId)).toHaveLength(1);
  });

  it('makes laptops from the last image that worked when its own was built without the worker tools, and says so once', async () => {
    // The office of 2026-12-10, restarted with this code: its own laptop image has no tools label, the laptops that
    // still run were made from the earlier image, and that image is still on the host.
    const f = await office(
      without,
      [
        [without, labelled(without, null)],
        [earlier, labelled(earlier)],
      ],
      { used: [earlier, earlier, without] }
    );
    // Until it has decided, the office names its configured image; every path that makes a laptop asks first.
    expect(f.selection.effective()).toEqual(without);
    await expect(f.selection.require()).resolves.toEqual(earlier);
    expect(f.selection.effective()).toEqual(earlier);
    expect(f.selection.decision()).toMatchObject({ kind: 'known-good', image: earlier, configured: without });
    // The unusable image is never probed: its missing label already says it.
    expect(f.engine.calls).not.toContain('probe ' + without.imageId);
    expect(f.engine.calls).toContain('probe ' + earlier.imageId);
    expect(f.told).toHaveLength(1);
    expect(f.told[0]).toContain('sha256:4ce5bfeb7db3');
    expect(f.told[0]).toContain('built without the worker tools');
    expect(f.told[0]).toContain('sha256:32b1ecc7ef0f');
    expect(f.told[0]).toContain('Nothing needs doing now');
    expect(f.logged.some((line) => line.startsWith('[docker] The laptop image this office is configured with'))).toBe(true);
    // Looked at again later, and after a restart of the office: the same decision is not told twice.
    f.advance(11 * 60_000);
    await f.selection.require();
    const again = await office(without, [...f.engine.images].map(([imageId, labels]) => [{ ...(imageId === without.imageId ? without : earlier) }, labels]), {
      used: [earlier],
      file: f.file,
    });
    await expect(again.selection.require()).resolves.toEqual(earlier);
    expect([f.told.length, again.told.length]).toEqual([1, 0]);
  });

  it('prefers the image a laptop was most recently confirmed in over the other images it has used', async () => {
    const f = await office(
      without,
      [
        [without, labelled(without, null)],
        [earlier, labelled(earlier)],
        [older, labelled(older)],
      ],
      { used: [older, earlier] }
    );
    f.record.confirm({ ...older, toolsManifestDigest: manifest }, 1000);
    f.record.confirm({ ...earlier, toolsManifestDigest: manifest }, 2000);
    await expect(f.selection.require()).resolves.toEqual(earlier);
    expect(f.selection.decision()).toMatchObject({ kind: 'known-good', confirmedAt: 2000 });
    // An image a laptop has answered in is not probed again: that answer is the proof.
    expect(f.engine.calls.filter((call) => call.startsWith('probe'))).toEqual([]);
    expect(f.told[0]).toContain('last confirmed 1970-01-01 00:00 UTC');
  });

  it('skips an earlier image that is gone, has no tools, or carries another client than its record says', async () => {
    const gone: DockerLaptopImage = { imageId: 'sha256:' + '5'.repeat(64), clientManifestDigest: '5'.repeat(64) },
      bare: DockerLaptopImage = { imageId: 'sha256:' + '6'.repeat(64), clientManifestDigest: '6'.repeat(64) },
      other: DockerLaptopImage = { imageId: 'sha256:' + '7'.repeat(64), clientManifestDigest: '7'.repeat(64) };
    const f = await office(
      without,
      [
        [without, labelled(without, null)],
        [bare, labelled(bare, null)],
        [other, { ...labelled(other), [CLIENT]: '8'.repeat(64) }],
        [earlier, labelled(earlier)],
      ],
      { used: [gone, bare, other, earlier] }
    );
    await expect(f.selection.require()).resolves.toEqual(earlier);
    expect(f.engine.calls).not.toContain('image inspect ' + gone.imageId);
  });

  it('holds only when no usable laptop image is left, says exactly why, and carries on by itself once there is one', async () => {
    const f = await office(without, [[without, labelled(without, null)]], { used: [earlier] });
    const refused = await f.selection.require().catch((error: unknown) => error);
    expect(refused).toBeInstanceOf(DockerEmployeeContinuationError);
    expect(refused).toMatchObject({ code: 'DOCKER_CONTINUATION_WORKER_TOOLS_MISSING' });
    expect(f.selection.decision()).toEqual({
      kind: 'held',
      configured: without,
      why: 'it was built without the worker tools (it has no org.reverie.worker-tools.manifest label)',
      tried: [{ imageId: earlier.imageId, why: 'the container engine does not have it' }],
    });
    expect(f.told).toHaveLength(1);
    expect(f.told[0]).toContain('No earlier laptop image that works is left on this host');
    expect(f.told[0]).toContain('sha256:32b1ecc7ef0f (the container engine does not have it)');
    expect(f.told[0]).toContain('every laptop that runs is left as it is');
    // Asked again within the minute: the Engine is not asked again, and nothing is said twice.
    const asked = f.engine.calls.length;
    await expect(f.selection.require()).rejects.toMatchObject({ code: 'DOCKER_CONTINUATION_WORKER_TOOLS_MISSING' });
    expect(f.engine.calls).toHaveLength(asked);
    // The earlier image is loaded again. Nobody tells the office: it looks again by itself.
    f.engine.images.set(earlier.imageId, labelled(earlier));
    f.advance(61_000);
    await expect(f.selection.require()).resolves.toEqual(earlier);
    expect(f.told).toHaveLength(2);
    expect(f.told[1]).toContain('makes every new laptop from');
  });

  it('never takes a container engine that does not answer for an image without the tools', async () => {
    const f = await office(earlier, [[earlier, labelled(earlier)]], { used: [older] });
    f.engine.down = true;
    await expect(f.selection.require()).rejects.toMatchObject({ code: 'DOCKER_CONTINUATION_WORKER_IMAGE_UNCONFIRMED' });
    expect(f.selection.decision()).toBeUndefined();
    expect(f.told).toEqual([]);
    f.engine.down = false;
    await expect(f.selection.require()).resolves.toEqual(earlier);
  });

  it('believes a probe that says the image has no tmux over its label, and a probe that could not run not at all', async () => {
    // A label can be wrong; the probe is the office's own read of the image.
    const lying = await office(
      without,
      [
        [without, labelled(without)],
        [earlier, labelled(earlier)],
      ],
      { used: [earlier] }
    );
    lying.engine.probes.set(without.imageId, {
      kind: 'no-tools',
      why: 'it has no tmux under /opt/reverie-worker-tools (the worker tools were not built in)',
    });
    await expect(lying.selection.require()).resolves.toEqual(earlier);
    expect(lying.told[0]).toContain('it has no tmux under /opt/reverie-worker-tools');
    // An image is what it is. Looked at again later, neither image is probed a second time.
    const probes = () => lying.engine.calls.filter((call) => call.startsWith('probe')).length;
    expect(probes()).toBe(2);
    lying.advance(11 * 60_000);
    await expect(lying.selection.require()).resolves.toEqual(earlier);
    lying.advance(11 * 60_000);
    await expect(lying.selection.require()).resolves.toEqual(earlier);
    expect(probes()).toBe(2);
    // A probe that did not run to an answer says nothing: the label decides, and the office keeps working.
    const unsure = await office(earlier, [[earlier, labelled(earlier)]]);
    unsure.engine.probes.set(earlier.imageId, { kind: 'unknown', why: 'the check did not finish in time' });
    await expect(unsure.selection.require()).resolves.toEqual(earlier);
    expect(unsure.logged.some((line) => line.includes('did not run to an answer') && line.includes('its label decides'))).toBe(true);
    // An office whose Engine port has no probe decides by the label alone.
    const plain = await office(earlier, [[earlier, labelled(earlier)]], { probe: false });
    await expect(plain.selection.require()).resolves.toEqual(earlier);
  });

  it('retains the earlier laptop image until the declared native probe is qualified', async () => {
    const f = await office(
      without,
      [
        [without, { ...labelled(without), [DOCKER_PROVIDER_PROBE_LABEL]: 'v1' }],
        [earlier, labelled(earlier)],
      ],
      { used: [earlier] }
    );
    f.engine.probes.set(without.imageId, { kind: 'unknown', why: 'native probe could not run' });
    await expect(f.selection.require()).resolves.toEqual(earlier);
    expect(f.told[0]).toContain('native probe could not run');
    f.engine.probes.set(without.imageId, { kind: 'usable', tmux: 'tmux 3.6a' });
    f.advance(11 * 60_000);
    await expect(f.selection.require()).resolves.toEqual(without);
  });

  it('lets a laptop that answers that it has no tmux overrule the label and the probe, for good', async () => {
    const f = await office(
      without,
      [
        [without, labelled(without)],
        [earlier, labelled(earlier)],
      ],
      { used: [earlier] }
    );
    await expect(f.selection.require()).resolves.toEqual(without);
    f.selection.withoutTools(without.imageId);
    // From the next ask on, laptops are made from the image that worked.
    await expect(f.selection.require()).resolves.toEqual(earlier);
    expect(f.selection.effective()).toEqual(earlier);
    expect(f.told).toHaveLength(1);
    expect(f.told[0]).toContain('it has no tmux: a laptop made from it, or a check of the image by the office, said so');
    // A restart does not trust the refuted image again, and a later presence read of another laptop of it cannot
    // put it back among the images that worked.
    const again = await office(
      without,
      [
        [without, labelled(without)],
        [earlier, labelled(earlier)],
      ],
      { used: [earlier], file: f.file }
    );
    again.selection.confirmed(without);
    await expect(again.selection.require()).resolves.toEqual(earlier);
    expect(again.record.knownGood().map((entry) => entry.imageId)).not.toContain(without.imageId);
  });

  it('records an image as one that worked when a laptop of it answers the presence read', async () => {
    const f = await office(earlier, [[earlier, labelled(earlier)], [older, labelled(older)]]);
    // Before the office has read the image's label nothing is recorded as its tools manifest by guesswork: the
    // image is read once, in the background.
    f.selection.confirmed(older);
    f.selection.confirmed(older);
    await expect.poll(() => f.record.knownGood().map((entry) => entry.imageId)).toEqual([older.imageId]);
    expect(f.engine.calls.filter((call) => call === 'image inspect ' + older.imageId)).toHaveLength(1);
    // A confirmation by a laptop is never a probe: no container is made for it.
    expect(f.engine.calls.filter((call) => call.startsWith('probe'))).toEqual([]);
    await f.selection.require();
    f.advance(1000);
    f.selection.confirmed(earlier);
    expect(f.record.knownGood().map((entry) => entry.imageId)).toEqual([earlier.imageId, older.imageId]);
    expect(f.selection.knownGoodImageIds()).toEqual([earlier.imageId, older.imageId]);
    // Many reads of the same laptop write the record once.
    const before = await readFile(f.file, 'utf8');
    for (let read = 0; read < 50; read++) f.selection.confirmed(earlier);
    expect(await readFile(f.file, 'utf8')).toBe(before);
    expect((await stat(f.file)).mode & 0o777).toBe(0o600);
    // An image without the tools label is never recorded, whatever answered in a laptop of it.
    const bare = await office(earlier, [[earlier, labelled(earlier)], [without, labelled(without, null)]]);
    bare.selection.confirmed(without);
    await expect.poll(() => bare.engine.calls.includes('image inspect ' + without.imageId)).toBe(true);
    expect(bare.record.knownGood()).toEqual([]);
  });

  it('tries the office room again when there was none to tell', async () => {
    const f = await office(
      without,
      [
        [without, labelled(without, null)],
        [earlier, labelled(earlier)],
      ],
      { used: [earlier] }
    );
    f.setRoom(false);
    await f.selection.require();
    expect(f.told).toEqual([]);
    f.setRoom(true);
    f.advance(11 * 60_000);
    await f.selection.resolve();
    expect(f.told).toHaveLength(1);
    f.advance(11 * 60_000);
    await f.selection.resolve();
    expect(f.told).toHaveLength(1);
  });

  it('starts an unreadable record again instead of stopping the office', async () => {
    const directory = await mkdtemp(join(tmpdir(), 'laptop-images-'));
    cleanups.push(() => rm(directory, { recursive: true, force: true }));
    const file = join(directory, 'docker-laptop-images.json');
    await writeFile(file, '{"version":1,"purpose":"something else"');
    const f = await office(earlier, [[earlier, labelled(earlier)]], { file });
    expect(f.record.knownGood()).toEqual([]);
    expect(f.logged.some((line) => line.includes('cannot be read'))).toBe(true);
    await expect(f.selection.require()).resolves.toEqual(earlier);
    f.selection.confirmed(earlier);
    expect(JSON.parse(await readFile(file, 'utf8'))).toMatchObject({
      version: 1,
      purpose: 'reverie-laptop-images-v1',
      knownGood: [{ imageId: earlier.imageId, toolsManifestDigest: manifest }],
    });
  });

  it('says nothing about an office whose configured image is used', () => {
    expect(laptopImageNotice({ kind: 'configured', image: earlier, toolsManifestDigest: manifest })).toBeUndefined();
  });
});
