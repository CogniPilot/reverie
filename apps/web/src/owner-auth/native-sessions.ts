import { realpathSync } from 'node:fs';
import { createRequire } from 'node:module';
import { delimiter, dirname, join, resolve } from 'node:path';
import { z } from 'zod';
import { isExecutableRegularFile } from '../utils/cli-executable-resolver.js';
import { ownerNativeBinary } from './native-store.js';
import type { OwnerAccount } from './store.js';

type Account = Pick<OwnerAccount, 'version' | 'username' | 'epoch' | 'mustChange' | 'passwordChangedAt' | 'accountId' | 'password'>;

interface SessionModule {
  OwnerSessions: new () => { dispatch(request: string): string };
}

const receipt = z.discriminatedUnion('outcome', [
  z.strictObject({ outcome: z.literal('issued'), token: z.string().regex(/^[A-Za-z0-9_-]{43}$/) }),
  z.strictObject({ outcome: z.literal('full') }),
  z.strictObject({ outcome: z.literal('current'), restricted: z.boolean() }),
  z.strictObject({ outcome: z.literal('registration'), identity: z.string(), scopeId: z.string().uuid() }),
  z.strictObject({ outcome: z.literal('missing') }),
  z.strictObject({ outcome: z.literal('cleared') }),
]);

function credentials(account: Account) {
  const { algo, N, r, p, salt, hash } = account.password;
  return {
    version: account.version, username: account.username, epoch: account.epoch,
    mustChange: account.mustChange, passwordChangedAt: account.passwordChangedAt,
    accountId: account.accountId, password: { algo, N, r, p, salt, hash },
  };
}

const requireAddon = createRequire(import.meta.url);
let binding: SessionModule | undefined;

function sessions(): SessionModule {
  if (binding) return binding;
  const backend = ownerNativeBinary();
  const executable = backend.includes('/') ? resolve(backend) : (process.env.PATH ?? '').split(delimiter)
    .map(directory => resolve(directory, backend)).find(isExecutableRegularFile);
  if (!executable) throw new Error('The installed owner session module is unavailable');
  const root = dirname(dirname(realpathSync(executable)));
  const candidate = requireAddon(join(root, 'lib', 'owner-sessions.node')) as Partial<SessionModule>;
  if (typeof candidate.OwnerSessions !== 'function') throw new Error('Invalid native owner session module');
  return binding = { OwnerSessions: candidate.OwnerSessions };
}

/** Calls transition and admission logic synchronously without spawning a process or retaining a second registry. */
export class NativeOwnerSessions {
  private engine?: InstanceType<SessionModule['OwnerSessions']>;

  private call(request: object) {
    return this.engine && receipt.parse(JSON.parse(this.engine.dispatch(JSON.stringify(request))));
  }

  issue(account: OwnerAccount, nowMs: number, observedEpoch: number | undefined) {
    this.engine ??= new (sessions().OwnerSessions)();
    return this.call({ op: 'issue', account: credentials(account), nowMs, observedEpoch });
  }

  lookup(key: string, nowMs: number, account: OwnerAccount | undefined, touch: boolean) {
    const observed = account && { epoch: account.epoch, mustChange: account.mustChange };
    const result = this.call({ op: 'lookup', key, nowMs, observed, touch });
    return result?.outcome === 'current' ? { restricted: result.restricted } : undefined;
  }

  registration(key: string, nowMs: number, account: Account) {
    const result = this.call({ op: 'registration', key, nowMs, account: credentials(account) });
    return result?.outcome === 'registration' ? result : undefined;
  }

  adopt(key: string, nowMs: number, account: Account, identity: string, accountId: string) {
    const result = this.call({ op: 'adopt', key, nowMs, account: credentials(account), identity, accountId });
    return result?.outcome === 'registration' ? result : undefined;
  }

  revoke(key: string): void {
    this.call({ op: 'revoke', key });
  }

  clear(): void {
    this.call({ op: 'clear' });
  }
}
