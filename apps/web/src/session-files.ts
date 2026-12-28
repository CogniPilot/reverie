/** The console supplies the Office environment. Rust selects the files for a session. */
import { homedir } from 'node:os';
import { join } from 'node:path';
import { getDataDir } from './config/instance.js';

export function agentPreambleCacheDir(): string {
  return process.env.XDG_CACHE_HOME || join(homedir(), '.cache');
}

export function sessionFileLocations() {
  return { dataDir: getDataDir(), cacheDir: agentPreambleCacheDir(), worker: !!process.env.REVERIE_WORKER_SOCKET };
}

export type SessionFileLocations = ReturnType<typeof sessionFileLocations>;
