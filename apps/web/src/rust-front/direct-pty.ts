import type { NativeConsolePty, NativeDirectPtyDispatch } from '../owner-auth/native-module.js';
import type { DirectPtyExecution, ProviderLaunchPublication } from '../provider-launch-publication.js';

export interface NativeDirectPty {
  readonly pid: number;
  stopAuthority(): NativeConsolePty | null | undefined;
  observe(output: (text: string) => void, exit: (result: { exitCode: number; outputError?: string }) => void,
    stripFormFeed?: boolean): Promise<void>;
  write(bytes: Buffer): void;
  resize(cols: number, rows: number): void;
}

/** Adapts the native direct terminal for the Office session. */
export class DirectConsolePty {
  readonly stopAuthority: NativeConsolePty | undefined;

  constructor(private readonly native: NativeDirectPty, private readonly stripFormFeed = false) {
    this.stopAuthority = native.stopAuthority() ?? undefined;
  }

  get pid(): number {
    return this.native.pid;
  }

  write(input: string): void {
    this.native.write(Buffer.from(input, 'utf8'));
  }

  resize(cols: number, rows: number): void {
    this.native.resize(cols, rows);
  }

  observe(output: (text: string) => void, exit: (result: { exitCode: number }) => void): void {
    void this.native.observe(output, ({ exitCode, outputError }) => {
      if (outputError) console.error('[Session] Direct terminal output failed:', outputError);
      exit({ exitCode });
    }, this.stripFormFeed).catch((error) => console.error('[Session] Direct terminal observer failed:', error));
  }

}

/** Select the physical command before the writer seals the launch intent. */
export function directPtyExecution(
  publication: ProviderLaunchPublication, ...recipe: Parameters<ProviderLaunchPublication['directPtyExecution']>
): DirectPtyExecution {
  return publication.directPtyExecution(...recipe);
}

export function spawnDirectPty(
  publication: ProviderLaunchPublication, execution: DirectPtyExecution,
  dispatch: NativeDirectPtyDispatch, stripFormFeed = false
): DirectConsolePty {
  return new DirectConsolePty(publication.spawnDirectPty(execution, dispatch), stripFormFeed);
}
