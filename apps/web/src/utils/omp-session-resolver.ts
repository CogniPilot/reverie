import { homedir } from 'node:os';
import { nativeOffice } from '../owner-auth/native-module.js';

export function mangleOmpWorkingDir(workingDir: string): string {
  return nativeOffice().officeMangleOmpDirectory(homedir(), workingDir);
}

export function findLatestOmpSessionId(workingDir: string): string | null {
  return nativeOffice().officeLatestOmpSession(homedir(), workingDir) ?? null;
}

export function resolveAndClaimOmpSessionId(workingDir: string): string | null {
  return nativeOffice().officeClaimOmpSession(homedir(), workingDir) ?? null;
}
