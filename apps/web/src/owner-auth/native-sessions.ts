import { z } from 'zod';
import { nativeOffice } from './native-module.js';
import { dispatchOwnerSession, ownerSessionsInFront } from '../rust-front/owner-sessions.js';
import type { OwnerAccount } from './store.js';

type Account = Pick<OwnerAccount, 'version' | 'username' | 'epoch' | 'mustChange' | 'passwordChangedAt' | 'accountId' | 'password'>;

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

/** Call the native session registry, including synchronous resource-registration checks. */
export class NativeOwnerSessions {
  private readonly inFront = ownerSessionsInFront();
  private engine?: InstanceType<ReturnType<typeof nativeOffice>['OwnerSessions']>;

  constructor(private readonly scope = 'owner') {}

  private call(request: object) {
    if (this.inFront) return receipt.parse(dispatchOwnerSession(this.scope, request));
    return this.engine && receipt.parse(JSON.parse(this.engine.dispatch(JSON.stringify(request))));
  }

  issue(account: OwnerAccount, nowMs: number, observedEpoch: number | undefined) {
    if (!this.inFront) this.engine ??= new (nativeOffice().OwnerSessions)();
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
