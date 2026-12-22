/** Bounded actual Engine data and explicit new boxed projection. */
import { z } from 'zod';
import {
  DockerEmployeeContinuationError,
  type DockerContinuationSubject,
} from './docker-employee-continuation.js';
import { DockerEmployeeOriginal } from './docker-employee-continuation-data.js';
import { nativeOffice } from './owner-auth/native-module.js';
const path = z
  .string()
  .min(1)
  .max(4096)
  .refine((value) => value.startsWith('/') && !/[\r\n\0]/.test(value) && !value.split('/').includes('..'));
const mount = z
  .object({
    Type: z.enum(['bind', 'volume', 'tmpfs']),
    Source: z.string().max(4096).default(''),
    Destination: path,
    RW: z.boolean(),
    Name: z.string().max(200).optional(),
    Mode: z.string().max(200).optional(),
    Propagation: z.string().max(100).optional(),
  })
  .passthrough();
export const DockerEmployeeInspect = z
  .object({
    Id: z.string().regex(/^[a-f0-9]{64}$/),
    Image: z.string().regex(/^sha256:[a-f0-9]{64}$/),
    State: z
      .object({ Running: z.boolean(), Paused: z.boolean(), Restarting: z.boolean(), Dead: z.boolean() })
      .passthrough(),
    Config: z
      .object({
        User: z.string().regex(/^[0-9]{1,10}(:[0-9]{1,10})?$/),
        Entrypoint: z.array(z.string()).max(4).nullable(),
        // Docker CLI 29.8 omits an empty Cmd; earlier clients report null.
        // Keep the same canonical descriptor for that known empty value.
        Cmd: z.array(z.string()).max(4).nullable().default(null),
        Env: z.array(z.string().max(16384)).max(256),
        Labels: z.record(z.string(), z.string()).nullable(),
        WorkingDir: z.string().max(4096).optional(),
        Hostname: z.string().max(100).optional(),
      })
      .passthrough(),
    Mounts: z.array(mount).max(128),
    HostConfig: z.record(z.string(), z.unknown()),
  })
  .passthrough();
export type DockerEmployeeInspect = z.infer<typeof DockerEmployeeInspect>;
export function dockerEngineRefuse(code: string): never {
  throw new DockerEmployeeContinuationError(code);
}
type BoxedStorageMount = {
  type: 'bind' | 'volume' | 'tmpfs'; source: string; destination: string; readWrite: boolean;
  name: string | null; mode: string; propagation: string;
};
export function boxedStorageMounts(row: DockerEmployeeInspect): BoxedStorageMount[] {
  return fingerprint(() => JSON.parse(nativeOffice().officeBoxedStorageMounts(JSON.stringify(row))));
}
function fingerprint<T>(read: () => T): T {
  try {
    return read();
  } catch (error) {
    if (error instanceof Error && /^DOCKER_CONTINUATION_[A-Z_]+$/.test(error.message)) dockerEngineRefuse(error.message);
    throw error;
  }
}
function fingerprintSubject(subject: DockerContinuationSubject, deployment: string, boxed: boolean) {
  return { employee: subject.employeeId, session: subject.sessionId, deployment, boxed };
}
export function boxedOriginal(
  row: DockerEmployeeInspect,
  subject: DockerContinuationSubject,
  deployment: string,
  boxed = false
): DockerEmployeeOriginal {
  const wire = fingerprint(() => nativeOffice().officeBoxedOriginal(
    JSON.stringify(row), fingerprintSubject(subject, deployment, boxed)
  ));
  return DockerEmployeeOriginal.parse(JSON.parse(wire));
}

/** Docker may re-encode unset DNS on an existing boxed container. Use the
 * historical spelling only if it restores the complete retained fingerprint. */
export function historicalBoxedInspect(
  raw: DockerEmployeeInspect,
  subject: DockerContinuationSubject,
  deployment: string,
  expected: DockerEmployeeOriginal,
  boxed = true
): DockerEmployeeInspect {
  const host = raw.HostConfig as Record<string, unknown>;
  if (!['Dns', 'DnsOptions', 'DnsSearch'].some((key) => Array.isArray(host[key]) && (host[key] as unknown[]).length === 0))
    return raw;
  // Rust names the empty DNS keys (Dns, DnsOptions, DnsSearch) whose historical null restores the fingerprint.
  const nulled = fingerprint(() => nativeOffice().officeBoxedHistoricalDns(
    JSON.stringify(raw), fingerprintSubject(subject, deployment, boxed), JSON.stringify(expected)
  ));
  if (!nulled.length) return raw;
  return { ...raw, HostConfig: { ...raw.HostConfig, ...Object.fromEntries(nulled.map((key) => [key, null])) } };
}

export function boxedMountConfiguration(row: DockerEmployeeInspect): Record<string, unknown>[] {
  return fingerprint(() => JSON.parse(nativeOffice().officeBoxedMountConfiguration(JSON.stringify(row))));
}
