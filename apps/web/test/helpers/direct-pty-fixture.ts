import type { DirectPtyExecution, ProviderLaunchExecution, ProviderLaunchPublication } from '../../src/provider-launch-publication.js';
import type { IPtyForkOptions } from 'node-pty';

/** Substitute only the physical PTY while keeping the original publication and recipe. */
export function directPtySpawnFixture<T>(
  spawn: (binary: string, args: string[], options: IPtyForkOptions) => T,
): (publication: ProviderLaunchPublication, wire: DirectPtyExecution) => T {
  return (_publication, wire) => {
    const execution = JSON.parse(wire) as ProviderLaunchExecution;
    const [binary, args] = JSON.parse(execution.command) as [string, string[]];
    return spawn(binary, args, {
      name: 'xterm-256color', cols: 120, rows: 40, cwd: execution.cwd, env: execution.environment,
    });
  };
}
