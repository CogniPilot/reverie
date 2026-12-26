import type { SubscriptionProfile } from './subscription-profiles.js';
import type { StatusTelemetry } from './usage-telemetry.js';
import { resolveCodexBinaryPath } from './utils/codex-cli-resolver.js';
import { nativeOffice } from './owner-auth/native-module.js';

export type ProviderAuthState = 'signed-in' | 'signed-out' | 'unavailable' | 'error';

export interface SubscriptionUsage {
  id: string;
  label: string;
  provider: SubscriptionProfile['provider'];
  status: 'ready' | 'signed-out' | 'unavailable';
  authState?: ProviderAuthState;
  updatedAt: number;
  usage: StatusTelemetry | null;
  usageError?: string;
}

type NativeReading = Omit<SubscriptionUsage, 'id' | 'label' | 'provider'>;

interface RefreshResult<T> {
  readings: T[];
  failed: number;
  timedOut: boolean;
}

export class SubscriptionUsageReader {
  private native?: InstanceType<ReturnType<typeof nativeOffice>['OfficeSubscriptionUsageReader']>;

  constructor(private readonly version: string) {}

  read(profile: SubscriptionProfile): Promise<SubscriptionUsage> {
    return this.readNative(profile, false);
  }

  readCached(profile: SubscriptionProfile): Promise<SubscriptionUsage> {
    return this.readNative(profile, true);
  }

  async refresh(profiles: readonly SubscriptionProfile[]): Promise<RefreshResult<SubscriptionUsage>> {
    const selection = profiles.map(({ id, provider, configDir }) => ({ id, provider, configDir }));
    const binary = profiles.some(({ provider }) => provider === 'openai') ? resolveCodexBinaryPath() ?? undefined : undefined;
    const batch = JSON.parse(await this.binding().refresh(selection, binary)) as RefreshResult<[number, NativeReading]>;
    return { ...batch, readings: batch.readings.map(([index, reading]) => this.withProfile(profiles[index], reading)) };
  }

  private async readNative(profile: SubscriptionProfile, cached: boolean): Promise<SubscriptionUsage> {
    const binary = profile.provider === 'openai' ? resolveCodexBinaryPath() ?? undefined : undefined;
    const { id, provider, configDir } = profile;
    const wire = await this.binding().read({ id, provider, configDir }, binary, cached);
    return this.withProfile(profile, JSON.parse(wire) as NativeReading);
  }

  private binding() {
    return this.native ??= new (nativeOffice().OfficeSubscriptionUsageReader)(this.version);
  }

  private withProfile({ id, label, provider }: SubscriptionProfile, reading: NativeReading): SubscriptionUsage {
    return { ...reading, id, label, provider };
  }
}
