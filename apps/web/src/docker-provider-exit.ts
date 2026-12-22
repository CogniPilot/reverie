/** Browser and API presentation for the Rust adapter's boxed provider exit. */
import { nativeOffice, type NativeBoxedProviderExit } from './owner-auth/native-module.js';

export const PROVIDER_EXIT_MAX_LINES = 12;
export const PROVIDER_EXIT_MAX_LINE_CHARS = 240;

export interface DockerProviderExit {
  /** Exit status of the provider process; null when a signal ended it. */
  readonly status: number | null;
  /** Number of the signal that ended it, when one did. */
  readonly signal: number | null;
  readonly lines: readonly string[];
}

export function redactProviderOutput(line: string): string {
  return nativeOffice().officeRedactBoxedProviderOutput(line);
}

export function providerExitLines(lines: readonly string[]): string[] {
  return nativeOffice().officeBoxedProviderExitLines([...lines]);
}

export function projectDockerProviderExit(exit: NativeBoxedProviderExit): DockerProviderExit {
  return Object.freeze({
    status: exit.status ?? null,
    signal: exit.signal ?? null,
    lines: Object.freeze(exit.lines),
  });
}

export function parseDockerProviderExit(output: string): DockerProviderExit | undefined {
  const exit = nativeOffice().officeBoxedProviderExit(output);
  return exit ? projectDockerProviderExit(exit) : undefined;
}

/** One plain sentence for a person: how the provider ended. */
export function describeDockerProviderExit(exit: DockerProviderExit): string {
  const how = exit.signal !== null ? 'was ended by signal ' + exit.signal : 'exited with status ' + exit.status;
  const last = exit.lines.filter((line) => !/^Pane is dead \(/.test(line)).at(-1);
  return 'The agent ' + how + ' right after it started' + (last ? '. Its last line was: ' + last : '.');
}
