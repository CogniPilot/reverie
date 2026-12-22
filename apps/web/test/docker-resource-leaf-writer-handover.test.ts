/** An office update that changes the leaf writer pin keeps every laptop that the earlier pin's writer set up: the
 * office reads that writer's acknowledgement under its own image, checked exactly as before, once the release lists
 * the earlier pin. Real decision owners run against the controlled physical Docker port; no Engine is used. */
import { describe, expect, it } from 'vitest';
import {
  DOCKER_PREVIOUS_LEAF_WRITER_IMAGES,
  DockerContainedResources,
} from '../src/docker-contained-resource-controller.js';
import { parseRuntimeConfiguration } from '../src/docker-employee-runtime.js';
import { fixture, helper, policy } from './helpers/docker-resource-physical.js';

const box = 'b'.repeat(64),
  earlier = 'sha256:' + '7'.repeat(64),
  current = 'sha256:' + '6'.repeat(64),
  unknown = 'sha256:' + '5'.repeat(64);

/** One laptop whose limits the writer of the earlier release's pin set, and which then ran. */
async function setUpByEarlierRelease() {
  const f = fixture(box, undefined, undefined, earlier);
  await f.controller.preparePool(f.row(), f.current);
  await f.setPool();
  f.makeWorker();
  f.resourcesIssued();
  await f.controller.configure(f.row(), f.current);
  f.ready();
  const task = f.tasks.get('leaf-helper')!;
  expect(task).toMatchObject({ phase: 'completed', imageId: earlier });
  return { f, task };
}
/** The office of the next release: a rebuilt leaf writer image, with or without the earlier pin listed. */
function update(f: ReturnType<typeof fixture>, previous?: readonly string[]) {
  f.changeLeafWriterPin(current);
  f.changePreviousLeafWriterPins(previous);
}
const leafCreates = (f: ReturnType<typeof fixture>) => f.creates.filter((role) => role === 'leaf-helper').length;

describe('a laptop set up by the leaf writer of an earlier release', () => {
  it('stays acknowledged once the release lists the earlier pin, with nothing written', async () => {
    const { f, task } = await setUpByEarlierRelease();
    const creates = [...f.creates],
      starts = [...f.starts];
    update(f, [earlier]);
    await expect(f.controller.read(f.row())).resolves.toEqual(policy);
    await f.controller.settleObservedHelpers(f.row(), f.current);
    // Nothing to put right in place either.
    expect(await f.controller.repairLeaf(f.row(), f.current)).toBe('unchanged');
    expect(f.tasks.get('leaf-helper')).toEqual(task);
    expect(f.creates).toEqual(creates);
    expect(f.starts).toEqual(starts);
  });

  it('is not acknowledged by an image the office does not list', async () => {
    const { f } = await setUpByEarlierRelease();
    update(f);
    await expect(f.controller.read(f.row())).rejects.toThrow('DOCKER_RESOURCE_WORKER_HELPER_UNACKNOWLEDGED');
    update(f, [unknown]);
    await expect(f.controller.read(f.row())).rejects.toThrow('DOCKER_RESOURCE_WORKER_HELPER_UNACKNOWLEDGED');
  });

  it('is still checked exactly: a changed configuration digest acknowledges nothing', async () => {
    const { f, task } = await setUpByEarlierRelease();
    update(f, [earlier]);
    f.tasks.set('leaf-helper', { ...task, configurationDigest: '0'.repeat(64) });
    await expect(f.controller.read(f.row())).rejects.toThrow('DOCKER_RESOURCE_WORKER_HELPER_UNACKNOWLEDGED');
  });

  it('is still checked exactly: a writer that did not exit with success acknowledges nothing', async () => {
    const { f, task } = await setUpByEarlierRelease();
    update(f, [earlier]);
    if (!('containerId' in task)) throw Error('A started writer is required');
    (f.containers.get(task.containerId)!.State as { ExitCode: number }).ExitCode = 1;
    await expect(f.controller.read(f.row())).rejects.toThrow('DOCKER_RESOURCE_WORKER_HELPER_UNACKNOWLEDGED');
  });

  it('is still checked exactly: an acknowledgement for other limits acknowledges nothing', async () => {
    const { f, task } = await setUpByEarlierRelease();
    update(f, [earlier]);
    if (!('containerId' in task)) throw Error('A started writer is required');
    const ack = JSON.parse(f.logs.get(task.containerId)!) as { resources: { pidsMax: string } };
    ack.resources.pidsMax = '4096';
    f.logs.set(task.containerId, JSON.stringify(ack));
    await expect(f.controller.read(f.row())).rejects.toThrow();
  });
});

describe('writers under the pin of an earlier release', () => {
  it('are never created or started again: a new writer gets the current pin', async () => {
    const f = fixture(box, undefined, undefined, current);
    f.changePreviousLeafWriterPins([earlier]);
    await f.controller.preparePool(f.row(), f.current);
    await f.setPool();
    f.makeWorker();
    f.resourcesIssued();
    await f.controller.configure(f.row(), f.current);
    expect(f.tasks.get('leaf-helper')).toMatchObject({ phase: 'completed', imageId: current });
    expect(f.configurations.at(-1)!.config.Image).toBe(current);
  });

  it('leaves an intent journaled under the earlier pin unissued', async () => {
    const f = fixture(box, undefined, undefined, earlier);
    await f.controller.preparePool(f.row(), f.current);
    await f.setPool();
    f.makeWorker();
    f.resourcesIssued();
    f.rejectNextCreate();
    await expect(f.controller.configure(f.row(), f.current)).rejects.toThrow();
    const task = f.tasks.get('leaf-helper')!;
    expect(task).toMatchObject({ phase: 'create-issued', imageId: earlier });
    update(f, [earlier]);
    const creates = leafCreates(f);
    await expect(f.controller.configure(f.row(), f.current)).rejects.toThrow('DOCKER_RESOURCE_ORIGINAL_TASK_CHANGED');
    expect(leafCreates(f)).toBe(creates);
    expect(f.tasks.get('leaf-helper')).toEqual(task);
  });
});

describe('the list of earlier leaf writer pins', () => {
  const pins = (count: number) =>
    Array.from({ length: count }, (_unused, index) => 'sha256:' + index.toString(16).padStart(64, '0'));
  const build = (previousLeafWriterHelperImageIds: unknown) => () =>
    new DockerContainedResources(fixture().command, fixture().journal, {
      boxId: box,
      deployment: 'synthetic-box',
      helperImageId: helper,
      previousLeafWriterHelperImageIds: previousLeafWriterHelperImageIds as readonly string[],
      selectedWorkerContainerIds: () => [],
    });
  it('is bounded, distinct and made of immutable image IDs', () => {
    expect(build(undefined)).not.toThrow();
    expect(build(pins(DOCKER_PREVIOUS_LEAF_WRITER_IMAGES))).not.toThrow();
    for (const value of [pins(DOCKER_PREVIOUS_LEAF_WRITER_IMAGES + 1), [earlier, earlier], ['latest'], earlier])
      expect(build(value)).toThrow('Fixed contained resource configuration');
  });
  it('is read from the image runtime configuration with the same bounds', () => {
    const base = {
      version: 1,
      purpose: 'reverie-boxed-runtime-v1',
      deployment: 'test-office',
      workerImageId: helper,
      clientManifestDigest: 'a'.repeat(64),
      sourceImageIds: [helper],
      helperImageId: helper,
      leafWriterHelperImageId: current,
      apiUrl: 'http://reverie:3000',
    };
    const configured = (previousLeafWriterHelperImageIds: string[]) =>
      parseRuntimeConfiguration(JSON.stringify({ ...base, previousLeafWriterHelperImageIds }));
    expect(configured([earlier])).toMatchObject({
      previousLeafWriterHelperImageIds: [earlier],
    });
    for (const value of [[earlier, earlier], ['latest'], pins(DOCKER_PREVIOUS_LEAF_WRITER_IMAGES + 1)])
      expect(() => configured(value)).toThrow();
  });
});
