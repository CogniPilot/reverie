/**
 * The office-wide record of whether the deployment's laptop GPU can be attached: when new laptops get it, when a
 * laptop made without it is given it back, and which refusals of the container engine are about the GPU.
 */
import { describe, expect, it } from 'vitest';
import {
  DockerWorkerGpuAvailability,
  GPU_RETRY_FIRST_MS,
  GPU_RETRY_LONGEST_MS,
  GPU_TRIAL_MS,
  dockerGpuRefusal,
} from '../src/docker-worker-gpu-availability.js';

const MINUTE = 60_000;

function availability() {
  const clock = { now: 1_800_000_000_000 };
  return { clock, gpu: new DockerWorkerGpuAvailability(() => clock.now) };
}

describe('the deployment GPU for new laptops', () => {
  it('is given to new laptops until the engine refuses it, then withheld until the wait has passed', () => {
    const { clock, gpu } = availability();
    expect(gpu.forNewLaptop()).toBe(true);
    gpu.refused('op-1', 'the container engine could not resolve the GPU device (CDI)');
    expect(gpu.forNewLaptop()).toBe(false);
    expect(gpu.refusedOperation('op-1')).toBe(true);
    expect(gpu.refusedOperation('op-2')).toBe(false);
    clock.now += GPU_RETRY_FIRST_MS - 1;
    expect(gpu.forNewLaptop()).toBe(false);
    clock.now += 1;
    // The next new laptop is the try.
    expect(gpu.forNewLaptop()).toBe(true);
  });

  it('waits twice as long after each further refusal, at most four hours, and from the start after a success', () => {
    const { clock, gpu } = availability();
    const waits: number[] = [];
    for (let refusal = 0; refusal < 7; refusal++) {
      gpu.refused('op-' + refusal, 'refused');
      const { retryAt } = gpu.view();
      waits.push((retryAt! - clock.now) / MINUTE);
      clock.now = retryAt!;
    }
    expect(waits).toEqual([15, 30, 60, 120, 240, 240, 240]);
    expect(GPU_RETRY_LONGEST_MS).toBe(240 * MINUTE);
    gpu.attached();
    gpu.refused('op-after', 'refused');
    expect(gpu.view().retryAt! - clock.now).toBe(GPU_RETRY_FIRST_MS);
  });
});

describe('giving a laptop made without the GPU its GPU back', () => {
  it('is not due in the first 15 minutes of an office process that has no evidence either way', () => {
    const { clock, gpu } = availability();
    expect(gpu.view()).toMatchObject({ returnDue: false });
    expect(gpu.claimReturn()).toBe(false);
    clock.now += GPU_RETRY_FIRST_MS;
    expect(gpu.view()).toEqual({ returnDue: true });
  });

  it('is due for every laptop at once after a laptop with the GPU started', () => {
    const { gpu } = availability();
    gpu.refused('op-1', 'refused');
    gpu.attached();
    expect(gpu.view()).toEqual({ returnDue: true });
    expect(gpu.claimReturn()).toBe(true);
    expect(gpu.claimReturn()).toBe(true);
  });

  it('without that evidence, lets one laptop try at a time and the others wait for its outcome', () => {
    const { clock, gpu } = availability();
    gpu.refused('op-1', 'the NVIDIA container hook failed');
    expect(gpu.view()).toMatchObject({ returnDue: false, reason: 'the NVIDIA container hook failed' });
    clock.now += GPU_RETRY_FIRST_MS;
    expect(gpu.claimReturn()).toBe(true);
    // The try itself is made with the GPU.
    expect(gpu.forNewLaptop()).toBe(true);
    expect(gpu.view()).toMatchObject({ returnDue: false, retryAt: clock.now + GPU_TRIAL_MS });
    expect(gpu.claimReturn()).toBe(false);
    // Refused again: the wait doubles, and nobody else tries before it has passed.
    gpu.refused('op-2', 'the NVIDIA container hook failed');
    expect(gpu.view().retryAt).toBe(clock.now + 2 * GPU_RETRY_FIRST_MS);
    // A try whose outcome never came lets the next laptop try after half an hour.
    clock.now += 2 * GPU_RETRY_FIRST_MS;
    expect(gpu.claimReturn()).toBe(true);
    clock.now += GPU_TRIAL_MS;
    expect(gpu.claimReturn()).toBe(true);
  });
});

describe('which refusals of the container engine are about the GPU', () => {
  it.each([
    [
      'Error response from daemon: CDI device injection failed: unresolvable CDI devices nvidia.com/gpu=GPU-aaaaaaaa-1111-2222-3333-444444444444',
      'the container engine could not resolve the GPU device (CDI)',
    ],
    [
      'Error response from daemon: failed to inject devices: failed to stat CDI host device "/dev/nvidia0": no such file or directory',
      'the container engine could not resolve the GPU device (CDI)',
    ],
    [
      'Error response from daemon: could not select device driver "cdi" with capabilities: []',
      'the container engine has no driver for the GPU device',
    ],
    [
      'OCI runtime create failed: error running createContainer hook #0: exec: "/nix/store/x-nvidia-container-toolkit/bin/nvidia-cdi-hook": no such file or directory',
      'the NVIDIA container hook failed',
    ],
    [
      'Error response from daemon: error gathering device information while adding custom device "/dev/nvidia0": no such file or directory',
      'a GPU device node is missing on the host',
    ],
  ])('%s', (text, reason) => {
    expect(dockerGpuRefusal(text)).toBe(reason);
  });

  it('is none of the others', () => {
    for (const text of [
      'Error response from daemon: no space left on device',
      'Error response from daemon: Cannot start container: port is already allocated',
      'invalid mount config for type "bind": bind source path does not exist: /home/agent',
      '',
    ])
      expect(dockerGpuRefusal(text)).toBeUndefined();
  });
});
