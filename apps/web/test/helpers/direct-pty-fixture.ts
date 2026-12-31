import { createHash } from 'node:crypto';
import type { NativeDirectPtyDispatch } from '../../src/owner-auth/native-module.js';
import type { DirectPtyExecution, ProviderLaunchExecution, ProviderLaunchPublication } from '../../src/provider-launch-publication.js';
import type { IPtyForkOptions } from 'node-pty';

/** Use a real, inert Linux launch for the one-shot receipt. Only the session's
 * terminal callbacks and assertions see the requested provider command. */
export function directPtyFixture<T>(
  spawn: (binary: string, args: string[], options: IPtyForkOptions) => T,
) {
  const plans = new WeakMap<ProviderLaunchPublication, { selected: ProviderLaunchExecution; wire: DirectPtyExecution }>();
  return {
    directPtyExecution(
      publication: ProviderLaunchPublication, ...recipe: Parameters<ProviderLaunchPublication['directPtyExecution']>
    ): DirectPtyExecution {
      const original = publication.directPtyExecution(...recipe);
      if (process.platform !== 'linux') return original;
      const selected = JSON.parse(original) as ProviderLaunchExecution;
      // Vary the test intent with the real recipe without forwarding its arguments or environment.
      const wire = JSON.stringify({
        ...selected,
        command: JSON.stringify([process.execPath, ['--version']]),
        environment: { TEST_RECIPE_DIGEST: createHash('sha256').update(original).digest('hex') },
      }) as DirectPtyExecution;
      plans.set(publication, { selected, wire });
      return wire;
    },
    spawnDirectPty(publication: ProviderLaunchPublication, wire: DirectPtyExecution, dispatch: NativeDirectPtyDispatch): T {
      const plan = plans.get(publication);
      if (!plan || plan.wire !== wire) throw new Error('Missing original test terminal recipe');
      plans.delete(publication);
      const probe = publication.spawnDirectPty(wire, dispatch);
      void probe.observe(() => {}, () => {});
      const { command, cwd, environment } = plan.selected;
      const [binary, args] = JSON.parse(command) as [string, string[]];
      return spawn(binary, args, { name: 'xterm-256color', cols: 120, rows: 40, cwd, env: environment });
    },
  };
}
