/**
 * @fileoverview A laptop seccomp profile and its manifest, spelled as the build-only producer writes them
 * (`reverie-policy-artifacts`: sorted keys, default spacing, one trailing newline). Test data only.
 */
import { createHash } from 'node:crypto';

/** The task-v2 rule of `reverie-core::task_perf`, exactly as the producer encodes it. */
const TASK_V2_RULE =
  '{"action": "SCMP_ACT_ALLOW", "args": [{"index": 1, "op": "SCMP_CMP_MASKED_EQ", "value": 2147483648, ' +
  '"valueTwo": 0}, {"index": 4, "op": "SCMP_CMP_MASKED_EQ", "value": 18446744073709551604, "valueTwo": 0}], ' +
  '"names": ["perf_event_open"]}';
/** What Docker's default filter already holds: perf only for a container that was given the capability. */
const CAPABILITY_RULE =
  '{"action": "SCMP_ACT_ALLOW", "includes": {"caps": ["CAP_PERFMON"]}, "names": ["perf_event_open"]}';
const BASE_RULE = '{"action": "SCMP_ACT_ALLOW", "names": ["read", "write", "exit_group"]}';

export function laptopSeccompProfile(rules: readonly string[] = [BASE_RULE, CAPABILITY_RULE, TASK_V2_RULE]): Buffer {
  return Buffer.from(`{"defaultAction": "SCMP_ACT_ERRNO", "defaultErrnoRet": 1, "syscalls": [${rules.join(', ')}]}\n`);
}

export function laptopSeccompManifest(profile: Buffer, change: Record<string, unknown> = {}): Buffer {
  return Buffer.from(
    JSON.stringify({
      baseProfile: '/nix/store/00000000000000000000000000000000-default.json',
      baseSHA256: '1'.repeat(64),
      profile:
        '/nix/store/00000000000000000000000000000000-reverie-worker-task-perf-policy-v2/share/reverie/task-perf-seccomp.json',
      profileSHA256: createHash('sha256').update(profile).digest('hex'),
      purpose: 'worker-task-perf-profile-v2',
      system: 'x86_64-linux',
      version: 2,
      ...change,
    }) + '\n'
  );
}

export const laptopSeccompRules = { base: BASE_RULE, capability: CAPABILITY_RULE, task: TASK_V2_RULE };
