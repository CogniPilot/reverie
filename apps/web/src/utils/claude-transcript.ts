import { homedir } from 'node:os';
import { join } from 'node:path';

/** Local Claude uses the session's relocated config, the inherited config, or its default. */
export function claudeProjectsDir(configDir?: string): string {
  const fromEnv = process.env.CLAUDE_CONFIG_DIR?.trim();
  return join(configDir || fromEnv || join(homedir(), '.claude'), 'projects');
}
