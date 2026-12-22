import { nativeOffice } from './owner-auth/native-module.js';

/** Encode literal arguments for the tmux configuration parser. */
export function tmuxSourceCommands(commands: readonly (readonly string[])[]): string {
  return nativeOffice().officeTmuxSource(commands);
}
