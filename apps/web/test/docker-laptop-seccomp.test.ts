import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  isSeccompOption,
  isSeccompUnconfined,
  parseLaptopSeccomp,
  readLaptopSeccomp,
} from '../src/docker-laptop-seccomp.js';
import { laptopSeccompManifest, laptopSeccompProfile, laptopSeccompRules } from './helpers/laptop-seccomp-fixture.js';

const { base, capability, task } = laptopSeccompRules;

describe('the laptop seccomp profile of an office image', () => {
  it('is handed on byte for byte, with the policy and digest its manifest states', () => {
    const profile = laptopSeccompProfile(),
      manifest = laptopSeccompManifest(profile);
    const seccomp = parseLaptopSeccomp(profile, manifest);
    expect(seccomp.policy).toBe('task-v2');
    expect(seccomp.digest).toBe(JSON.parse(manifest.toString()).profileSHA256);
    expect(seccomp.securityOpt).toBe('seccomp=' + profile.toString());
    // A JavaScript number cannot hold this mask: a profile that went through JSON.parse would admit other flags.
    expect(seccomp.securityOpt).toContain('"value": 18446744073709551604,');
    expect(JSON.stringify(JSON.parse(profile.toString()))).not.toContain('18446744073709551604');
    expect(isSeccompUnconfined(seccomp.securityOpt)).toBe(false);
  });

  it('names the task-v1 policy of a version 1 manifest', () => {
    const profile = laptopSeccompProfile();
    expect(
      parseLaptopSeccomp(
        profile,
        laptopSeccompManifest(profile, { version: 1, purpose: 'worker-task-perf-profile-v1' })
      ).policy
    ).toBe('task-v1');
  });

  it.each([
    ['another profile than the manifest names', laptopSeccompProfile(), { profileSHA256: '2'.repeat(64) }],
    ['a purpose of another version', laptopSeccompProfile(), { purpose: 'worker-task-perf-profile-v1' }],
    ['an unknown manifest key', laptopSeccompProfile(), { unconfined: true }],
    ['a profile path outside the store', laptopSeccompProfile(), { profile: '/tmp/profile.json' }],
    ['no perf rule at all', laptopSeccompProfile([base, capability]), {}],
    ['a second unconditional perf rule', laptopSeccompProfile([base, task, task]), {}],
    [
      'a perf rule that only a kernel version conditions',
      laptopSeccompProfile([
        base,
        task,
        '{"action": "SCMP_ACT_ALLOW", "includes": {"minKernel": "4.8"}, "names": ["perf_event_open"]}',
      ]),
      {},
    ],
    [
      'a task rule that is itself conditional',
      laptopSeccompProfile([base, task.replace('"args"', '"excludes": {"arches": ["arm64"]}, "args"')]),
      {},
    ],
    [
      'a perf rule without an argument filter',
      laptopSeccompProfile([base, '{"action": "SCMP_ACT_ALLOW", "names": ["perf_event_open"]}']),
      {},
    ],
    [
      'a perf rule with an empty argument filter',
      laptopSeccompProfile([base, '{"action": "SCMP_ACT_ALLOW", "args": [], "names": ["perf_event_open"]}']),
      {},
    ],
    [
      'a perf rule that opens other calls too',
      laptopSeccompProfile([base, task.replace('["perf_event_open"]', '["perf_event_open", "bpf"]')]),
      {},
    ],
    [
      'a filter that allows by default',
      Buffer.from(laptopSeccompProfile().toString().replace('SCMP_ACT_ERRNO', 'SCMP_ACT_ALLOW')),
      {},
    ],
    ['a profile that is not JSON', Buffer.from('unconfined\n'), {}],
    ['an empty profile', Buffer.alloc(0), {}],
    ['a profile beyond the producer bound', Buffer.concat([laptopSeccompProfile(), Buffer.alloc(65536, 0x20)]), {}],
  ])('refuses %s', (_name, profile, change) => {
    expect(() => parseLaptopSeccomp(profile, laptopSeccompManifest(profile, change))).toThrow();
  });

  it('does not quote a refused file into its error', () => {
    const profile = Buffer.from('{"defaultAction": "SCMP_ACT_ALLOW", "secret": "do-not-log", "syscalls": []}\n');
    expect(() => parseLaptopSeccomp(profile, laptopSeccompManifest(profile))).toThrow(
      /^the laptop seccomp profile does not have the expected shape$/
    );
  });

  it('tells a profile option from the one that switches the filter off', () => {
    expect(isSeccompOption('seccomp={"defaultAction":"SCMP_ACT_ERRNO"}')).toBe(true);
    expect(isSeccompOption('seccomp:unconfined')).toBe(true);
    expect(isSeccompOption('no-new-privileges')).toBe(false);
    expect(isSeccompOption('label=seccomp=unconfined')).toBe(false);
    for (const value of ['seccomp=unconfined', 'seccomp:unconfined', 'seccomp=Unconfined', 'seccomp= unconfined '])
      expect(isSeccompUnconfined(value)).toBe(true);
    expect(isSeccompUnconfined('seccomp={"defaultAction":"SCMP_ACT_ERRNO"}')).toBe(false);
  });
});

describe('reading the profile from the office image', () => {
  const made: string[] = [];
  afterEach(() => {
    for (const directory of made.splice(0)) rmSync(directory, { recursive: true, force: true });
  });
  function image(profile?: Buffer, manifest?: Buffer) {
    const directory = mkdtempSync(join(tmpdir(), 'reverie-laptop-seccomp-'));
    made.push(directory);
    const paths = { profile: join(directory, 'laptop-seccomp.json'), manifest: join(directory, 'manifest.json') };
    if (profile) writeFileSync(paths.profile, profile, { mode: 0o444 });
    if (manifest) writeFileSync(paths.manifest, manifest, { mode: 0o444 });
    const lines: string[] = [];
    return {
      ...paths,
      lines,
      read: () => readLaptopSeccomp(paths.profile, paths.manifest, (line) => lines.push(line)),
    };
  }

  it('returns the profile both files describe', () => {
    const profile = laptopSeccompProfile(),
      f = image(profile, laptopSeccompManifest(profile));
    const seccomp = parseLaptopSeccomp(profile, laptopSeccompManifest(profile));
    expect(f.read()).toEqual(seccomp);
    expect(f.lines).toEqual([
      `[docker] new laptops are created with the perf profile task-v2 (sha256 ${seccomp.digest})`,
    ]);
  });

  it('makes laptops as before, and says so, for an image without a profile', () => {
    const f = image();
    expect(f.read()).toBeUndefined();
    expect(f.lines).toEqual([
      '[docker] this office image carries no laptop perf profile; new laptops get the engine default filter',
    ]);
  });

  it.each([
    ['only the profile', true, false],
    ['only the manifest', false, true],
  ])('uses nothing of an image that carries %s', (_name, withProfile, withManifest) => {
    const profile = laptopSeccompProfile(),
      f = image(withProfile ? profile : undefined, withManifest ? laptopSeccompManifest(profile) : undefined);
    expect(f.read()).toBeUndefined();
    expect(f.lines).toHaveLength(1);
    expect(f.lines[0]).toContain('must both be present');
  });

  it('uses nothing of a profile that fails its checks, and never stops the office for it', () => {
    const profile = laptopSeccompProfile([base]),
      f = image(profile, laptopSeccompManifest(profile));
    expect(f.read()).toBeUndefined();
    expect(f.lines[0]).toContain('is not used (the laptop seccomp profile does not hold exactly one');
  });

  it('refuses a profile that another user could have rewritten', () => {
    const profile = laptopSeccompProfile(),
      f = image(profile, laptopSeccompManifest(profile));
    chmodSync(f.profile, 0o666);
    expect(f.read()).toBeUndefined();
    expect(f.lines[0]).toContain('custody of');
  });
});
