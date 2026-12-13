import { expect, it } from 'vitest';
import { JobQueue } from '../src/web/routes/job-routes.js';
import { jobGpuPaths, runJob } from '../src/cli-job.js';
import type { AgentDeps } from '../src/cli-agent.js';

it('finds the NVIDIA CDI library for builds after provider environment scrubbing', () => {
  const lib = '/nix/store/' + 'a'.repeat(32) + '-nvidia-x11-595.71.05/lib';
  const mounts = '1 2 3 / ' + lib + '/libcuda.so.595.71.05 ro,nodev - ext4\n1 2 3 / /usr/bin/nvidia-smi ro,nodev - ext4';
  expect(jobGpuPaths(mounts, { PATH: '/bin' })).toEqual({ PATH: '/bin:/usr/bin', LD_LIBRARY_PATH: lib });
  expect(jobGpuPaths(mounts.replaceAll(' ro,', ' rw,'), { PATH: '/bin' })).toEqual({});
});

it('admits in FIFO order and rejects stale generations, forged releases and early starts', () => {
  const q = new JobQueue(4);
  const enqueue = (id: string, slots: number) => q.update(id, id, { action: 'queue', id, slots }, 1);
  expect(enqueue('a', 3)).toMatchObject({ admitted: true });
  expect(enqueue('b', 2)).toMatchObject({ admitted: false });
  expect(enqueue('c', 1)).toMatchObject({ admitted: false });
  expect(enqueue('d', 5)).toBeUndefined();
  expect(q.update('b', 'b', { action: 'renew', id: 'b', pgid: 2 }, 2)).toBeUndefined();
  expect(q.update('a', 'old', { action: 'end', id: 'a', code: 0 }, 2)).toBeUndefined();
  expect(q.update('b', 'a', { action: 'end', id: 'a', code: 0 }, 2)).toBeUndefined();
  q.update('a', 'a', { action: 'end', id: 'a', code: 0 }, 3);
  expect(q.update('b', 'b', { action: 'renew', id: 'b', pgid: 7 }, 4)).toMatchObject({ admitted: true });
  expect(q.update('b', 'b', { action: 'renew', id: 'b', pgid: 8 }, 5)).toBeUndefined();
  expect(q.update('b', 'b', { action: 'status' }, 60010)).toMatchObject({ jobs: [],
    events: [{ event: 'END' }, { event: 'START', pgid: 7 }, { event: 'EXPIRED' }, { event: 'EXPIRED' }] });
});

it('supervises a local process, preserves its exit status and keeps arguments off the server', async () => {
  const requests: Record<string, unknown>[] = [];
  const deps: AgentDeps = {
    ctx: { selfId: 'a', apiUrl: 'http://localhost' }, json: false, io: { out() {}, err() {} },
    request: async (_ctx, req) => {
      requests.push(req.body!);
      return { status: 200, text: '', json: { success: true, data: { id: req.body!.id, slots: 2, admitted: true } } };
    },
  };
  const code = await runJob(deps, 2, [process.execPath, '-e', 'process.exit(process.env.CARGO_BUILD_JOBS==="2"?7:8)']);
  expect(code).toBe(7);
  expect(requests).toMatchObject([{ action: 'queue' }, { action: 'renew', pgid: expect.any(Number) }, { action: 'end', code: 7 }]);
  expect(JSON.stringify(requests)).not.toContain('process.exit');
});
