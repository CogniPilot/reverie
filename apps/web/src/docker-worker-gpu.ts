import { z } from 'zod';

export const workerGpuLabel = 'reverie.boxed.gpu';
/** A laptop made without the deployment's GPU because the container engine refused it. Its value is the digest of
 * the profile that was withheld. A laptop made before the deployment had a profile carries neither label. */
export const workerGpuWithheldLabel = 'reverie.boxed.gpu-withheld';
const storePath = /^\/nix\/store\/[0-9abcdfghijklmnpqrsvwxyz]{32}-[A-Za-z0-9+._?=-]{1,178}$/;

// Corresponds to the deployment-owned profile compiled by the Rust image tool.
export const DockerWorkerGpu = z
  .object({
    device: z.string().regex(/^nvidia\.com\/gpu=GPU-[\da-fA-F]{8}-(?:[\da-fA-F]{4}-){3}[\da-fA-F]{12}$/),
    driverStorePaths: z
      .array(z.string().regex(storePath))
      .max(96)
      .refine((paths) => new Set(paths).size === paths.length),
  })
  .strict();
export type DockerWorkerGpu = z.infer<typeof DockerWorkerGpu>;

export function gpuDriverMount(mount: { Type: string; Source: string; Destination: string; RW: boolean }): boolean {
  return mount.Type === 'bind' && !mount.RW && mount.Source === mount.Destination && storePath.test(mount.Source);
}

export function gpuHostConfig(gpu: DockerWorkerGpu) {
  return {
    DeviceRequests: [{ Driver: 'cdi', Count: 0, DeviceIDs: [gpu.device], Capabilities: null, Options: null }],
    Mounts: gpu.driverStorePaths.map((path) => ({
      Type: 'bind',
      Source: path,
      Target: path,
      ReadOnly: true,
      BindOptions: { Propagation: 'rprivate' },
    })),
  };
}

export function gpuWorkerEnvironment(environment: string[], gpu: DockerWorkerGpu): string[] {
  // Docker CDI installs nvidia-smi in /usr/bin. Nix images normally end at /bin,
  // and Nix-linked programs may ignore the container's /etc/ld.so.cache.
  const withTools = environment.map(value => value.startsWith('PATH=') && !value.slice(5).split(':').includes('/usr/bin')
    ? value + ':/usr/bin' : value);
  if (!gpu.driverStorePaths.length) return withTools;
  const key = 'LD_LIBRARY_PATH=';
  const previous =
    environment
      .find((value) => value.startsWith(key))
      ?.slice(key.length)
      .split(':') ?? [];
  const drivers = gpu.driverStorePaths.filter(path => /-nvidia-(?:x11|driver)(?:-|$)/.test(path));
  const libraryPaths = [...new Set([...drivers.map(path => path + '/lib'), '/run/opengl-driver/lib', ...previous])].join(':');
  return [
    ...withTools.filter((value) => !value.startsWith(key) && !value.startsWith('VK_DRIVER_FILES=')),
    key + libraryPaths,
    'VK_DRIVER_FILES=/etc/vulkan/icd.d/nvidia_icd.json',
  ];
}
