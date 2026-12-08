/**
 * @fileoverview The seccomp profile every new laptop is created with, so that `perf` works in it by default.
 *
 * Docker's own default filter refuses `perf_event_open` to a container without CAP_PERFMON, which no laptop has or
 * is given. The office image therefore carries one fixed profile (nix/boxed-website-image.nix): Docker's pinned
 * default filter plus the one task rule of `reverie-core::task_perf`, written by the same build-only producer as
 * every other task perf profile, with that producer's manifest beside it (docs/worker-task-perf.md). The rule admits
 * a call that names a task; a system-wide or CPU-wide request stays refused, and the kernel's own
 * `perf_event_paranoid`, credential and namespace checks still apply to every call.
 *
 * - The profile is handed to the engine BYTE FOR BYTE. Never parse and re-serialize it: its flag mask is
 *   18446744073709551604, which a JavaScript number cannot hold, and a rounded mask would admit other flags.
 * - Nothing here grants a capability, and `unconfined` is never produced: a laptop either gets this profile or the
 *   engine's default filter.
 * - A laptop is never kept down for its profiler. An image without the two files, or with files that do not pass
 *   the checks below, makes laptops as before (the engine's default filter, no perf), and says so once in the log.
 *
 * DATA only. The engine (docker-employee-engine.ts) decides where the profile is used.
 */
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { z } from 'zod';

/** Where the office image keeps the profile and the manifest its producer wrote. */
const LAPTOP_SECCOMP_PROFILE = '/etc/reverie/laptop-seccomp.json';
const LAPTOP_SECCOMP_MANIFEST = '/etc/reverie/laptop-seccomp-manifest.json';
/** Says which profile a laptop was created with: `<policy>:<sha256 of the profile file>`. */
export const laptopSeccompLabel = 'reverie.boxed.perf';
/** The producer's own bound on either file (`reverie-contracts::task_perf_v1::MAX_ARTIFACT_BYTES`). */
const MAX_ARTIFACT_BYTES = 65536;
const SYSCALL = 'perf_event_open';

const sha256 = z.string().regex(/^[a-f0-9]{64}$/);
const storePath = z
  .string()
  .max(4096)
  .regex(/^\/nix\/store\/[^\0]+$/);
/** The producer's closed manifest (`reverie-contracts::task_perf_v1::TaskPerfManifest`). */
const Manifest = z
  .object({
    version: z.union([z.literal(1), z.literal(2)]),
    purpose: z.enum(['worker-task-perf-profile-v1', 'worker-task-perf-profile-v2']),
    system: z.enum(['x86_64-linux', 'aarch64-linux']),
    baseProfile: storePath,
    baseSHA256: sha256,
    profile: storePath,
    profileSHA256: sha256,
  })
  .strict()
  .refine((value) => value.purpose === 'worker-task-perf-profile-v' + value.version);
const Rule = z.object({ names: z.array(z.string()).optional() }).passthrough();
const Profile = z.object({ defaultAction: z.literal('SCMP_ACT_ERRNO'), syscalls: z.array(Rule).min(1) }).passthrough();
/** A rule the engine applies to every container: no capability, architecture or kernel condition. */
function unconditional(rule: z.infer<typeof Rule>): boolean {
  return [rule.includes, rule.excludes].every(
    (condition) =>
      condition === undefined ||
      condition === null ||
      (typeof condition === 'object' && Object.keys(condition).length === 0)
  );
}
/** A rule of Docker's default that applies only to a container given a capability. No laptop is given one. */
function capabilityGated(rule: z.infer<typeof Rule>): boolean {
  const caps = (rule.includes as { caps?: unknown } | null | undefined)?.caps;
  return Array.isArray(caps) && caps.length > 0 && caps.every((cap) => typeof cap === 'string');
}

export interface DockerLaptopSeccomp {
  readonly policy: 'task-v1' | 'task-v2';
  /** SHA-256 of the profile file, as its manifest states it. */
  readonly digest: string;
  /** The one `HostConfig.SecurityOpt` entry: `seccomp=` and the profile file, unchanged. */
  readonly securityOpt: string;
}

/** An entry that selects a seccomp profile, in either spelling the engine accepts. */
export function isSeccompOption(value: string): boolean {
  return /^seccomp[=:]/.test(value);
}
/** An entry that switches the syscall filter off. No laptop is ever created with it. */
export function isSeccompUnconfined(value: string): boolean {
  return /^seccomp[=:]\s*unconfined\s*$/i.test(value);
}

function text(bytes: Buffer, what: string): string {
  if (bytes.length === 0 || bytes.length > MAX_ARTIFACT_BYTES) throw Error(`the ${what} is empty or exceeds its bound`);
  const decoded = bytes.toString('utf8');
  if (!Buffer.from(decoded).equals(bytes)) throw Error(`the ${what} is not UTF-8`);
  return decoded;
}
/** Parsed data of one file, or one plain sentence: a schema error would quote the file into the log. */
function shaped<T>(schema: z.ZodType<T>, body: string, what: string): T {
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    throw Error(`the ${what} is not JSON`);
  }
  const parsed = schema.safeParse(value);
  if (!parsed.success) throw Error(`the ${what} does not have the expected shape`);
  return parsed.data;
}

/**
 * The profile of one image, or an error that says why it is not used. The manifest binds the profile's bytes; the
 * exact rule was fixed where both were built. What is checked again here is what this office promises of every
 * laptop: the filter denies by default, and apart from the rules of Docker's default that need a capability, it has
 * exactly one `perf_event_open` rule, unconditional and filtering on the call's arguments. A rule with no argument
 * filter would hand a system-wide request to the kernel.
 */
export function parseLaptopSeccomp(profile: Buffer, manifest: Buffer): DockerLaptopSeccomp {
  const stated = shaped(Manifest, text(manifest, 'laptop seccomp manifest'), 'laptop seccomp manifest');
  const body = text(profile, 'laptop seccomp profile');
  if (createHash('sha256').update(profile).digest('hex') !== stated.profileSHA256)
    throw Error('the laptop seccomp profile is not the one its manifest names');
  const rules = shaped(Profile, body, 'laptop seccomp profile').syscalls.filter(
    (rule) => rule.names?.includes(SYSCALL) && !capabilityGated(rule)
  );
  const [rule] = rules;
  if (
    rules.length !== 1 ||
    !unconditional(rule!) ||
    rule!.names!.length !== 1 ||
    rule!.action !== 'SCMP_ACT_ALLOW' ||
    !Array.isArray(rule!.args) ||
    rule!.args.length === 0
  )
    throw Error('the laptop seccomp profile does not hold exactly one argument-filtered perf_event_open rule');
  return Object.freeze({
    policy: stated.version === 1 ? 'task-v1' : 'task-v2',
    digest: stated.profileSHA256,
    securityOpt: 'seccomp=' + body,
  });
}

/** One of the image's own files: a regular file that only root or this user could have written. */
function imageFile(path: string): Buffer | undefined {
  let fd: number;
  try {
    fd = fs.openSync(path, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return undefined;
    throw error;
  }
  try {
    const stat = fs.fstatSync(fd);
    if (
      !stat.isFile() ||
      stat.size > MAX_ARTIFACT_BYTES ||
      (stat.mode & 0o022) !== 0 ||
      ![0, process.getuid?.()].includes(stat.uid)
    )
      throw Error(`custody of ${path} refused`);
    return fs.readFileSync(fd);
  } finally {
    fs.closeSync(fd);
  }
}

/**
 * The profile this office image carries, read once when the runtime is composed. Undefined when the image has none
 * or when what it has is not usable; the reason is logged, and laptops are then made with the engine's default
 * filter, as before.
 */
export function readLaptopSeccomp(
  profilePath = LAPTOP_SECCOMP_PROFILE,
  manifestPath = LAPTOP_SECCOMP_MANIFEST,
  log: (line: string, refused: boolean) => void = (line, refused) => (refused ? console.warn(line) : console.log(line))
): DockerLaptopSeccomp | undefined {
  try {
    const profile = imageFile(profilePath),
      manifest = imageFile(manifestPath);
    if (!profile && !manifest) {
      log(
        '[docker] this office image carries no laptop perf profile; new laptops get the engine default filter',
        false
      );
      return undefined;
    }
    if (!profile || !manifest) throw Error('the laptop seccomp profile and its manifest must both be present');
    const seccomp = parseLaptopSeccomp(profile, manifest);
    log(`[docker] new laptops are created with the perf profile ${seccomp.policy} (sha256 ${seccomp.digest})`, false);
    return seccomp;
  } catch (error) {
    log(
      `[docker] the laptop perf profile of this office image is not used (${error instanceof Error ? error.message : 'unreadable'}); new laptops get the engine default filter`,
      true
    );
    return undefined;
  }
}
