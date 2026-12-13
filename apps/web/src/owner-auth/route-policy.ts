/** Load the versioned policy from the packaged Rust backend once per HTTP process. */
import { execFileSync } from 'node:child_process';
import { z } from 'zod';
import { ownerNativeBinary } from './native-store.js';

const path = z.string().startsWith('/').max(200);
const keys = z.array(z.string().min(1).max(200)).max(256)
  .transform((entries): ReadonlySet<string> => new Set(entries));
const manifest = z.strictObject({
  version: z.literal(1),
  groups: z.strictObject({
    public: keys,
    embassy: keys,
    agent: keys,
    service: keys,
    admin: keys,
    boardWrite: keys,
    routine: keys,
    sessionScoped: keys,
    crossSessionInput: keys,
    parentBody: keys,
    restricted: keys,
    limited: keys,
    safeMethods: keys,
  }),
  allowed: z.strictObject({ public: keys, agent: keys, service: keys, owner: keys }),
  paths: z.strictObject({
    privateTrees: z.array(path).min(1).max(8),
    ownerPageTree: path,
    agentChatPrefix: path,
    statusPage: path,
  }),
});
type Policy = z.infer<typeof manifest>;
let nativePolicy: Policy | undefined;

export function officeRoutePolicy(): Policy {
  if (nativePolicy) return nativePolicy;
  try {
    const raw = execFileSync(ownerNativeBinary(), ['--office-route-policy'], {
      encoding: 'utf8',
      env: { PATH: process.env.PATH },
      stdio: ['ignore', 'pipe', 'pipe'],
      timeout: 5000,
      maxBuffer: 256 * 1024,
    });
    nativePolicy = manifest.parse(JSON.parse(raw));
    return nativePolicy;
  } catch {
    throw new Error('The native Office route policy is unavailable');
  }
}

/** Embassy handlers authenticate their own protocol credentials. */
export function isEmbassyProtocolRoute(method: string, route?: string): boolean {
  return route !== undefined && officeRoutePolicy().groups.embassy.has(`${method} ${route}`);
}

export function statusPageRoute(): string {
  return officeRoutePolicy().paths.statusPage;
}
