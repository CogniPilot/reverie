import assert from 'node:assert/strict';
import test from 'node:test';
import { requireMemoryKill } from '../.github/ci/worker-isolation-workload.mjs';

const counts = (max, oom, killed) => `low 0
high 0
max ${max}
oom ${oom}
oom_kill ${killed}
oom_group_kill 0
`;
const before = counts(7, 2, 1);
const after = counts(20, 3, 2);

test('the pressure child must be killed by the worker memory limit', () => {
  requireMemoryKill('SIGKILL', before, after);
  for (const signal of [null, 'SIGABRT', 'SIGTERM']) {
    assert.throws(() => requireMemoryKill(signal, before, after));
  }
});

test('SIGKILL alone, stale counters and unrelated memory pressure are insufficient', () => {
  for (const observation of [
    before, counts(20, 3, 1), counts(20, 2, 2), counts(7, 3, 2), counts(20, 3, 3),
    after.replace('oom_kill 2', 'unrelated_oom_kill 2'), after.replace('oom 3', 'oom NaN'),
  ]) {
    assert.throws(() => requireMemoryKill('SIGKILL', before, observation));
  }
  assert.throws(() => requireMemoryKill('SIGKILL', '', after));
});
